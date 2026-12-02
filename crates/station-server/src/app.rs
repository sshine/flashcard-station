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
        .with_state(state)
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

/// Reads the cookie jar the plain way: splitting the header is all a session
/// needs, and an extractor here would only save three lines.
fn session_ok(headers: &HeaderMap, key: &[u8; 32]) -> bool {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|header| header.split(';'))
        .any(|pair| {
            let mut parts = pair.trim().splitn(2, '=');
            parts.next() == Some(session::SESSION_COOKIE)
                && parts
                    .next()
                    .is_some_and(|value| session::verify(key, value))
        })
}
