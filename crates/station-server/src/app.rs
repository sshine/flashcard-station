//! The whole service's router, and the session guard that splits the public
//! surface from the gated one.
//!
//! Public: the front page, the agent pages, the login flow, and the static
//! assets (a wasm bundle is not a secret; the data behind `/api` is what the
//! guard protects). Gated: everything under `/api`, and the app shell at
//! `/app` — which is what makes the front page's buttons "inaccessible to
//! the LLM": a machine visitor reading the front page gets text and links,
//! and the interactive service sits behind a login it has no session for.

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

use crate::{agents, api, error::ApiError, frontpage, oidc, session, state::AppState};

/// The whole service.
pub fn router(state: AppState) -> Router {
    let index = state.config.static_root.join("index.html");

    let authed = Router::new()
        .nest("/api", api::router())
        .route_service("/app", ServeFile::new(index))
        .route_layer(middleware::from_fn_with_state(state.clone(), guard));

    // The agent pages are machine-first and generated from the database:
    // never cached, so a visiting model reads what the archive says now.
    // Only these two routes carry the header — the wasm bundle should cache.
    let agents_pages = Router::new()
        .route("/agents", get(agents::index))
        .route("/agents/{name}", get(agents::project))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            header::HeaderValue::from_static("no-store"),
        ));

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

/// The session guard: a minted cookie lets a request through; an API request
/// without one is refused, and anything else is sent to log in.
async fn guard(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if session_ok(request.headers(), &state.config.session_key) {
        return next.run(request).await;
    }
    if request.uri().path().starts_with("/api") {
        return ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: "login required".to_owned(),
        }
        .into_response();
    }
    Redirect::to(&crate::state::absolute(
        &state.config.base_url,
        "/auth/login",
    ))
    .into_response()
}

/// Reads the cookie jar through the same crate that writes it: the writer
/// percent-encodes characters a raw cookie value may not carry, so the reader
/// has to decode through the same pair of functions — `parse_encoded` against
/// the jar's encoded write. Hand-splitting the header did neither, and every
/// login minted a cookie the guard refused — a redirect loop at the exact
/// moment the login had succeeded.
fn session_ok(headers: &HeaderMap, key: &[u8; 32]) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|header| header.split(';'))
        .filter_map(|pair| cookie::Cookie::parse_encoded(pair.trim()).ok())
        .any(|cookie| {
            cookie.name() == session::SESSION_COOKIE && session::verify(key, cookie.value())
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use crate::state::{Config, Oidc};
    use axum::http::{HeaderValue, Method, Request};
    use tower::ServiceExt;
    use url::Url;

    /// The login round trip, against a mock provider: the state cookie the
    /// login handler writes, the session cookie the callback writes, and the
    /// guard reading both back. What the service writes into a cookie, it
    /// must be able to read from one.
    ///
    /// The bug this pins was an asymmetry: the writer percent-encoded the
    /// cookie value, the hand-rolled reader did not decode it, and every
    /// login minted a cookie the guard refused — a redirect loop the
    /// browser reports as "the page isn't redirecting properly", at the
    /// exact moment the login had succeeded.
    #[tokio::test]
    async fn a_login_round_trips_into_a_session_the_guard_accepts() {
        // The mock provider: a token, a subject, and nothing else. Its
        // authorize endpoint is never called — the provider's only part in
        // the loop is pointing the browser back, and the test does that
        // with the state the login already carries.
        let provider = Router::new()
            .route(
                "/token",
                axum::routing::post(|| async {
                    axum::Json(serde_json::json!({"access_token": "mock-token"}))
                }),
            )
            .route(
                "/userinfo",
                axum::routing::get(|| async { axum::Json(serde_json::json!({"sub": "probe"})) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock provider");
        let port = listener.local_addr().expect("mock address").port();
        tokio::spawn(async move { axum::serve(listener, provider).await });

        // The app shell the guarded /app serves.
        let dir = std::env::temp_dir().join("station-app-shell-test");
        std::fs::create_dir_all(&dir).expect("mkdir static root");
        std::fs::write(dir.join("index.html"), "<html></html>").expect("write index.html");

        // The pipeline constructor reads its key from the environment; the
        // login flow never asks the model anything.
        // SAFETY: a test binary is single-threaded before tokio starts.
        unsafe { std::env::set_var("OPENCODE_API_KEY", "test") };

        let state = AppState {
            pool: sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://nobody@127.0.0.1:1/station")
                .expect("lazy pool"),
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
        };
        let app = router(state);

        // GET /auth/login: the state cookie, and the authorize redirect.
        let login = app
            .clone()
            .oneshot(get("/auth/login", None))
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
            .oneshot(get(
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
        // The session cookie, exactly as the browser stores and returns
        // it: raw Set-Cookie bytes, percent-encoding included.
        let session_cookie =
            set_cookie(&callback, session::SESSION_COOKIE).expect("session cookie set");

        // GET /app with that cookie: the guard must accept what the
        // callback itself minted.
        let app_page = app
            .oneshot(get(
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
    }

    /// A GET with an optional Cookie header.
    fn get(uri: &str, cookie: Option<&str>) -> Request<axum::body::Body> {
        let mut builder = Request::builder().method(Method::GET).uri(uri);
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, HeaderValue::from_str(cookie).expect(""));
        }
        builder.body(axum::body::Body::empty()).expect("request")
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
}
