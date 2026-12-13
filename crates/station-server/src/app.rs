//! The whole service's router, and the session guard that opens the archive
//! to a signed-in person.
//!
//! Public: the front page, the login flow, and the static assets (a wasm
//! bundle is not a secret; the data behind it is what the guard protects).
//! Gated: everything under `/api`, the app shell at `/app`, and the agent
//! pages — which read a person's vocabulary and must not answer a stranger,
//! machine or not. The guard turns a signed cookie's subject into a
//! `CurrentUser`; the later device-login issue adds the non-browser door.

use axum::{
    Router,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::{
    agents, api,
    error::ApiError,
    frontpage, oidc, session,
    state::{AppState, CurrentUser},
};

/// The whole service.
pub fn router(state: AppState) -> Router {
    let index = state.config.static_root.join("index.html");

    let authed = Router::new()
        .nest("/api", api::router())
        .route_service("/app", ServeFile::new(index))
        .route_layer(middleware::from_fn_with_state(state.clone(), guard));

    // The agent pages are machine-first and generated from the database:
    // never cached, so a visiting model reads what the archive says now, and
    // only the signed-in person's projects. Only these two routes carry the
    // header — the wasm bundle should cache.
    let agents_pages = Router::new()
        .route("/agents", get(agents::index))
        .route("/agents/{name}", get(agents::project))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        ))
        .route_layer(middleware::from_fn_with_state(state.clone(), guard));

    Router::new()
        .route("/", get(frontpage::page))
        .route("/auth/login", get(oidc::login))
        .route("/auth/callback", get(oidc::callback))
        .route("/auth/logout", get(oidc::logout))
        .merge(agents_pages)
        .merge(authed)
        // The built frontend's assets, and nothing else unrouted.
        .fallback_service(ServeDir::new(state.config.static_root.clone()))
        .layer(middleware::from_fn(revalidate))
        .with_state(state)
}

/// Asks a cache to check back before serving: the shell and the assets carry
/// no content version in their URLs, so a browser that trusts its own copy
/// serves the previous deploy until someone hard-reloads. `no-cache` still
/// allows a cache; it requires the server to say whether the copy is current.
/// The API and the agent pages are left alone: one is never cached, the other
/// carries `no-store` already.
async fn revalidate(request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    let mut response = next.run(request).await;
    if !path.starts_with("/api") && !path.starts_with("/agents") {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-cache"),
        );
    }
    response
}

/// The session guard: a minted cookie names a subject, the subject resolves
/// to an account, and the account rides the request as a [`CurrentUser`]; an
/// API request without a cookie is refused, and anything else is sent to log
/// in.
///
/// The resolution is where a first login's workspace comes into being: a
/// valid signature for a subject this database has not seen creates the
/// user, adopts the legacy archive and seeds "Main", all in one transaction.
async fn guard(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let Some(subject) = session_subject(request.headers(), &state.config.session_key) else {
        if request.uri().path().starts_with("/api") {
            return ApiError {
                status: StatusCode::UNAUTHORIZED,
                message: "login required".to_owned(),
            }
            .into_response();
        }
        return Redirect::to(&crate::state::absolute(
            &state.config.base_url,
            "/auth/login",
        ))
        .into_response();
    };

    match station_store::resolve_user(&state.pool, &subject).await {
        Ok(user) => {
            tracing::debug!(subject = %user.subject, "session resolved");
            request.extensions_mut().insert(CurrentUser::from(user));
            next.run(request).await
        }
        Err(err) => {
            tracing::error!(%err, "could not resolve the session's user");
            ApiError {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                message: "could not open the workspace".to_owned(),
            }
            .into_response()
        }
    }
}

