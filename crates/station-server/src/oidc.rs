//! The OIDC login: a hand-rolled authorization-code flow with PKCE, against
//! the cluster's Zitadel.
//!
//! The id_token's signature is not verified locally. That is a deliberate
//! trade for how narrow the flow is: the code arrives over TLS at a redirect
//! URI this service registered, tied to a state and a PKCE verifier that
//! never left the browser's cookie jar and this request, and it is exchanged
//! directly with the provider's token endpoint. Whose token it is, this
//! service learns by asking the provider's userinfo endpoint over the same
//! TLS — the provider is the one that knows. The day a second relying party
//! has to trust these cookies, JWKS verification goes in here.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Redirect, Response},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::{
    error::ApiError,
    session,
    state::{AppState, Oidc},
};

#[derive(Debug, Default, Deserialize)]
pub struct LoginQuery {
    /// Where to land after the provider answers: a local path, so a login
    /// started from the device approval page returns there. Anything else is
    /// ignored and the app opens.
    next: Option<String>,
}

/// The provider's endpoints, from the issuer's discovery document.
///
/// Read once at startup: a login is a bad moment to discover the provider
/// moved, and no request should pay for it.
pub async fn discover(
    issuer: &str,
    client_id: &str,
    client_secret: Option<String>,
) -> Result<Oidc, crate::error::StartupError> {
    let issuer = parse_issuer(issuer)?;
    let mut discovery_url = issuer.clone();
    // set_path, not format!: an Url's Display writes the root slash, and a
    // `//.well-known/...` path is what a strict provider 404s.
    discovery_url.set_path("/.well-known/openid-configuration");
    let discovery: serde_json::Value = reqwest::Client::new()
        .get(discovery_url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    let endpoint = |field: &'static str| -> Result<Url, crate::error::StartupError> {
        discovery
            .get(field)
            .and_then(serde_json::Value::as_str)
            .and_then(|raw| Url::parse(raw).ok())
            .ok_or(crate::error::StartupError::NoEndpoint(field))
    };

    Ok(Oidc {
        authorization_endpoint: endpoint("authorization_endpoint")?,
        token_endpoint: endpoint("token_endpoint")?,
        userinfo_endpoint: endpoint("userinfo_endpoint")?,
        client_id: client_id.to_owned(),
        client_secret,
    })
}

/// An issuer with no trailing slash, or none at all.
fn parse_issuer(raw: &str) -> Result<Url, crate::error::StartupError> {
    Url::parse(raw.trim_end_matches('/'))
        .map_err(|_| crate::error::StartupError::NoEndpoint("issuer (STATION_OIDC_ISSUER)"))
}

/// `GET /auth/login`: the redirect that starts the flow.
///
/// The state and the PKCE verifier travel in a ten-minute cookie rather than
/// server memory, so a restart in the middle of a login loses nothing but
/// the login.
pub async fn login(
    State(state): State<AppState>,
    Query(query): Query<LoginQuery>,
) -> Result<(CookieJar, Redirect), ApiError> {
    let oidc = &state.config.oidc;
    let mut random = [0u8; 32];
    let _ = getrandom::fill(&mut random);
    let verifier = URL_SAFE_NO_PAD.encode(random);
    // The state is its own randomness, not a derivation of the verifier: two
    // values, two purposes, no shared algebra.
    let mut state_bytes = [0u8; 16];
    let _ = getrandom::fill(&mut state_bytes);
    let csrf = URL_SAFE_NO_PAD.encode(state_bytes);

    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));

    let mut authorize = oidc.authorization_endpoint.clone();
    authorize.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", oidc.client_id.as_str()),
        (
            "redirect_uri",
            login_redirect_uri(&state.config.base_url).as_str(),
        ),
        ("scope", "openid profile"),
        ("state", csrf.as_str()),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
    ]);

    let mut cookie = login_cookie(
        &csrf,
        verifier,
        query.next.as_deref().and_then(local_path),
        state.config.insecure_cookies,
    );
    cookie.set_same_site(SameSite::Lax);
    Ok((
        CookieJar::new().add(cookie),
        Redirect::to(authorize.as_str()),
    ))
}

