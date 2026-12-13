//! The session cookie, signed rather than stored: the cookie's value is an
//! expiry, a random id and the identity provider's subject, with an HMAC of
//! all three appended, so the stateless service can tell a minted cookie from
//! an invented one without holding any session state of its own.
//!
//! The subject is what makes the cookie an identity: the guard resolves it to
//! a `users` row on every request. The random id keeps two sessions for the
//! same subject distinct, and the expiry is the only revocation there is —
//! clearing the cookie is the logout.

use axum::http::{HeaderMap, header};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Duration, Utc};
use cookie::{Cookie, SameSite};
use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// The cookie's name.
pub const SESSION_COOKIE: &str = "station_session";

/// The prefix of the cookie carrying one OIDC round-trip's PKCE verifier.
///
/// The state is in the name, not a shared `station_login` cookie: two tabs
/// that both start a login must not overwrite each other's verifier, which
/// used to turn the older tab's callback into "the login's state did not
/// match". The state is unguessable and the cookie is short-lived, so the
/// name is safe to carry.
pub const LOGIN_COOKIE_PREFIX: &str = "station_login_";

/// The cookie name for one login state.
pub fn login_cookie_name(state: &str) -> String {
    format!("{LOGIN_COOKIE_PREFIX}{state}")
}

/// Mints a session cookie value: `expiry:random-id:subject.signature`.
pub fn mint(key: &[u8; 32], max_age_days: i64, subject: &str) -> String {
    let expiry = (Utc::now() + Duration::days(max_age_days)).timestamp();
    let mut random = [0u8; 16];
    // getrandom fails only where a platform has no entropy source, which is
    // not a condition a web service runs in; worst case the id is zeroes and
    // the signature still gates what a forger can do with it.
    let _ = getrandom::fill(&mut random);
    let id = URL_SAFE_NO_PAD.encode(random);
    let body = format!("{expiry}:{id}:{subject}");
    format!("{body}.{}", signature(key, &body))
}

/// Tells a minted cookie from an invented one, and an unexpired one from a
/// stale one, answering with the subject it carries.
///
/// The body is `expiry:id:subject`; a cookie past its expiry is one the
/// browser should have dropped already, and this check does not honor what a
/// browser or a proxy might have kept. Only the signature is compared in
/// constant time; the subject is not a secret from the holder of the cookie.
pub fn verify(key: &[u8; 32], value: &str) -> Option<String> {
    let (body, given) = value.rsplit_once('.')?;
    let tag = unhex(given)?;
    let mut parts = body.splitn(3, ':');
    let expiry = parts.next()?.parse::<i64>().ok()?;
    let id = parts.next()?;
    let subject = parts.next()?;
    if id.is_empty() || subject.is_empty() {
        return None;
    }
    if Utc::now().timestamp() >= expiry {
        return None;
    }
    let Ok(mut mac) = <HmacSha256 as Mac>::new_from_slice(key) else {
        return None;
    };
    mac.update(body.as_bytes());
    // verify_slice compares in constant time.
    mac.verify_slice(&tag).ok()?;
    Some(subject.to_owned())
}

/// The landing page's login state: a request whose cookie jar holds a
/// session this key signed.
///
/// The guard asks the same question to decide whether to redirect; this
/// reader needs only a yes or no, and the front page is its one caller.
pub fn signed_in(headers: &HeaderMap, key: &[u8; 32]) -> bool {
    subject(headers, key).is_some()
}

/// The subject a request's session cookie names, if it names one this key
/// signed and which has not expired.
///
/// One reader for the two places that ask: the guard, which resolves it to an
/// account, and the device page, which needs to know whether this browser can
/// approve another.
pub fn subject(headers: &HeaderMap, key: &[u8; 32]) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|header| header.split(';'))
        .filter_map(|pair| Cookie::parse_encoded(pair.trim()).ok())
        .filter(|cookie| cookie.name() == SESSION_COOKIE)
        .find_map(|cookie| verify(key, cookie.value()))
}

