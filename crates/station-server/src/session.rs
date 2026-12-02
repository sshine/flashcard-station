//! The session cookie, signed rather than stored: the cookie's value is an
//! expiry and a random id, with an HMAC of both appended, so the stateless
//! service can tell a minted cookie from an invented one without holding any
//! session state of its own.
//!
//! One signing key, one user, no logout-everywhere. The day this grows a
//! second user is the day this design retires.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Duration, Utc};
use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// The cookie's name.
pub const SESSION_COOKIE: &str = "station_session";

/// The cookie carrying an OIDC round-trip's state and PKCE verifier.
pub const LOGIN_COOKIE: &str = "station_login";

/// Mints a session cookie value: `expiry:random-id.signature`.
pub fn mint(key: &[u8; 32], max_age_days: i64) -> String {
    let expiry = (Utc::now() + Duration::days(max_age_days)).timestamp();
    let mut random = [0u8; 16];
    // getrandom fails only where a platform has no entropy source, which is
    // not a condition a web service runs in; worst case the id is zeroes and
    // the signature still gates what a forger can do with it.
    let _ = getrandom::fill(&mut random);
    let id = URL_SAFE_NO_PAD.encode(random);
    let body = format!("{expiry}:{id}");
    format!("{body}.{}", signature(key, &body))
}

/// Tells a minted cookie from an invented one, and an unexpired one from a
/// stale one. The body is `expiry:id`, and a cookie past its expiry is one
/// the browser should have dropped already; this check does not honor what
/// a browser or a proxy might have kept.
pub fn verify(key: &[u8; 32], value: &str) -> bool {
    let Some((body, given)) = value.rsplit_once('.') else {
        return false;
    };
    let Some(tag) = unhex(given) else {
        return false;
    };
    let Some((expiry, _)) = body.split_once(':') else {
        return false;
    };
    let Ok(expiry) = expiry.parse::<i64>() else {
        return false;
    };
    if Utc::now().timestamp() >= expiry {
        return false;
    }
    let Ok(mut mac) = <HmacSha256 as Mac>::new_from_slice(key) else {
        return false;
    };
    mac.update(body.as_bytes());
    // verify_slice compares in constant time.
    mac.verify_slice(&tag).is_ok()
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
    fn a_minted_cookie_verifies() {
        let key = [7u8; 32];
        let value = mint(&key, 30);
        assert!(verify(&key, &value));
    }

    #[test]
    fn a_cookie_signed_with_another_key_does_not() {
        let value = mint(&[7u8; 32], 30);
        assert!(!verify(&[8u8; 32], &value));
    }

    #[test]
    fn a_hand_edited_cookie_does_not() {
        let key = [7u8; 32];
        let value = mint(&key, 30);
        let forged = value.replace('0', "f");
        assert_ne!(value, forged);
        assert!(!verify(&key, &forged));
    }

    #[test]
    fn no_signature_is_no_cookie() {
        assert!(!verify(&[7u8; 32], "1893452400:somebody"));
    }

    #[test]
    fn a_stale_cookie_does_not_verify() {
        let key = [7u8; 32];
        let stale = mint(&key, -1);
        assert!(!verify(&key, &stale));
    }
}