#[derive(Debug, Deserialize)]
pub struct Callback {
    code: String,
    state: String,
}

/// `GET /auth/callback`: the provider's answer, exchanged for a session.
pub async fn callback(
    State(state): State<AppState>,
    jar: CookieJar,
    Query(callback): Query<Callback>,
) -> Result<Response, ApiError> {
    // The state names its own cookie, so two tabs that both started a login
    // keep their own verifier. An unknown or expired state has no cookie and
    // is simply an expired login; there is no shared cookie to mismatch.
    if !valid_state(&callback.state) {
        return Err(ApiError::bad_request(
            "the login has expired; start again from the front page",
        ));
    }
    let name = session::login_cookie_name(&callback.state);
    let login = jar
        .get(&name)
        .map(|cookie| cookie.value().to_owned())
        .ok_or_else(|| {
            ApiError::bad_request("the login has expired; start again from the front page")
        })?;
    let (verifier, next) = match login.split_once('.') {
        Some((verifier, next)) => (verifier.to_owned(), local_path(next)),
        None => (login, None),
    };
    let jar = jar.remove(session::cleared(&name, state.config.insecure_cookies));

    let oidc = &state.config.oidc;
    let redirect_uri = login_redirect_uri(&state.config.base_url);

    let mut form = vec![
        ("grant_type", "authorization_code".to_owned()),
        ("code", callback.code.clone()),
        ("redirect_uri", redirect_uri),
        ("client_id", oidc.client_id.clone()),
        ("code_verifier", verifier.to_owned()),
    ];
    if let Some(secret) = &oidc.client_secret {
        form.push(("client_secret", secret.clone()));
    }

    let token: serde_json::Value = reqwest::Client::new()
        .post(oidc.token_endpoint.clone())
        .form(&form)
        .send()
        .await
        .map_err(ApiError::internal)?
        .error_for_status()
        .map_err(|source| ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: format!("the provider refused the code: {source}"),
        })?
        .json()
        .await
        .map_err(ApiError::internal)?;

    let access_token = token
        .get("access_token")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| ApiError::bad_request("the provider returned no access token"))?
        .to_owned();

    // Whose session this is, from the provider's own mouth. A userinfo that
    // refuses the token refuses the login.
    let userinfo: serde_json::Value = reqwest::Client::new()
        .get(oidc.userinfo_endpoint.clone())
        .bearer_auth(&access_token)
        .send()
        .await
        .map_err(ApiError::internal)?
        .error_for_status()
        .map_err(|source| ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: format!("the provider would not vouch for this token: {source}"),
        })?
        .json()
        .await
        .map_err(ApiError::internal)?;

    let subject = userinfo
        .get("sub")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| ApiError::bad_request("the provider returned no subject"))?
        .to_owned();
    // The profile the provider vouches for now; a later login refreshes it.
    // Empty strings become no claim, so a scope that returned nothing does
    // not store a blank name.
    let claim = |field: &str| {
        userinfo
            .get(field)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
    };
    // First login creates the account, adopts the pre-migration archive and
    // its "Main"; every login after that is a profile refresh.
    let user = station_store::sign_in(&state.pool, &subject, claim("email"), claim("name")).await?;

    // Where this login began, when it began somewhere other than the app:
    // the device approval page, for instance. Only a local path is honored.
    let jar = jar.add(session::minted_cookie(
        &state.config.session_key,
        state.config.session_max_age_days,
        &user.subject,
        state.config.insecure_cookies,
    ));
    let target = next.unwrap_or_else(|| crate::state::absolute(&state.config.base_url, "/app"));
    Ok((jar, Redirect::to(&target)).into_response())
}

/// `GET /auth/logout`: the session is the cookie, so clearing it is the
/// whole logout.
pub async fn logout(jar: CookieJar) -> (CookieJar, Redirect) {
    let jar = jar.remove(plain_cookie(
        session::SESSION_COOKIE,
        String::new(),
        0,
        true,
    ));
    (jar, Redirect::to("/"))
}

/// The URI the provider redirects back to, under the public name.
fn login_redirect_uri(base_url: &Url) -> String {
    let mut uri = base_url.clone();
    uri.set_path("/auth/callback");
    uri.set_query(None);
    uri.to_string()
}