/// Reads the cookie jar through the same crate that writes it: the writer
/// percent-encodes characters a raw cookie value may not carry, so the reader
/// has to decode through the same pair of functions — `parse_encoded` against
/// the jar's encoded write. Hand-splitting the header did neither, and every
/// login minted a cookie the guard refused — a redirect loop at the exact
/// moment the login had succeeded.
fn session_subject(headers: &HeaderMap, key: &[u8; 32]) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|header| header.split(';'))
        .filter_map(|pair| cookie::Cookie::parse_encoded(pair.trim()).ok())
        .filter(|cookie| cookie.name() == session::SESSION_COOKIE)
        .find_map(|cookie| session::verify(key, cookie.value()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use crate::state::{Config, Oidc};
    use axum::body::Body;
    use axum::http::{HeaderValue, Method, Request};
    use std::path::PathBuf;
    use std::sync::Once;
    use tower::ServiceExt;
    use url::Url;

    /// The login round trip, against a mock provider and a real database: the
    /// state cookie the login handler writes, the session cookie the callback
    /// writes, and the guard reading both back. What the service writes into
    /// a cookie, it must be able to read from one — and the subject inside it
    /// must resolve to the account the provider named.
    ///
    /// The bug this pins was an asymmetry: the writer percent-encoded the
    /// cookie value, the hand-rolled reader did not decode it, and every
    /// login minted a cookie the guard refused — a redirect loop the browser
    /// reports as "the page isn't redirecting properly", at the exact moment
    /// the login had succeeded.
    ///
    /// Needs a database because the guard resolves the subject into a user
    /// and provisions its workspace; `just test-db` is the door in.
    #[tokio::test]
    async fn a_login_round_trips_into_a_session_the_guard_accepts() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("the login round trip");
            return;
        };
        let subject = crate::testdb::unique("probe");

        // The mock provider: a token, and a subject with a profile. Its
        // authorize endpoint is never called — the provider's only part in
        // the loop is pointing the browser back, and the test does that with
        // the state the login already carries.
        let userinfo_subject = subject.clone();
        let provider = Router::new()
            .route(
                "/token",
                axum::routing::post(|| async {
                    axum::Json(serde_json::json!({"access_token": "mock-token"}))
                }),
            )
            .route(
                "/userinfo",
                get(move || {
                    let subject = userinfo_subject.clone();
                    async move {
                        axum::Json(serde_json::json!({
                            "sub": subject,
                            "email": "probe@example.test",
                            "name": "Probe",
                        }))
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock provider");
        let port = listener.local_addr().expect("mock address").port();
        tokio::spawn(async move { axum::serve(listener, provider).await });

        let dir = test_static_root();
        let state = test_state(&pool, dir, port);
        let key = state.config.session_key;
        let app = router(state);

        // GET /auth/login: the state cookie, and the authorize redirect.
        let login = app
            .clone()
            .oneshot(get_request("/auth/login", None))
            .await
            .expect("serve /auth/login");
        assert!(
            login.status().is_redirection(),
            "/auth/login redirects to the provider"
        );
        let login_cookie = set_cookie(&login, session::LOGIN_COOKIE).expect("login cookie set");
        let (csrf, _) = login_cookie.split_once('.').expect("state and verifier");
        assert_eq!(
            login
                .headers()
                .get(header::LOCATION)
                .expect("authorize redirect")
                .to_str()
                .expect("a location header is ascii")
                .split('?')
                .next()
                .expect("a path before the query"),
            format!("http://127.0.0.1:{port}/authorize")
        );

        // GET /auth/callback: the mock provider's answer, with the state
        // cookie exactly as the browser would return it.
        let callback = app
            .clone()
            .oneshot(get_request(
                &format!("/auth/callback?code=mock-code&state={csrf}"),
                Some(&format!("{}={}", session::LOGIN_COOKIE, login_cookie)),
            ))
            .await
            .expect("serve /auth/callback");
        assert!(
            callback.status().is_redirection(),
            "/auth/callback redirects to the app: {}",
            callback.status()
        );
        assert_eq!(
            callback
                .headers()
                .get(header::LOCATION)
                .expect("app redirect")
                .to_str()
                .expect("a location header is ascii"),
            "https://station.test/app"
        );
        // The session cookie, exactly as the browser stores and returns it:
        // raw Set-Cookie bytes, percent-encoding included.
        let session_cookie =
            set_cookie(&callback, session::SESSION_COOKIE).expect("session cookie set");
        // The Set-Cookie value is the jar's encoded form; the guard decodes
        // it before verifying, so the assertion does too.
        let decoded = cookie::Cookie::parse_encoded(format!(
            "{}={}",
            session::SESSION_COOKIE,
            session_cookie
        ))
        .expect("decode the minted cookie")
        .value()
        .to_owned();
        assert_eq!(
            session::verify(&key, &decoded).as_deref(),
            Some(subject.as_str()),
            "the cookie's signature covers the provider's subject"
        );

        // GET /app with that cookie: the guard must accept what the callback
        // itself minted, and resolve it to the account.
        let app_page = app
            .oneshot(get_request(
                "/app",
                Some(&format!("{}={}", session::SESSION_COOKIE, session_cookie)),
            ))
            .await
            .expect("serve /app");
        assert_eq!(
            app_page.status(),
            StatusCode::OK,
            "the guard must accept the session cookie the callback minted; \
             a rejection here is a login that can never complete"
        );

        let user = station_store::user_by_subject(&pool, &subject)
            .await
            .expect("query the user")
            .expect("the callback created the account");
        assert_eq!(user.email.as_deref(), Some("probe@example.test"));
        let projects = station_store::list_projects(&pool, user.id)
            .await
            .expect("list the user's projects");
        assert_eq!(projects.len(), 1, "first login seeds exactly one project");
        assert_eq!(projects[0].name, station_store::DEFAULT_PROJECT_NAME);

        // A second login refreshes the profile and does not make a second
        // "Main".
        let again = station_store::sign_in(&pool, &subject, Some("new@example.test"), None)
            .await
            .expect("sign in again");
        assert_eq!(again.id, user.id);
        assert_eq!(again.email.as_deref(), Some("new@example.test"));
        assert_eq!(
            station_store::list_projects(&pool, user.id)
                .await
                .expect("list again")
                .len(),
            1,
            "a second login must not duplicate the default project"
        );
    }

    /// Everything a project id unlocks is scoped to its owner: another
    /// person's id, and another person's job, look like ids that do not
    /// exist — `404`, never `403`, so the API cannot be used to discover what
    /// is there.
    #[tokio::test]
    async fn another_owners_project_is_answered_as_missing() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("cross-owner isolation");
            return;
        };
        let alice = crate::testdb::unique("alice");
        let bob = crate::testdb::unique("bob");
        let state = test_state(&pool, test_static_root(), 1);
        let key = state.config.session_key;
        let app = router(state);
        let alice_cookie = cookie(&key, &alice);
        let bob_cookie = cookie(&key, &bob);

        // Alice's first request provisions her workspace: exactly "Main".
        let listed = app
            .clone()
            .oneshot(get_request("/api/projects", Some(&alice_cookie)))
            .await
            .expect("list alice's projects");
        assert_eq!(listed.status(), StatusCode::OK);
        let alice_projects = json(listed).await;
        assert_eq!(
            alice_projects.as_array().expect("an array").len(),
            1,
            "first login seeds one project"
        );
        assert_eq!(alice_projects[0]["name"], "Main");

        let shared = crate::testdb::unique("Shared");
        let created = app
            .clone()
            .oneshot(post_json(
                "/api/projects",
                Some(&alice_cookie),
                &serde_json::json!({ "name": shared }),
            ))
            .await
            .expect("create alice's project");
        assert_eq!(created.status(), StatusCode::CREATED);
        let project_id = json(created).await["id"]
            .as_str()
            .expect("a project id")
            .to_owned();

        // Bob exists, separately: his own "Main", and no sight of Alice's.
        let bob_projects = json(
            app.clone()
                .oneshot(get_request("/api/projects", Some(&bob_cookie)))
                .await
                .expect("list bob's projects"),
        )
        .await;
        assert_eq!(bob_projects.as_array().expect("an array").len(), 1);
        assert_eq!(bob_projects[0]["name"], "Main");
        assert!(
            !bob_projects.to_string().contains(&project_id),
            "another owner's project id is not in the list"
        );

        // The same name is not taken across owners; it is taken within one.
        let duplicate = app
            .clone()
            .oneshot(post_json(
                "/api/projects",
                Some(&bob_cookie),
                &serde_json::json!({ "name": "Main" }),
            ))
            .await
            .expect("create bob's Main");
        assert_eq!(
            duplicate.status(),
            StatusCode::BAD_REQUEST,
            "Main is unique per owner"
        );

        // Alice queues work in her project; Bob cannot see or touch it.
        let queued = app
            .clone()
            .oneshot(post_json(
                &format!("/api/projects/{project_id}/ingest"),
                Some(&alice_cookie),
                &serde_json::json!({ "text": "你好" }),
            ))
            .await
            .expect("queue alice's paste");
        assert_eq!(queued.status(), StatusCode::ACCEPTED);
        let job_id = json(queued).await["id"]
            .as_str()
            .expect("a job id")
            .to_owned();

        let checks: Vec<(String, Method, Option<serde_json::Value>)> = vec![
            (
                format!("/api/projects/{project_id}/queue"),
                Method::GET,
                None,
            ),
            (
                format!("/api/projects/{project_id}/dictionary"),
                Method::GET,
                None,
            ),
            (
                format!("/api/projects/{project_id}/jobs"),
                Method::GET,
                None,
            ),
            (
                format!("/api/projects/{project_id}/jobs/active"),
                Method::GET,
                None,
            ),
            (
                format!("/api/projects/{project_id}"),
                Method::PATCH,
                Some(serde_json::json!({ "name": "Stolen" })),
            ),
            (format!("/api/projects/{project_id}"), Method::DELETE, None),
            (
                format!("/api/projects/{project_id}/ingest"),
                Method::POST,
                Some(serde_json::json!({ "text": "你好" })),
            ),
            (
                format!("/api/projects/{project_id}/review"),
                Method::POST,
                Some(serde_json::json!({
                    "word_id": uuid::Uuid::new_v4(),
                    "rating": "good",
                })),
            ),
            (format!("/api/jobs/{job_id}"), Method::GET, None),
            (format!("/api/jobs/{job_id}/cancel"), Method::POST, None),
        ];
        for (uri, method, body) in checks {
            let response = app
                .clone()
                .oneshot(request(method.clone(), &uri, Some(&bob_cookie), body))
                .await
                .expect("serve the cross-owner request");
            assert_eq!(
                response.status(),
                StatusCode::NOT_FOUND,
                "{method} {uri} must look missing to another owner, not forbidden"
            );
        }

        // Bob's job list is his own, and his stats count his own projects.
        let jobs = json(
            app.clone()
                .oneshot(get_request("/api/jobs", Some(&bob_cookie)))
                .await
                .expect("list bob's jobs"),
        )
        .await;
        assert!(
            !jobs.to_string().contains(&job_id),
            "an owner's job list holds only their jobs"
        );
        let stats = json(
            app.clone()
                .oneshot(get_request("/api/stats", Some(&bob_cookie)))
                .await
                .expect("bob's stats"),
        )
        .await;
        assert!(
            !stats.to_string().contains(&shared),
            "stats count only the caller's projects"
        );

        // The agent pages are behind the session now, and read the caller's
        // archive: Alice's project is 404 to Bob and present to Alice.
        let bob_page = app
            .clone()
            .oneshot(get_request(&format!("/agents/{shared}"), Some(&bob_cookie)))
            .await
            .expect("bob asks for alice's project");
        assert_eq!(bob_page.status(), StatusCode::NOT_FOUND);

        let alice_page = app
            .clone()
            .oneshot(get_request(
                &format!("/agents/{shared}"),
                Some(&alice_cookie),
            ))
            .await
            .expect("alice asks for her project");
        assert_eq!(alice_page.status(), StatusCode::OK);

        let bob_index = app
            .clone()
            .oneshot(get_request("/agents", Some(&bob_cookie)))
            .await
            .expect("bob's agent index");
        assert_eq!(bob_index.status(), StatusCode::OK);
        assert!(
            !html(bob_index).await.contains(&shared),
            "the agent index lists only the caller's projects"
        );
        let alice_index = app
            .oneshot(get_request("/agents", Some(&alice_cookie)))
            .await
            .expect("alice's agent index");
        assert!(html(alice_index).await.contains(&shared));
    }

    /// The agent page shows dialogue hints under their own heading, with the
    /// signal and evidence, and never as an error or a review.
    #[tokio::test]
    async fn the_agent_page_lists_dialogue_hints_separately() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("the agent page's dialogue hints");
            return;
        };
        let subject = crate::testdb::unique("hinted");
        let state = test_state(&pool, test_static_root(), 1);
        let key = state.config.session_key;
        let app = router(state);
        let cookie = cookie(&key, &subject);

        // The first request provisions the account and its "Main".
        let listed = app
            .clone()
            .oneshot(get_request("/api/projects", Some(&cookie)))
            .await
            .expect("list the projects");
        let projects = json(listed).await;
        let project_id = projects[0]["id"]
            .as_str()
            .expect("a project id")
            .parse::<uuid::Uuid>()
            .expect("a uuid");

        // Stand in for the worker's dialogue ingest: one indexed dump, one
        // validated hint, no review.
        let user = station_store::resolve_user(&pool, &subject)
            .await
            .expect("the account provisioned by the first request");
        let sliced = station_store::SlicedDump {
            sentences: vec![station_store::SlicedSentence {
                text: "我学习中文。".to_owned(),
                words: vec!["我".to_owned(), "学习".to_owned(), "中文".to_owned()],
            }],
        };
        let indexed =
            station_store::index_dump(&pool, user.id, project_id, "我学习中文。", &sliced, true)
                .await
                .expect("index the dialogue");
        let targets = station_store::dump_hint_targets(&pool, user.id, indexed.dump_id)
            .await
            .expect("the dialogue's words");
        let study = targets
            .iter()
            .find(|target| target.hanzi == "学习")
            .expect("学习 is in the dialogue");
        station_store::insert_hints(
            &pool,
            user.id,
            project_id,
            indexed.dump_id,
            &[station_store::WordHintDraft {
                word_id: study.word_id,
                signal: "repeated".to_owned(),
                confidence: 0.8,
                evidence: "我学习，学习中文。".to_owned(),
            }],
        )
        .await
        .expect("store the hint");

        let page = app
            .oneshot(get_request("/agents/Main", Some(&cookie)))
            .await
            .expect("the agent page");
        assert_eq!(page.status(), StatusCode::OK);
        let page = html(page).await;
        assert!(
            page.contains("Suspected difficult"),
            "hints have their own heading: {page}"
        );
        assert!(page.contains("学习"));
        assert!(page.contains("repeated"));
        assert!(
            page.contains("not reviews"),
            "the page says a hint is not a review"
        );
    }

    /// The state every test serves from: a real pool, a model that is never
    /// asked anything, and a provider URL that is never reached unless the
    /// test Is the login round trip.
    fn test_state(pool: &sqlx::PgPool, dir: PathBuf, port: u16) -> AppState {
        static ENV: Once = Once::new();
        ENV.call_once(|| {
            // SAFETY: the test binary is single-threaded before tokio starts,
            // and the value is never changed again.
            unsafe { std::env::set_var("OPENCODE_API_KEY", "test") };
        });
        AppState {
            pool: pool.clone(),
            llm: station_pipeline::Llm::from_env(
                "test-model",
                station_pipeline::DEFAULT_LLM_MAX_TOKENS,
            )
            .expect("llm"),
            scheduler: station_srs::Scheduler::new(station_srs::Parameters::fsrs6(), 0.9)
                .expect("scheduler"),
            config: Config {
                base_url: Url::parse("https://station.test").expect("parse base url"),
                static_root: dir,
                insecure_cookies: false,
                session_max_age_days: 30,
                session_key: [7u8; 32],
                max_new_cards: 1,
                max_due_cards: 1,
                srs_algorithm: station_srs_components::Algorithm::Frequency,
                tutor_sentences: 1,
                tutor_words: 1,
                oidc: Oidc {
                    authorization_endpoint: Url::parse(&format!(
                        "http://127.0.0.1:{port}/authorize"
                    ))
                    .expect("parse authorize url"),
                    token_endpoint: Url::parse(&format!("http://127.0.0.1:{port}/token"))
                        .expect("parse token url"),
                    userinfo_endpoint: Url::parse(&format!("http://127.0.0.1:{port}/userinfo"))
                        .expect("parse userinfo url"),
                    client_id: "test".to_owned(),
                    client_secret: None,
                },
            },
        }
    }

    /// The app shell the guarded /app serves.
    fn test_static_root() -> PathBuf {
        let dir = std::env::temp_dir().join(crate::testdb::unique("station-app-shell"));
        std::fs::create_dir_all(&dir).expect("mkdir static root");
        std::fs::write(dir.join("index.html"), "<html></html>").expect("write index.html");
        dir
    }

    fn cookie(key: &[u8; 32], subject: &str) -> String {
        format!(
            "{}={}",
            session::SESSION_COOKIE,
            session::mint(key, 30, subject)
        )
    }

    /// A GET with an optional Cookie header.
    fn get_request(uri: &str, cookie: Option<&str>) -> Request<Body> {
        request(Method::GET, uri, cookie, None)
    }

    /// A POST with a JSON body.
    fn post_json(uri: &str, cookie: Option<&str>, body: &serde_json::Value) -> Request<Body> {
        request(Method::POST, uri, cookie, Some(body.clone()))
    }

    fn request(
        method: Method,
        uri: &str,
        cookie: Option<&str>,
        body: Option<serde_json::Value>,
    ) -> Request<Body> {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, HeaderValue::from_str(cookie).expect(""));
        }
        match body {
            Some(body) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .expect("request"),
            None => builder.body(Body::empty()).expect("request"),
        }
    }

    /// The value a browser would hold after a Set-Cookie: everything after
    /// the `=` up to the first attribute separator, untouched.
    fn set_cookie(response: &Response, name: &str) -> Option<String> {
        response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|raw| raw.starts_with(&format!("{name}=")))
            .map(|raw| {
                raw.split_once('=')
                    .expect("a Set-Cookie carries a value")
                    .1
                    .split(';')
                    .next()
                    .expect("a value before the attributes")
                    .to_owned()
            })
    }

    async fn json(response: Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read the body");
        serde_json::from_slice(&bytes).expect("a JSON body")
    }

    async fn html(response: Response) -> String {
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read the body");
        String::from_utf8(bytes.to_vec()).expect("utf-8 html")
    }
}
