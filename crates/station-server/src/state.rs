//! What every handler shares: the pool, the gateway, the scheduler, and the
//! one copy of the settings the CLI produced.

use std::path::PathBuf;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use url::Url;
use uuid::Uuid;

/// The signed-in account, resolved from the session cookie by the guard and
/// injected into every guarded request.
///
/// Handlers take this and pass `id` to the store as the owner. The client
/// never names an owner: the only id that decides what a request may touch is
/// the one the signature covered.
#[derive(Clone, Debug)]
pub struct CurrentUser {
    pub id: Uuid,
}

impl From<station_store::User> for CurrentUser {
    fn from(user: station_store::User) -> Self {
        CurrentUser { id: user.id }
    }
}

impl<S> FromRequestParts<S> for CurrentUser
where
    S: Send + Sync,
{
    type Rejection = crate::error::ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<CurrentUser>()
            .cloned()
            .ok_or_else(|| crate::error::ApiError {
                status: axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                message: "no current user: this route is not behind the session guard".to_owned(),
            })
    }
}

/// The service, as a handler sees it.
#[derive(Clone)]
pub struct AppState {
    pub pool: station_store::Pool,
    pub llm: station_pipeline::Llm,
    pub scheduler: station_srs::Scheduler,
    pub config: Config,
}

#[derive(Clone)]
pub struct Config {
    /// The public name: what the agent pages link with.
    pub base_url: Url,
    /// Where the built frontend lives.
    pub static_root: PathBuf,
    /// Drop Secure from cookies, for plain-HTTP localhost.
    pub insecure_cookies: bool,
    pub session_max_age_days: i64,
    /// 32 bytes, from a mounted file deployed or generated locally.
    pub session_key: [u8; 32],
    /// New cards a training session introduces alongside the due ones.
    pub max_new_cards: i64,
    /// Due cards a training session draws.
    pub max_due_cards: i64,
    /// Which new-word order the queue serves.
    pub srs_algorithm: station_srs_components::Algorithm,
    /// How many recent ratings the exercise word picker draws as squares.
    pub exercise_rating_window: i64,
    /// How many sentences the agent-tutor page quotes.
    pub tutor_sentences: i64,
    /// How many words the agent-tutor page lists.
    pub tutor_words: i64,
    /// How many recently struggled words the agent-tutor page emphasises.
    pub tutor_struggled_words: i64,
    /// How many days back the emphasise section looks for Again and Hard.
    pub tutor_struggled_days: i64,
    /// How long a recited-word agent link lives, in hours.
    pub agent_phrase_hours: i64,
    pub oidc: Oidc,
}

/// The provider's endpoints, read from its discovery document at startup so
/// a request never has to.
///
/// The issuer itself is not kept: everything here is already resolved
/// against it, and nothing after startup needs the name.
#[derive(Clone)]
pub struct Oidc {
    pub authorization_endpoint: Url,
    pub token_endpoint: Url,
    pub userinfo_endpoint: Url,
    pub client_id: String,
    /// A confidential client's secret; a public client (PKCE only) has none.
    pub client_secret: Option<String>,
}

/// A public URL under the service's name.
///
/// A `Url`'s Display writes the root slash, so `format!("{base}/auth/login")`
/// doubles it; going through `set_path` is what keeps every redirect, link
/// and quoted URL in this service single-slashed.
pub fn absolute(base: &Url, path: &str) -> String {
    let mut url = base.clone();
    url.set_path(path);
    url.set_query(None);
    url.set_fragment(None);
    url.to_string()
}