/// A cookie this service writes: HttpOnly, path-wide, and Secure unless a
/// development shell says otherwise. The caller adds its own SameSite.
pub fn cookie(name: &str, value: String, max_age_seconds: i64, insecure: bool) -> Cookie<'static> {
    let mut cookie = Cookie::new(name.to_owned(), value);
    cookie.set_path("/");
    cookie.set_http_only(true);
    cookie.set_max_age(cookie::time::Duration::seconds(max_age_seconds));
    if !insecure {
        cookie.set_secure(true);
    }
    cookie
}

/// A cookie with no value and no life: what the server sends to forget one.
pub fn cleared(name: &str, insecure: bool) -> Cookie<'static> {
    cookie(name, String::new(), 0, insecure)
}

/// The session cookie a login writes: a minted value, the same age as the
/// signature inside it, and SameSite=Lax so a cross-site form cannot spend it.
pub fn minted_cookie(
    key: &[u8; 32],
    max_age_days: i64,
    subject: &str,
    insecure: bool,
) -> Cookie<'static> {
    let mut cookie = cookie(
        SESSION_COOKIE,
        mint(key, max_age_days, subject),
        max_age_days * 86_400,
        insecure,
    );
    cookie.set_same_site(SameSite::Lax);
    cookie
}

/// An HMAC of `body`, hex-encoded: no timing side channel, because
/// `hmac::verify` compares in constant time.
fn signature(key: &[u8; 32], body: &str) -> String {
    let mut mac = match <HmacSha256 as Mac>::new_from_slice(key) {
        Ok(mac) => mac,
        Err(_) => return String::new(),
    };
    mac.update(body.as_bytes());
    hex(&mac.finalize().into_bytes())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `signature`'s inverse, for the tag `verify` compares.
fn unhex(value: &str) -> Option<Vec<u8>> {
    let bytes = value.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let nibble = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    bytes
        .chunks(2)
        .map(|pair| Some((nibble(pair[0])? << 4) | nibble(pair[1])?))
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn a_minted_cookie_verifies_and_names_its_subject() {
        let key = [7u8; 32];
        let value = mint(&key, 30, "user-42");
        assert_eq!(verify(&key, &value).as_deref(), Some("user-42"));
    }

    #[test]
    fn a_cookie_signed_with_another_key_does_not() {
        let value = mint(&[7u8; 32], 30, "user-42");
        assert!(verify(&[8u8; 32], &value).is_none());
    }

    #[test]
    fn a_hand_edited_cookie_does_not() {
        let key = [7u8; 32];
        let value = mint(&key, 30, "user-42");
        let forged = value.replace('0', "f");
        assert_ne!(value, forged);
        assert!(verify(&key, &forged).is_none());
    }

    /// Rewriting the subject while keeping the signature is the attack the
    /// signature exists to stop: a user could otherwise claim any account.
    #[test]
    fn a_rewritten_subject_does_not() {
        let key = [7u8; 32];
        let value = mint(&key, 30, "user-42");
        let rewritten = value.replace("user-42", "user-43");
        assert!(verify(&key, &rewritten).is_none());
    }

    #[test]
    fn no_signature_is_no_cookie() {
        assert!(verify(&[7u8; 32], "1893452400:somebody:user-42").is_none());
    }

    /// The old two-part body is not a session any more, and there is no
    /// subject in it to resolve.
    #[test]
    fn a_body_without_a_subject_does_not() {
        let key = [7u8; 32];
        let body = "1893452400000:random";
        let value = format!("{body}.{}", signature(&key, body));
        assert!(verify(&key, &value).is_none());
    }

    #[test]
    fn a_stale_cookie_does_not_verify() {
        let key = [7u8; 32];
        let stale = mint(&key, -1, "user-42");
        assert!(verify(&key, &stale).is_none());
    }

    /// The landing page's reader: the cookie a browser sends back, exactly
    /// as a browser sends it, is the login state.
    #[test]
    fn a_request_carrying_a_minted_cookie_is_signed_in() {
        let key = [7u8; 32];
        let value = mint(&key, 30, "user-42");
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            axum::http::HeaderValue::from_str(&format!("{SESSION_COOKIE}={value}"))
                .expect("a cookie header is ascii"),
        );
        assert!(signed_in(&headers, &key));
        assert!(!signed_in(&headers, &[8u8; 32]));
        assert!(!signed_in(&HeaderMap::new(), &key));
    }
}
