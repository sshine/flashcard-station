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
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::{
    agents, api, device,
    error::ApiError,
    frontpage, oidc, session,
    state::{AppState, CurrentUser},
};

/// The whole service.
pub fn router(state: AppState) -> Router {
    let index = state.config.static_root.join("index.html");
    // The narrated explainer is public, like the front page and the static
    // assets: a page of paper, ink and its own narration, with no workspace
    // data behind it. The route covers the bare `/how` the front page links
    // to; its relative assets resolve under `/how/` through its own <base>.
    let how_index = state.config.static_root.join("how/index.html");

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

    // The device handoff's public half: the waiting browser's screen and its
    // poll. Never cached — both carry or consume a one-time capability.
    let device_pages = Router::new()
        .route("/auth/device", get(device::page))
        .route("/auth/device/status", get(device::status))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        ));

    // The recited-word door: public, read-only, and carrying no session. The
    // phrase is the capability, so a referrer must not leak it onward and a
    // cache must not keep the answer.
    let recited_pages = Router::new()
        .route("/a/{phrase}", get(agents::recited_index))
        .route("/a/{phrase}/{project}", get(agents::recited_project))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            header::HeaderValue::from_static("no-referrer"),
        ));

    // The two forms that need a session: approving another browser, and
    // rotating one's own phrase. SameSite=Lax keeps another site's form from
    // carrying the cookie; the approval handler also checks Origin.
    let forms = Router::new()
        .route("/auth/device/approve", post(device::approve))
        .route("/agents/rotate", post(agents::rotate))
        .route_layer(middleware::from_fn_with_state(state.clone(), guard));

    Router::new()
        .route("/", get(frontpage::page))
        .route_service("/how", ServeFile::new(how_index))
        .route("/auth/login", get(oidc::login))
        .route("/auth/callback", get(oidc::callback))
        .route("/auth/logout", get(oidc::logout))
        .merge(agents_pages)
        .merge(device_pages)
        .merge(recited_pages)
        .merge(forms)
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
    // The API and the agent pages say their own caching; the device page and
    // the recited door carry a capability and must not be cached at all.
    let quiet = path.starts_with("/api")
        || path.starts_with("/agents")
        || path.starts_with("/a/")
        || path.starts_with("/auth/device");
    if !quiet {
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
    let Some(subject) = session::subject(request.headers(), &state.config.session_key) else {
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
///
/// That reader is [`session::subject`], shared with the device page: what the
/// guard accepts, the device approval page accepts too.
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
        let (login_name, login_value) =
            set_login_cookie(&login).expect("the state-named login cookie");
        let csrf = login_name
            .strip_prefix(session::LOGIN_COOKIE_PREFIX)
            .expect("the cookie is named for its state");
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
                Some(&format!("{login_name}={login_value}")),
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

    /// The explainer at `/how` is public: no session, no redirect, and the
    /// bare path the front page links to answers with its own entry file
    /// (its <base> makes the relative player assets resolve under `/how/`).
    #[tokio::test]
    async fn the_explainer_is_public_and_served_from_the_static_root() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("the explainer route");
            return;
        };
        let dir = std::env::temp_dir().join(crate::testdb::unique("how-static"));
        std::fs::create_dir_all(dir.join("how")).expect("mkdir how");
        std::fs::write(
            dir.join("how/index.html"),
            "<html><body>How the station remembers</body></html>",
        )
        .expect("write the explainer entry");
        let state = test_state(&pool, dir, 1);
        let app = router(state);
        let response = app
            .oneshot(get_request("/how", None))
            .await
            .expect("serve /how");
        assert_eq!(response.status(), StatusCode::OK);
        assert!(html(response).await.contains("How the station remembers"));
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

        // A word for the cross-owner word route: Alice indexes 牙膏 and 牙刷,
        // and Bob must not be able to ask for either through her project.
        let alice_user = station_store::resolve_user(&pool, &alice)
            .await
            .expect("alice's account");
        let project_uuid = project_id
            .parse::<uuid::Uuid>()
            .expect("the project id is a uuid");
        let sliced = station_store::SlicedDump {
            sentences: vec![station_store::SlicedSentence {
                text: "我买牙膏和牙刷。".to_owned(),
                words: vec!["牙膏".to_owned(), "牙刷".to_owned()],
            }],
        };
        station_store::index_dump(
            &pool,
            alice_user.id,
            project_uuid,
            "我买牙膏和牙刷。",
            &sliced,
            false,
        )
        .await
        .expect("index alice's words");
        let alice_words = station_store::words_of_project(&pool, alice_user.id, project_uuid)
            .await
            .expect("alice's dictionary");
        let word_id = alice_words
            .iter()
            .find(|word| word.hanzi == "牙膏")
            .expect("牙膏 is in alice's dictionary")
            .word_id;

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
                format!("/api/projects/{project_id}/words/{word_id}/helpers"),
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
            (
                format!("/api/loads/{}/unload", uuid::Uuid::new_v4()),
                Method::POST,
                None,
            ),
            (
                format!("/api/loads/{}/restore", uuid::Uuid::new_v4()),
                Method::POST,
                None,
            ),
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

        // Alice's own word route answers, with the shared-character helper
        // 牙刷; a word id that is not in her project is missing.
        let helper_response = app
            .clone()
            .oneshot(get_request(
                &format!("/api/projects/{project_id}/words/{word_id}/helpers"),
                Some(&alice_cookie),
            ))
            .await
            .expect("alice asks for her word's helpers");
        assert_eq!(helper_response.status(), StatusCode::OK);
        let helper_body = json(helper_response).await;
        assert_eq!(helper_body["target"]["hanzi"], "牙膏");
        assert_eq!(helper_body["helpers"][0]["hanzi"], "牙刷");
        assert_eq!(helper_body["helpers"][0]["kind"], "shared-character");

        let unknown_word = uuid::Uuid::new_v4();
        let missing = app
            .clone()
            .oneshot(get_request(
                &format!("/api/projects/{project_id}/words/{unknown_word}/helpers"),
                Some(&alice_cookie),
            ))
            .await
            .expect("alice asks for a word that is not there");
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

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

    /// The agent page leads with the words recent reviews say the owner
    /// struggles with: hanzi, pinyin, gloss, HSK level and the Again/Hard
    /// counts, capped by the configured number. A project with no reviews
    /// renders without the section, and another owner's project is missing.
    #[tokio::test]
    async fn the_agent_page_emphasises_recently_struggled_words() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("the agent page's struggled words");
            return;
        };
        let subject = crate::testdb::unique("struggled");
        let mut state = test_state(&pool, test_static_root(), 1);
        state.config.tutor_struggled_words = 2;
        let key = state.config.session_key;
        let app = router(state);
        let alice = cookie(&key, &subject);
        let name = crate::testdb::unique("Struggled");

        let created = app
            .clone()
            .oneshot(post_json(
                "/api/projects",
                Some(&alice),
                &serde_json::json!({ "name": name }),
            ))
            .await
            .expect("create the project");
        assert_eq!(created.status(), StatusCode::CREATED);
        let project_id = json(created).await["id"]
            .as_str()
            .expect("a project id")
            .parse::<uuid::Uuid>()
            .expect("a uuid");

        let user = station_store::resolve_user(&pool, &subject)
            .await
            .expect("the account provisioned by the request");
        let hanzi = ["强调", "复习", "闯关"];
        let text = "强调，复习，闯关。";
        let sliced = station_store::SlicedDump {
            sentences: vec![station_store::SlicedSentence {
                text: text.to_owned(),
                words: hanzi.iter().map(|word| (*word).to_owned()).collect(),
            }],
        };
        station_store::index_dump(&pool, user.id, project_id, text, &sliced, false)
            .await
            .expect("index the words");
        let words = station_store::words_of_project(&pool, user.id, project_id)
            .await
            .expect("the project's dictionary");
        for word in &words {
            station_store::update_word_dictionary(
                &pool,
                user.id,
                word.word_id,
                &format!("pin-{}", word.hanzi),
                &format!("gloss-{}", word.hanzi),
                "verb",
                Some(4),
            )
            .await
            .expect("the word's dictionary entry");
        }
        let word_id = |hanzi: &str| {
            words
                .iter()
                .find(|word| word.hanzi == hanzi)
                .expect("a seeded word")
                .word_id
        };

        let scheduler =
            station_srs::Scheduler::new(station_srs::Parameters::fsrs6(), 0.9).expect("scheduler");
        let now = chrono::Utc::now();
        for (hanzi, rating) in [
            ("强调", station_srs::Rating::Again),
            ("复习", station_srs::Rating::Again),
            ("闯关", station_srs::Rating::Hard),
        ] {
            station_store::review_word(
                &pool,
                user.id,
                project_id,
                word_id(hanzi),
                rating,
                now,
                &scheduler,
            )
            .await
            .expect("review the word");
        }

        let page = app
            .clone()
            .oneshot(get_request(&format!("/agents/{name}"), Some(&alice)))
            .await
            .expect("the agent page");
        assert_eq!(page.status(), StatusCode::OK);
        let page = html(page).await;
        let heading = page
            .find("Words to emphasise in this conversation")
            .unwrap_or_else(|| panic!("the emphasis section is missing: {page}"));
        let vocabulary = page
            .find("This project's vocabulary")
            .expect("the vocabulary section");
        assert!(heading < vocabulary, "the emphasis section leads: {page}");
        assert!(
            page.contains("Build two or three new sentences"),
            "the page tells the tutor what to do with the list: {page}"
        );
        assert!(page.contains("强调"));
        assert!(page.contains("pin-强调"));
        assert!(page.contains("gloss-强调"));
        assert!(page.contains("HSK 4"));
        assert!(
            page.contains("Again 1 in the last 30 days"),
            "the reason names the count and window: {page}"
        );
        assert!(
            !page.contains("Hard 1"),
            "the cap keeps the two Again reviews and drops the Hard one: {page}"
        );

        // A project with no reviews renders as it always did: no section.
        let fresh = crate::testdb::unique("Fresh");
        app.clone()
            .oneshot(post_json(
                "/api/projects",
                Some(&alice),
                &serde_json::json!({ "name": fresh }),
            ))
            .await
            .expect("create the empty project");
        let page = app
            .clone()
            .oneshot(get_request(&format!("/agents/{fresh}"), Some(&alice)))
            .await
            .expect("the empty project's agent page");
        assert_eq!(page.status(), StatusCode::OK);
        assert!(
            !html(page)
                .await
                .contains("Words to emphasise in this conversation"),
            "no reviews means no emphasis section"
        );

        // Another owner asking for Alice's project gets the same 404 as any
        // other missing project, never her words.
        let bob = cookie(&key, &crate::testdb::unique("bob-struggle"));
        let missing = app
            .oneshot(get_request(&format!("/agents/{name}"), Some(&bob)))
            .await
            .expect("bob asks for alice's project");
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    }

    /// The full handoff: a signed-out browser asks, a signed-in browser
    /// approves, and the waiter picks the session up exactly once while the
    /// approver keeps its own.
    #[tokio::test]
    async fn a_device_login_is_approved_elsewhere_and_consumed_once() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("the device handoff");
            return;
        };
        let approver = crate::testdb::unique("approver");
        let state = test_state(&pool, test_static_root(), 1);
        let key = state.config.session_key;
        let app = router(state);
        let approver_cookie = cookie(&key, &approver);
        let ip = crate::testdb::unique("ip");

        // The waiting browser: no session, a phone's user agent, and an
        // address of its own so the rate limit is this test's.
        let waiting = with_headers(
            get_request("/auth/device", None),
            &[
                (
                    "user-agent",
                    "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) Firefox/128.0",
                ),
                ("x-forwarded-for", &ip),
            ],
        );
        let response = app
            .clone()
            .oneshot(waiting)
            .await
            .expect("serve /auth/device");
        assert_eq!(response.status(), StatusCode::OK);
        let raw_cookie =
            raw_set_cookie(&response, crate::device::DEVICE_COOKIE).expect("a device cookie");
        assert!(
            raw_cookie.contains("HttpOnly"),
            "the secret is not script-readable"
        );
        assert!(raw_cookie.contains("SameSite=Lax"), "{raw_cookie}");
        let device_cookie =
            set_cookie(&response, crate::device::DEVICE_COOKIE).expect("the secret's value");
        let page = html(response).await;
        assert!(page.contains("<svg"), "the QR is inline SVG");
        assert!(
            page.contains("auth/device"),
            "the QR names this page: {page}"
        );
        let code = code_on(&page);
        assert_eq!(code.len(), 8);
        assert!(page.contains(&crate::device::format_code(&code)));

        // A pod restart between create and approve loses nothing: the pending
        // login is a row, and a second service instance reads it with the same
        // session key.
        let restarted = router(test_state(&pool, test_static_root(), 1));

        // The approver sees what is asking and approves it.
        let preview = restarted
            .clone()
            .oneshot(get_request(
                &format!("/auth/device?code={}", crate::device::format_code(&code)),
                Some(&approver_cookie),
            ))
            .await
            .expect("serve the preview");
        assert_eq!(preview.status(), StatusCode::OK);
        let preview = html(preview).await;
        assert!(preview.contains("Approve sign-in"));
        assert!(
            preview.contains("iPhone"),
            "the user agent is shown: {preview}"
        );

        let approved = restarted
            .clone()
            .oneshot(approve(
                &approver_cookie,
                &crate::device::format_code(&code),
                &ip,
            ))
            .await
            .expect("serve the approval");
        assert_eq!(approved.status(), StatusCode::SEE_OTHER);
        assert!(
            approved
                .headers()
                .get(header::LOCATION)
                .expect("an approval redirect")
                .to_str()
                .expect("ascii")
                .contains("approved=1")
        );

        // The waiter polls the restarted instance: the answer carries the
        // session.
        let status = restarted
            .clone()
            .oneshot(get_request(
                "/auth/device/status",
                Some(&format!("{}={device_cookie}", crate::device::DEVICE_COOKIE)),
            ))
            .await
            .expect("serve the status");
        assert_eq!(status.status(), StatusCode::OK);
        let session_cookie =
            set_cookie(&status, session::SESSION_COOKIE).expect("a session cookie");
        assert_eq!(json(status).await["status"], "approved");
        let decoded =
            cookie::Cookie::parse_encoded(format!("{}={session_cookie}", session::SESSION_COOKIE))
                .expect("decode the minted cookie")
                .value()
                .to_owned();
        assert_eq!(
            session::verify(&key, &decoded).as_deref(),
            Some(approver.as_str()),
            "the waiter's session is the approver's identity"
        );

        let app_page = restarted
            .clone()
            .oneshot(get_request(
                "/app",
                Some(&format!("{}={session_cookie}", session::SESSION_COOKIE)),
            ))
            .await
            .expect("the waiter opens the app");
        assert_eq!(app_page.status(), StatusCode::OK);

        // Exactly once: the same secret answers "consumed" the second time.
        let again = restarted
            .clone()
            .oneshot(get_request(
                "/auth/device/status",
                Some(&format!("{}={device_cookie}", crate::device::DEVICE_COOKIE)),
            ))
            .await
            .expect("serve the second status");
        assert_eq!(json(again).await["status"], "consumed");

        // And the approver's own session is untouched.
        let approver_page = app
            .clone()
            .oneshot(get_request("/app", Some(&approver_cookie)))
            .await
            .expect("the approver keeps its session");
        assert_eq!(approver_page.status(), StatusCode::OK);

        // The row is spent and names its approver, and neither secret is in it.
        let approver_id = station_store::user_by_subject(&pool, &approver)
            .await
            .expect("query the approver")
            .expect("the approver logged in");
        let row = sqlx::query!(
            "SELECT status, approved_by, secret_hash FROM device_logins WHERE code_hash = $1",
            sha256(code.as_bytes())
        )
        .fetch_one(&pool)
        .await
        .expect("the device row");
        assert_eq!(row.status, "consumed");
        assert_eq!(row.approved_by, Some(approver_id.id));
        assert_eq!(row.secret_hash, sha256(device_cookie.as_bytes()));
        assert_ne!(
            row.secret_hash,
            device_cookie.as_bytes(),
            "only the hash is stored"
        );
    }

    /// Expired, used, wrong and cross-site codes have plain answers, and none
    /// of them signs anyone in.
    #[tokio::test]
    async fn a_device_code_that_cannot_be_approved_is_answered_plainly() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("wrong, expired and used device codes");
            return;
        };
        let approver = crate::testdb::unique("approver");
        let state = test_state(&pool, test_static_root(), 1);
        let key = state.config.session_key;
        let app = router(state);
        let approver_cookie = cookie(&key, &approver);
        let ip = crate::testdb::unique("ip");

        // Wrong: not a code this station made.
        let wrong = app
            .clone()
            .oneshot(get_request(
                "/auth/device?code=ZZZZ-ZZZZ",
                Some(&approver_cookie),
            ))
            .await
            .expect("serve a wrong code");
        assert_eq!(wrong.status(), StatusCode::NOT_FOUND);
        let wrong_approval = app
            .clone()
            .oneshot(approve(&approver_cookie, "ZZZZ-ZZZZ", &ip))
            .await
            .expect("approve a wrong code");
        assert_eq!(wrong_approval.status(), StatusCode::NOT_FOUND);

        // Expired: the row is past its TTL before anyone approves it.
        let code = create_device_code(&app, &crate::testdb::unique("ip")).await;
        sqlx::query!(
            "UPDATE device_logins SET expires_at = now() - interval '1 minute'
             WHERE code_hash = $1",
            sha256(code.as_bytes())
        )
        .execute(&pool)
        .await
        .expect("expire the device login");
        let expired = app
            .clone()
            .oneshot(get_request(
                &format!("/auth/device?code={code}"),
                Some(&approver_cookie),
            ))
            .await
            .expect("serve an expired code");
        assert_eq!(expired.status(), StatusCode::GONE);
        let expired_approval = app
            .clone()
            .oneshot(approve(&approver_cookie, &code, &ip))
            .await
            .expect("approve an expired code");
        assert_eq!(expired_approval.status(), StatusCode::GONE);

        // A cross-site form is refused before the code is looked at, and the
        // code still works afterwards from this site.
        let code = create_device_code(&app, &crate::testdb::unique("ip")).await;
        let csrf = with_headers(
            approve(&approver_cookie, &code, &ip),
            &[("origin", "https://evil.test")],
        );
        let refused = app.clone().oneshot(csrf).await.expect("serve the csrf");
        assert_eq!(refused.status(), StatusCode::FORBIDDEN);

        let approved = app
            .clone()
            .oneshot(approve(&approver_cookie, &code, &ip))
            .await
            .expect("approve from this site");
        assert_eq!(approved.status(), StatusCode::SEE_OTHER);

        // Used: once approved and consumed, the code is gone for good.
        let device = create_device_login(&app).await;
        let approval = app
            .clone()
            .oneshot(approve(&approver_cookie, &device.code, &ip))
            .await
            .expect("approve a fresh code");
        assert_eq!(approval.status(), StatusCode::SEE_OTHER);
        let consumed = app
            .clone()
            .oneshot(get_request(
                "/auth/device/status",
                Some(&format!(
                    "{}={}",
                    crate::device::DEVICE_COOKIE,
                    device.secret
                )),
            ))
            .await
            .expect("consume the code");
        assert_eq!(json(consumed).await["status"], "approved");
        let used = app
            .clone()
            .oneshot(get_request(
                &format!("/auth/device?code={}", device.code),
                Some(&approver_cookie),
            ))
            .await
            .expect("preview a used code");
        assert_eq!(used.status(), StatusCode::GONE);
    }

    /// The create route is unauthenticated: one address gets a budget, and the
    /// budget is a plain 429 rather than a new code.
    #[tokio::test]
    async fn creating_device_codes_is_rate_limited_per_address() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("the device create rate limit");
            return;
        };
        let state = test_state(&pool, test_static_root(), 1);
        let app = router(state);
        let ip = crate::testdb::unique("ip");

        for attempt in 0..20 {
            let response = app
                .clone()
                .oneshot(with_headers(
                    get_request("/auth/device", None),
                    &[("x-forwarded-for", &ip)],
                ))
                .await
                .expect("serve /auth/device");
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "attempt {attempt} is within the budget"
            );
        }
        let limited = app
            .oneshot(with_headers(
                get_request("/auth/device", None),
                &[("x-forwarded-for", &ip)],
            ))
            .await
            .expect("serve the over-budget request");
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    /// A recited phrase is a read-only door into one person's pages: it sets no
    /// cookie, cannot reach the API, and another person's phrase is a 404.
    #[tokio::test]
    async fn a_recited_phrase_opens_only_its_owners_pages_without_a_session() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("the recited-word door");
            return;
        };
        let alice = crate::testdb::unique("alice");
        let bob = crate::testdb::unique("bob");
        let state = test_state(&pool, test_static_root(), 1);
        let key = state.config.session_key;
        let app = router(state);
        let alice_cookie = cookie(&key, &alice);
        let bob_cookie = cookie(&key, &bob);
        let ip = crate::testdb::unique("ip");

        // Alice owns a named project; Bob's index must not list it.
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

        let alice_page = app
            .clone()
            .oneshot(agents(&alice_cookie, &ip))
            .await
            .expect("alice's agent index");
        assert_eq!(alice_page.status(), StatusCode::OK);
        let alice_page = html(alice_page).await;
        assert!(
            alice_page.contains("Recite these five words"),
            "the signed-in page shows the phrase"
        );
        let alice_phrase = phrase_on(&alice_page);

        // The model's door: no cookie in, no cookie out.
        let recited = app
            .clone()
            .oneshot(get_request(&format!("/a/{alice_phrase}"), None))
            .await
            .expect("open the recited index");
        assert_eq!(recited.status(), StatusCode::OK);
        assert_eq!(
            recited.headers().get(header::CACHE_CONTROL),
            Some(&HeaderValue::from_static("no-store"))
        );
        assert!(
            recited.headers().get(header::SET_COOKIE).is_none(),
            "the recited door never mints a session"
        );
        let recited = html(recited).await;
        assert!(recited.contains(&shared));
        assert!(recited.contains("read-only view"));
        assert!(!recited.contains("station_session"));

        let manual = app
            .clone()
            .oneshot(get_request(&format!("/a/{alice_phrase}/{shared}"), None))
            .await
            .expect("open alice's project manual");
        assert_eq!(manual.status(), StatusCode::OK);
        let manual = html(manual).await;
        assert!(manual.contains("your operating manual"));
        assert!(manual.contains("read-only view"));

        // Nothing write-shaped: the API wants a session, and a POST to the
        // recited page is not a route.
        let api = app
            .clone()
            .oneshot(get_request("/api/projects", None))
            .await
            .expect("the API without a session");
        assert_eq!(api.status(), StatusCode::UNAUTHORIZED);
        let mut post = Request::builder()
            .method(Method::POST)
            .uri(format!("/a/{alice_phrase}"))
            .body(Body::empty())
            .expect("a POST request");
        post.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        let posted = app
            .clone()
            .oneshot(post)
            .await
            .expect("POST to the recited page");
        assert_eq!(posted.status(), StatusCode::METHOD_NOT_ALLOWED);

        // Bob's phrase is Bob's: Alice's project is not on it, and her
        // project name is a 404 through it.
        let bob_page = app
            .clone()
            .oneshot(agents(&bob_cookie, &ip))
            .await
            .expect("bob's agent index");
        let bob_phrase = phrase_on(&html(bob_page).await);
        assert_ne!(bob_phrase, alice_phrase);
        let bob_index = app
            .clone()
            .oneshot(get_request(&format!("/a/{bob_phrase}"), None))
            .await
            .expect("open bob's recited index");
        assert_eq!(bob_index.status(), StatusCode::OK);
        assert!(!html(bob_index).await.contains(&shared));
        let stolen = app
            .oneshot(get_request(&format!("/a/{bob_phrase}/{shared}"), None))
            .await
            .expect("bob's phrase asks for alice's project");
        assert_eq!(stolen.status(), StatusCode::NOT_FOUND);
    }

    /// Rotation replaces the phrase and kills the old URL immediately; an
    /// expired phrase is gone, and a phrase nobody made is not found.
    #[tokio::test]
    async fn rotating_a_phrase_ends_the_previous_one() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("phrase rotation");
            return;
        };
        let alice = crate::testdb::unique("alice");
        let state = test_state(&pool, test_static_root(), 1);
        let key = state.config.session_key;
        let app = router(state);
        let alice_cookie = cookie(&key, &alice);
        let ip = crate::testdb::unique("ip");

        let first = phrase_on(
            &html(
                app.clone()
                    .oneshot(agents(&alice_cookie, &ip))
                    .await
                    .expect("the first agent index"),
            )
            .await,
        );

        // A page view is not a rotation: the same phrase comes back.
        let again = phrase_on(
            &html(
                app.clone()
                    .oneshot(agents(&alice_cookie, &ip))
                    .await
                    .expect("the agent index again"),
            )
            .await,
        );
        assert_eq!(again, first, "a reload shows the phrase it already has");

        let rotated = app
            .clone()
            .oneshot(with_headers(
                post_form("/agents/rotate", Some(&alice_cookie), ""),
                &[("x-forwarded-for", &ip)],
            ))
            .await
            .expect("rotate the phrase");
        assert_eq!(rotated.status(), StatusCode::SEE_OTHER);

        let second = phrase_on(
            &html(
                app.clone()
                    .oneshot(agents(&alice_cookie, &ip))
                    .await
                    .expect("the rotated agent index"),
            )
            .await,
        );
        assert_ne!(second, first);
        let old = app
            .clone()
            .oneshot(get_request(&format!("/a/{first}"), None))
            .await
            .expect("open the old phrase");
        assert_eq!(old.status(), StatusCode::GONE);
        let new = app
            .clone()
            .oneshot(get_request(&format!("/a/{second}"), None))
            .await
            .expect("open the new phrase");
        assert_eq!(new.status(), StatusCode::OK);

        // Expiry, without waiting a day.
        sqlx::query!(
            "UPDATE agent_phrases SET expires_at = now() - interval '1 minute'
             WHERE phrase_hash = $1",
            crate::phrase::hash(&second)
        )
        .execute(&pool)
        .await
        .expect("expire the phrase");
        let expired = app
            .clone()
            .oneshot(get_request(&format!("/a/{second}"), None))
            .await
            .expect("open the expired phrase");
        assert_eq!(expired.status(), StatusCode::GONE);

        // Nobody made this one, and a malformed one is not a lookup.
        let unknown = app
            .clone()
            .oneshot(get_request("/a/zinc-zephyr-zebra-yarn-yacht", None))
            .await
            .expect("open a phrase nobody made");
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        let malformed = app
            .oneshot(get_request("/a/not-a-phrase", None))
            .await
            .expect("open a malformed phrase");
        assert_eq!(malformed.status(), StatusCode::NOT_FOUND);
    }

    /// The rotate button has a budget too, and a spent budget leaves the
    /// current phrase working.
    #[tokio::test]
    async fn rotating_a_phrase_is_rate_limited_per_person() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("the phrase rotation rate limit");
            return;
        };
        let alice = crate::testdb::unique("alice");
        let state = test_state(&pool, test_static_root(), 1);
        let key = state.config.session_key;
        let app = router(state);
        let alice_cookie = cookie(&key, &alice);
        let ip = crate::testdb::unique("ip");

        // The index creates the first phrase, which is not a rotation.
        let _ = app
            .clone()
            .oneshot(agents(&alice_cookie, &ip))
            .await
            .expect("the first agent index");

        for attempt in 0..5 {
            let rotated = app
                .clone()
                .oneshot(with_headers(
                    post_form("/agents/rotate", Some(&alice_cookie), ""),
                    &[("x-forwarded-for", &ip)],
                ))
                .await
                .expect("rotate within the budget");
            assert_eq!(
                rotated.status(),
                StatusCode::SEE_OTHER,
                "rotation {attempt} is within the budget"
            );
        }
        let limited = app
            .clone()
            .oneshot(with_headers(
                post_form("/agents/rotate", Some(&alice_cookie), ""),
                &[("x-forwarded-for", &ip)],
            ))
            .await
            .expect("rotate over the budget");
        assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);

        let page = app
            .oneshot(agents(&alice_cookie, &ip))
            .await
            .expect("the agent index after a spent budget");
        assert_eq!(page.status(), StatusCode::OK);
        assert!(html(page).await.contains("Recite these five words"));
    }

    /// A code and its secret, made through the waiting browser's own route.
    async fn create_device_login(app: &Router) -> DeviceCode {
        let response = app
            .clone()
            .oneshot(with_headers(
                get_request("/auth/device", None),
                &[("x-forwarded-for", &crate::testdb::unique("ip"))],
            ))
            .await
            .expect("serve /auth/device");
        assert_eq!(response.status(), StatusCode::OK);
        let secret =
            set_cookie(&response, crate::device::DEVICE_COOKIE).expect("the device cookie's value");
        let page = html(response).await;
        DeviceCode {
            code: code_on(&page),
            secret,
        }
    }

    async fn create_device_code(app: &Router, ip: &str) -> String {
        let response = app
            .clone()
            .oneshot(with_headers(
                get_request("/auth/device", None),
                &[("x-forwarded-for", ip)],
            ))
            .await
            .expect("serve /auth/device");
        assert_eq!(response.status(), StatusCode::OK);
        code_on(&html(response).await)
    }

    struct DeviceCode {
        code: String,
        secret: String,
    }

    fn sha256(bytes: &[u8]) -> Vec<u8> {
        use sha2::{Digest, Sha256};
        Sha256::digest(bytes).to_vec()
    }

    /// The code a waiting page displays, without its hyphen.
    fn code_on(page: &str) -> String {
        let marker = "class=\"code\">";
        let start = page.find(marker).expect("a code on the page") + marker.len();
        let end = page[start..].find('<').expect("the code's closing tag");
        page[start..start + end].replace('-', "")
    }

    /// The phrase in the signed-in page's recited URL.
    fn phrase_on(page: &str) -> String {
        let marker = "https://station.test/a/";
        let start = page.find(marker).expect("a recited URL") + marker.len();
        let end = page[start..]
            .find(|c: char| !(c.is_ascii_lowercase() || c == '-'))
            .unwrap_or(page.len() - start);
        page[start..start + end].to_owned()
    }

    fn with_headers(mut request: Request<Body>, headers: &[(&'static str, &str)]) -> Request<Body> {
        for (name, value) in headers {
            request.headers_mut().insert(
                axum::http::HeaderName::from_static(name),
                HeaderValue::from_str(value).expect("a header value"),
            );
        }
        request
    }

    /// An approval POST with a client address of its own, so one test does not
    /// spend another test's per-minute budget.
    fn approve(cookie: &str, code: &str, ip: &str) -> Request<Body> {
        with_headers(
            post_form(
                "/auth/device/approve",
                Some(cookie),
                &format!("code={code}"),
            ),
            &[("x-forwarded-for", ip)],
        )
    }

    /// A signed-in agent page with a client address of its own: the page mints
    /// a phrase, and phrase creation is rate-limited per address.
    fn agents(cookie: &str, ip: &str) -> Request<Body> {
        with_headers(
            get_request("/agents", Some(cookie)),
            &[("x-forwarded-for", ip)],
        )
    }

    /// A form POST, the shape the approval and rotation buttons send.
    fn post_form(uri: &str, cookie: Option<&str>, body: &str) -> Request<Body> {
        let mut builder = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, HeaderValue::from_str(cookie).expect(""));
        }
        builder
            .body(Body::from(body.to_owned()))
            .expect("a form request")
    }

    /// The API the paste and dictionary screens read draws the project
    /// boundary: a word indexed into A is absent from B's queue, dictionary
    /// and project summary, and unloading A's load takes it out of A without
    /// deleting it. The unload and restore are the caller's alone.
    #[tokio::test]
    async fn a_paste_into_one_project_is_invisible_in_another() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("cross-project isolation over the API");
            return;
        };
        let subject = crate::testdb::unique("paste");
        let state = test_state(&pool, test_static_root(), 1);
        let key = state.config.session_key;
        let app = router(state);
        let session = cookie(&key, &subject);

        // Asking for the projects provisions the account and its Main.
        let listed = json(
            app.clone()
                .oneshot(get_request("/api/projects", Some(&session)))
                .await
                .expect("list the projects"),
        )
        .await;
        let main = listed[0]["id"].as_str().expect("Main's id").to_owned();
        assert_eq!(listed[0]["words"], 0, "Main starts empty");

        let second = json(
            app.clone()
                .oneshot(post_json(
                    "/api/projects",
                    Some(&session),
                    &serde_json::json!({ "name": crate::testdb::unique("Second") }),
                ))
                .await
                .expect("create the second project"),
        )
        .await;
        let second = second["id"].as_str().expect("Second's id").to_owned();

        // Index one word into Main, as the worker would after a paste.
        let user = station_store::user_by_subject(&pool, &subject)
            .await
            .expect("look the user up")
            .expect("the account exists");
        let word = crate::testdb::unique("学习");
        let sliced = station_store::SlicedDump {
            sentences: vec![station_store::SlicedSentence {
                text: word.clone(),
                words: vec![word.clone()],
            }],
        };
        let indexed = station_store::index_dump(
            &pool,
            user.id,
            main.parse().expect("a uuid"),
            &word,
            &sliced,
            false,
        )
        .await
        .expect("index into Main");

        // B is empty in every view the screens read.
        let second_queue = json(
            app.clone()
                .oneshot(get_request(
                    &format!("/api/projects/{second}/queue"),
                    Some(&session),
                ))
                .await
                .expect("Second's queue"),
        )
        .await;
        assert_eq!(second_queue["new"].as_array().expect("new").len(), 0);
        assert_eq!(second_queue["due"].as_array().expect("due").len(), 0);
        assert_eq!(second_queue["stats"]["words"], 0);
        let second_dictionary = json(
            app.clone()
                .oneshot(get_request(
                    &format!("/api/projects/{second}/dictionary"),
                    Some(&session),
                ))
                .await
                .expect("Second's dictionary"),
        )
        .await;
        assert_eq!(
            second_dictionary["words"].as_array().expect("words").len(),
            0,
            "Main's paste is not in Second's dictionary"
        );

        // A has it, in the dictionary and in the project summary's count.
        let main_dictionary = json(
            app.clone()
                .oneshot(get_request(
                    &format!("/api/projects/{main}/dictionary"),
                    Some(&session),
                ))
                .await
                .expect("Main's dictionary"),
        )
        .await;
        assert_eq!(main_dictionary["words"].as_array().expect("words").len(), 1);
        let summaries = json(
            app.clone()
                .oneshot(get_request("/api/projects", Some(&session)))
                .await
                .expect("the picker's projects"),
        )
        .await;
        let main_summary = summaries
            .as_array()
            .expect("an array")
            .iter()
            .find(|project| project["id"] == main.as_str())
            .expect("Main is listed");
        assert_eq!(main_summary["words"], 1, "the picker counts A's word");

        // Unload A's load: the API reports what left A's queue, and the load
        // and the memory are still there.
        let unloaded = json(
            app.clone()
                .oneshot(post_json(
                    &format!("/api/loads/{}/unload", indexed.dump_id),
                    Some(&session),
                    &serde_json::json!({}),
                ))
                .await
                .expect("unload the load"),
        )
        .await;
        assert_eq!(unloaded["unloaded"], true);
        assert_eq!(unloaded["words"], 1);
        let load = json(
            app.clone()
                .oneshot(get_request(
                    &format!("/api/loads/{}", indexed.dump_id),
                    Some(&session),
                ))
                .await
                .expect("read the load"),
        )
        .await;
        assert!(
            !load["unloaded_at"].is_null(),
            "the loads list marks an unloaded load"
        );
        assert_eq!(
            load["words"].as_array().expect("the load's words").len(),
            1,
            "an unload keeps the load's words readable"
        );
        let emptied = json(
            app.clone()
                .oneshot(get_request(
                    &format!("/api/projects/{main}/dictionary"),
                    Some(&session),
                ))
                .await
                .expect("Main's dictionary after the unload"),
        )
        .await;
        assert_eq!(emptied["words"].as_array().expect("words").len(), 0);

        // Restore brings it back, idempotently.
        let restored = json(
            app.clone()
                .oneshot(post_json(
                    &format!("/api/loads/{}/restore", indexed.dump_id),
                    Some(&session),
                    &serde_json::json!({}),
                ))
                .await
                .expect("restore the load"),
        )
        .await;
        assert_eq!(restored["unloaded"], false);
        assert_eq!(restored["words"], 1);
        let back = json(
            app.clone()
                .oneshot(get_request(
                    &format!("/api/projects/{main}/dictionary"),
                    Some(&session),
                ))
                .await
                .expect("Main's dictionary after the restore"),
        )
        .await;
        assert_eq!(back["words"].as_array().expect("words").len(), 1);

        // Another account's load is missing, not forbidden.
        let other = cookie(&key, &crate::testdb::unique("other"));
        let refused = app
            .oneshot(post_json(
                &format!("/api/loads/{}/unload", indexed.dump_id),
                Some(&other),
                &serde_json::json!({}),
            ))
            .await
            .expect("another owner unloads the load");
        assert_eq!(refused.status(), StatusCode::NOT_FOUND);
    }

    /// The picker's mass selectors choose whole rating tiers, which can hold
    /// more than twenty words. Queueing such a set must be accepted: the old
    /// fixed cap made the generate button answer 400 with no explanation.
    #[tokio::test]
    async fn an_exercise_set_may_hold_more_than_twenty_words() {
        let Some(pool) = crate::testdb::pool().await else {
            crate::testdb::skipped("an exercise set with more than twenty words");
            return;
        };
        let subject = crate::testdb::unique("many-exercise-words");
        let state = test_state(&pool, test_static_root(), 1);
        let key = state.config.session_key;
        let app = router(state);
        let session = cookie(&key, &subject);

        let listed = app
            .clone()
            .oneshot(get_request("/api/projects", Some(&session)))
            .await
            .expect("list the projects");
        let projects = json(listed).await;
        let project_id = projects[0]["id"].as_str().expect("a project id").to_owned();
        let project_uuid: uuid::Uuid = project_id.parse().expect("the project id is a uuid");
        let user = station_store::resolve_user(&pool, &subject)
            .await
            .expect("the owner's account");

        let hanzi: Vec<String> = "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸子丑寅"
            .chars()
            .map(|character| character.to_string())
            .collect();
        let text = hanzi.join("");
        let sliced = station_store::SlicedDump {
            sentences: vec![station_store::SlicedSentence {
                text: text.clone(),
                words: hanzi.clone(),
            }],
        };
        station_store::index_dump(&pool, user.id, project_uuid, &text, &sliced, false)
            .await
            .expect("index twenty-one words");
        let words = station_store::words_of_project(&pool, user.id, project_uuid)
            .await
            .expect("the project's dictionary");
        assert!(words.len() > 20, "the fixture holds more than twenty words");
        let count = words.len();
        let ids: Vec<uuid::Uuid> = words.into_iter().map(|word| word.word_id).collect();

        let response = app
            .oneshot(post_json(
                &format!("/api/projects/{project_id}/exercise-sets"),
                Some(&session),
                &serde_json::json!({ "word_ids": ids }),
            ))
            .await
            .expect("queue the exercise set");
        assert_eq!(response.status(), StatusCode::CREATED);
        let set = json(response).await;
        assert_eq!(set["word_count"], count);
        assert_eq!(set["status"], "queued");
        assert_eq!(set["phase"], "queued");
        assert_eq!(set["phase_done"], 0);
        assert!(set["started_at"].is_null());
        assert!(set["complex_at"].is_null());
        assert!(set["breakdown_at"].is_null());
        assert!(set["sentences_at"].is_null());
        assert!(set["finished_at"].is_null());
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
                exercise_rating_window: 5,
                tutor_sentences: 1,
                tutor_words: 1,
                tutor_struggled_words: 12,
                tutor_struggled_days: 30,
                agent_phrase_hours: 24,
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

    /// The raw Set-Cookie the browser stores, attributes included.
    fn raw_set_cookie(response: &Response, name: &str) -> Option<String> {
        response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|raw| raw.starts_with(&format!("{name}=")))
            .map(str::to_owned)
    }

    /// The value a browser would hold after a Set-Cookie: everything after
    /// the `=` up to the first attribute separator, untouched.
    /// The state-named login cookie: its name carries the state, so the test
    /// reads both back rather than assuming a fixed name.
    fn set_login_cookie(response: &Response) -> Option<(String, String)> {
        response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find(|raw| raw.starts_with(session::LOGIN_COOKIE_PREFIX))
            .and_then(|raw| raw.split_once(';'))
            .and_then(|(pair, _)| pair.split_once('='))
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
    }

    fn set_cookie(response: &Response, name: &str) -> Option<String> {
        raw_set_cookie(response, name).map(|raw| {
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