fn login_cookie(
    csrf: &str,
    verifier: String,
    next: Option<String>,
    insecure: bool,
) -> Cookie<'static> {
    let value = match next {
        Some(next) => format!("{verifier}.{next}"),
        None => verifier,
    };
    plain_cookie(&session::login_cookie_name(csrf), value, 600, insecure)
}

/// The state is base64url and fixed-ish length. Rejecting anything else
/// keeps a query parameter from becoming an arbitrary cookie name.
fn valid_state(state: &str) -> bool {
    (16..=64).contains(&state.len())
        && state
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn plain_cookie(name: &str, value: String, max_age: i64, insecure: bool) -> Cookie<'static> {
    session::cookie(name, value, max_age, insecure)
}

/// A local absolute path, or nothing. A login's return address must not become
/// an open redirect: `//host` and `/\host` are other sites, and control
/// characters have no business in a `Location`.
fn local_path(raw: &str) -> Option<String> {
    if raw.len() > 512
        || !raw.starts_with('/')
        || raw.starts_with("//")
        || raw.starts_with("/\\")
        || raw.chars().any(char::is_control)
    {
        return None;
    }
    Some(raw.to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn a_login_cookie_is_named_for_its_state_and_carries_the_verifier() {
        let cookie = login_cookie("some-state", "some-verifier".to_owned(), None, true);
        assert_eq!(cookie.value(), "some-verifier");
        assert_eq!(cookie.name(), session::login_cookie_name("some-state"));
        assert_ne!(
            session::login_cookie_name("state-a"),
            session::login_cookie_name("state-b"),
            "two concurrent logins keep separate cookies"
        );
    }

    #[test]
    fn two_concurrent_logins_keep_their_own_verifiers() {
        let jar = CookieJar::new()
            .add(login_cookie("state-a", "verifier-a".to_owned(), None, true))
            .add(login_cookie("state-b", "verifier-b".to_owned(), None, true));
        assert_eq!(
            jar.get(&session::login_cookie_name("state-a"))
                .expect("state a")
                .value(),
            "verifier-a"
        );
        assert_eq!(
            jar.get(&session::login_cookie_name("state-b"))
                .expect("state b")
                .value(),
            "verifier-b"
        );
    }

    #[test]
    fn a_login_cookie_can_carry_a_local_return_path() {
        let cookie = login_cookie(
            "some-state",
            "some-verifier".to_owned(),
            Some("/device".to_owned()),
            true,
        );
        assert_eq!(cookie.value(), "some-verifier./device");
    }

    #[test]
    fn a_state_is_base64url_and_nothing_else() {
        assert!(valid_state("hUa4y9SX5EKelWf-Fp6Q1Q"));
        assert!(!valid_state(""));
        assert!(!valid_state("../../etc/passwd"));
        assert!(!valid_state("state; Domain=evil"));
    }

    #[test]
    fn a_session_cookie_is_marked_secure_unless_told_otherwise() {
        let key = [7u8; 32];
        assert!(
            session::minted_cookie(&key, 30, "user-42", false)
                .secure()
                .unwrap_or(false)
        );
        assert!(
            session::minted_cookie(&key, 30, "user-42", true)
                .secure()
                .is_none()
        );
    }

    #[test]
    fn the_redirect_uri_is_the_public_name_with_the_callback_path() {
        let base = Url::parse("https://chinese.shine.town").expect("url");
        assert_eq!(
            login_redirect_uri(&base),
            "https://chinese.shine.town/auth/callback"
        );
    }

    /// The return address after a login is a local path or nothing: a
    /// protocol-relative URL is another site wearing a path's clothes.
    #[test]
    fn a_login_returns_only_to_a_local_path() {
        assert_eq!(
            local_path("/auth/device?code=ABCDEFGH").as_deref(),
            Some("/auth/device?code=ABCDEFGH")
        );
        for outside in [
            "https://evil.test/",
            "//evil.test/",
            "/\\evil.test/",
            "auth/device",
            "/line\nbreak",
        ] {
            assert!(local_path(outside).is_none(), "{outside:?} is not local");
        }
        assert!(local_path(&format!("/{}", "x".repeat(600))).is_none());
    }
}
