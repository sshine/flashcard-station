//! The QR device handoff: a browser that is not signed in shows a code, and a
//! browser that is signed in approves it.
//!
//! The waiting browser's only secret is an HttpOnly `station_device` cookie;
//! the screen shows an eight-character code derived from it, so a reload shows
//! the same code without the row ever holding it. Both values are stored as
//! SHA-256 hashes. The approving browser POSTs the code with its own session;
//! the waiting browser polls with the cookie and, on approval, receives the
//! normal session cookie — once, because consumption is one conditional
//! `UPDATE`.
//!
//! The QR encodes the same URL the code does: `/auth/device?code=ABCD-EFGH`.
//! Scanning it opens the approval page on a phone, which logs in first if it
//! has to and then returns to the approval.

use axum::{
    Form, Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use hmac::{Hmac, Mac};
use maud::{Markup, PreEscaped, html};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::{
    plain, session,
    state::{AppState, CurrentUser},
};

/// The cookie the waiting browser keeps: its half of the handoff.
pub const DEVICE_COOKIE: &str = "station_device";

/// Eight characters from a 32-letter alphabet: no `I`/`O`/`0`/`1`, so the one
/// character a person misreads cannot be the wrong one.
const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 8;

/// How long a code waits for an approver.
const CODE_TTL_SECONDS: i64 = 300;

/// How long after approval the waiting browser may pick the session up.
const APPROVAL_WINDOW_SECONDS: i64 = 120;

/// Pending rows are capped and creations are rate-limited: the create route is
/// unauthenticated, so it must not be a way to fill the table.
const MAX_PENDING: i64 = 500;
const CREATE_PER_MINUTE: i32 = 20;
const APPROVE_PER_MINUTE: i32 = 10;

/// Ended rows linger an hour, so a late poll can still be told "expired"
/// rather than "never existed".
const SWEEP_GRACE_SECONDS: i64 = 3600;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Default, Deserialize)]
pub struct DeviceQuery {
    code: Option<String>,
    /// Set by the approval POST's redirect, so a refresh does not resubmit.
    approved: Option<String>,
}

/// `GET /auth/device`: the waiting browser's screen, or the approver's.
///
/// Signed out without a code, it creates (or resumes) a pending login and
/// shows its QR. Signed out with a code, it offers the login that returns to
/// this page. Signed in, it is the approval form, preview, or result.
pub async fn page(
    State(state): State<AppState>,
    jar: CookieJar,
    headers: HeaderMap,
    Query(query): Query<DeviceQuery>,
) -> Response {
    let now = Utc::now();
    match session::subject(&headers, &state.config.session_key) {
        Some(_) => signed_in_page(&state, &query, now).await,
        None => signed_out_page(&state, &jar, &headers, &query, now).await,
    }
}

/// The approver's side: a code to type, a preview, an approval, or the answer
/// that the code already ended.
async fn signed_in_page(state: &AppState, query: &DeviceQuery, now: DateTime<Utc>) -> Response {
    if query.approved.as_deref() == Some("1") {
        return Html(
            device_page(
                "Approved",
                html! {
                    p { "The other browser is signing in now. You can close this page." }
                    p.meta { "It receives its own session; this one is unchanged." }
                    p { a href=(crate::state::absolute(&state.config.base_url, "/app")) { "Back to the app" } }
                },
            )
            .into_string(),
        )
        .into_response();
    }

    let Some(raw) = query.code.as_deref() else {
        return Html(
            device_page(
                "Sign in another browser",
                html! {
                    p { "Enter the code shown on the screen that is signing in." }
                    (code_form(None))
                    p.meta { "You are signed in here. Approving signs in the other browser only." }
                },
            )
            .into_string(),
        )
        .into_response();
    };
    let Some(code) = normalize_code(raw) else {
        return no_such_code();
    };
    let code_hash = hash(code.as_bytes());
    match station_store::device_login_by_code(&state.pool, &code_hash).await {
        Err(err) => internal(&err),
        Ok(None) => no_such_code(),
        Ok(Some(login)) => match login.state(now, APPROVAL_WINDOW_SECONDS) {
            station_store::DeviceState::Pending => {
                let app_url = crate::state::absolute(&state.config.base_url, "/app");
                Html(
                    device_page(
                        "Approve this browser?",
                        html! {
                            p {
                                strong { (short_agent(login.user_agent.as_deref())) }
                                " asked to sign in at "
                                (when(login.created_at))
                                "."
                            }
                            p.code { (format_code(&code)) }
                            p.meta { "This code expires " (when(login.expires_at)) "." }
                            form method="post" action="/auth/device/approve" {
                                input type="hidden" name="code" value=(code);
                                button type="submit" class="button" { "Approve sign-in" }
                            }
                            p.meta {
                                "Only approve if you are looking at the screen that shows this code."
                            }
                            p { a href=(app_url) { "Back to the app" } }
                        },
                    )
                    .into_string(),
                )
                .into_response()
            }
            station_store::DeviceState::Approved => Html(
                device_page(
                    "Already approved",
                    html! {
                        p { "This code is already in use. The other browser is signing in." }
                        p.meta { "Nothing else is needed here." }
                    },
                )
                .into_string(),
            )
            .into_response(),
            station_store::DeviceState::Consumed => plain::page(
                StatusCode::GONE,
                "This code was already used",
                "The browser that showed it has already signed in. Reload that screen for a new one.",
            ),
            station_store::DeviceState::Expired => plain::page(
                StatusCode::GONE,
                "This code expired",
                "Reload the screen that shows it for a new code.",
            ),
        },
    }
}

/// The waiting browser's side: create or resume a login, or send a signed-out
/// approver through the login first.
async fn signed_out_page(
    state: &AppState,
    jar: &CookieJar,
    headers: &HeaderMap,
    query: &DeviceQuery,
    now: DateTime<Utc>,
) -> Response {
    if let Some(raw) = query.code.as_deref() {
        let Some(code) = normalize_code(raw) else {
            return no_such_code();
        };
        let login_url = login_link(state, &code);
        return Html(
            device_page(
                "Log in to approve",
                html! {
                    p {
                        "The code "
                        strong { (format_code(&code)) }
                        " is waiting for approval."
                    }
                    p {
                        "Log in in this browser first. This page then comes back, so you can"
                        " approve the browser that is signing in."
                    }
                    a.button href=(login_url) { "Log in with Zitadel" }
                    p.meta {
                        "Already signed in on another device? Open "
                        (crate::state::absolute(&state.config.base_url, "/auth/device"))
                        " there and type the code."
                    }
                },
            )
            .into_string(),
        )
        .into_response();
    }

    // A reload keeps the code it is showing: the cookie's secret derives it,
    // so the row only ever held the hash.
    if let Some(cookie) = jar.get(DEVICE_COOKIE) {
        let secret = cookie.value().to_owned();
        match station_store::device_login_by_secret(&state.pool, &hash(secret.as_bytes())).await {
            Err(err) => return internal(&err),
            Ok(Some(login)) => match login.state(now, APPROVAL_WINDOW_SECONDS) {
                station_store::DeviceState::Pending => {
                    let code = code_for(&state.config.session_key, &secret);
                    return Html(
                        device_page(
                            "Sign in this browser",
                            waiting(state, &code, login.expires_at, now),
                        )
                        .into_string(),
                    )
                    .into_response();
                }
                station_store::DeviceState::Approved => {
                    let app = crate::state::absolute(&state.config.base_url, "/app");
                    return Html(
                        device_page(
                            "Approved",
                            html! {
                                p { "This browser is signing in…" }
                                script { (PreEscaped(poll_script(&app))) }
                            },
                        )
                        .into_string(),
                    )
                    .into_response();
                }
                _ => {}
            },
            Ok(None) => {}
        }
    }

    if let Err(err) = station_store::sweep_device_logins(&state.pool, SWEEP_GRACE_SECONDS).await {
        tracing::warn!(%err, "sweeping ended device logins");
    }
    if let Err(err) = station_store::sweep_rate_limits(&state.pool).await {
        tracing::warn!(%err, "sweeping rate limit windows");
    }

    let ip = client_ip(headers);
    match station_store::allow_rate(&state.pool, "device-create", &ip, CREATE_PER_MINUTE).await {
        Err(err) => return internal(&err),
        Ok(false) => {
            return plain::page(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many codes",
                "Wait a minute, then reload this page for a new one.",
            );
        }
        Ok(true) => {}
    }
    match station_store::pending_device_logins(&state.pool).await {
        Err(err) => return internal(&err),
        Ok(pending) if pending >= MAX_PENDING => {
            return plain::page(
                StatusCode::SERVICE_UNAVAILABLE,
                "Too many sign-ins are waiting",
                "Try again in a few minutes.",
            );
        }
        Ok(_) => {}
    }

    let secret = new_secret();
    let code = code_for(&state.config.session_key, &secret);
    let agent = user_agent(headers);
    let created = station_store::create_device_login(
        &state.pool,
        &hash(secret.as_bytes()),
        &hash(code.as_bytes()),
        agent.as_deref(),
        now + Duration::seconds(CODE_TTL_SECONDS),
    )
    .await;
    match created {
        Err(err) => internal(&err),
        Ok(login) => {
            let jar = jar
                .clone()
                .add(device_cookie(secret, state.config.insecure_cookies));
            (
                jar,
                Html(
                    device_page(
                        "Sign in this browser",
                        waiting(state, &code, login.expires_at, now),
                    )
                    .into_string(),
                ),
            )
                .into_response()
        }
    }
}

/// The QR, the code, and the poll that turns approval into a session.
fn waiting(state: &AppState, code: &str, expires_at: DateTime<Utc>, now: DateTime<Utc>) -> Markup {
    let mut url = state.config.base_url.clone();
    url.set_path("/auth/device");
    url.query_pairs_mut().append_pair("code", code);
    let url = url.to_string();
    let app = crate::state::absolute(&state.config.base_url, "/app");
    let login_url = login_link(state, code);
    let minutes = ((expires_at - now).num_seconds() / 60).max(1);

    html! {
        p {
            "Scan this with a phone that is already signed in, or open "
            a href=(url) { (url) }
            " and approve it."
        }
        div.qr {
            @match qr_svg(&url) {
                Some(svg) => (PreEscaped(svg)),
                None => p { "The QR could not be drawn; use the link above." },
            }
        }
        p.code { (format_code(code)) }
        p.meta { "This code expires " (when(expires_at)) ", in about " (minutes) " minutes." }
        p.meta {
            "This browser stays signed out until then. It never receives the other browser's"
            " session or password."
        }
        p.meta { a href=(login_url) { "Log in with Zitadel instead" } }
        script { (PreEscaped(poll_script(&app))) }
    }
}

/// `GET /auth/device/status`: the waiting browser's poll. Answers `pending`,
/// `approved`, `consumed` or `expired`; the approved answer is the one that
/// carries the session, and it can happen once.
pub async fn status(State(state): State<AppState>, jar: CookieJar) -> Response {
    let Some(cookie) = jar.get(DEVICE_COOKIE) else {
        return Json(status_json("expired")).into_response();
    };
    let secret = cookie.value().to_owned();
    let secret_hash = hash(secret.as_bytes());

    match station_store::consume_device_login(&state.pool, &secret_hash, APPROVAL_WINDOW_SECONDS)
        .await
    {
        Err(err) => {
            tracing::error!(%err, "consuming a device login");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(status_json("error")),
            )
                .into_response()
        }
        Ok(Some(subject)) => {
            let jar = jar
                .remove(cleared_device_cookie(state.config.insecure_cookies))
                .add(session::minted_cookie(
                    &state.config.session_key,
                    state.config.session_max_age_days,
                    &subject,
                    state.config.insecure_cookies,
                ));
            (jar, Json(status_json("approved"))).into_response()
        }
        Ok(None) => {
            // No session: say why without pretending one is on its way.
            let state_name =
                match station_store::device_login_by_secret(&state.pool, &secret_hash).await {
                    Ok(Some(login)) => match login.state(Utc::now(), APPROVAL_WINDOW_SECONDS) {
                        station_store::DeviceState::Pending => "pending",
                        station_store::DeviceState::Consumed => "consumed",
                        station_store::DeviceState::Approved
                        | station_store::DeviceState::Expired => "expired",
                    },
                    Ok(None) | Err(_) => "expired",
                };
            Json(status_json(state_name)).into_response()
        }
    }
}

fn status_json(status: &str) -> serde_json::Value {
    serde_json::json!({ "status": status })
}

/// `POST /auth/device/approve`: a signed-in browser binds the waiting one to
/// itself. Same-site POST with the session cookie, and the Origin header is
/// checked as well when the browser sends one.
pub async fn approve(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    Form(form): Form<ApproveForm>,
) -> Response {
    if !same_origin(&headers, &state.config.base_url) {
        return plain::page(
            StatusCode::FORBIDDEN,
            "Not this site",
            "An approval must come from this site's own page.",
        );
    }
    let ip = client_ip(&headers);
    match station_store::allow_rate(&state.pool, "device-approve", &ip, APPROVE_PER_MINUTE).await {
        Err(err) => return internal(&err),
        Ok(false) => {
            return plain::page(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many attempts",
                "Wait a minute and try again.",
            );
        }
        Ok(true) => {}
    }

    let Some(code) = normalize_code(&form.code) else {
        return no_such_code();
    };
    let code_hash = hash(code.as_bytes());
    let login = match station_store::device_login_by_code(&state.pool, &code_hash).await {
        Err(err) => return internal(&err),
        Ok(None) => return no_such_code(),
        Ok(Some(login)) => login,
    };
    match login.state(Utc::now(), APPROVAL_WINDOW_SECONDS) {
        station_store::DeviceState::Pending => {}
        station_store::DeviceState::Approved => {
            return Html(
                device_page(
                    "Already approved",
                    html! { p { "The other browser is signing in. Nothing else is needed here." } },
                )
                .into_string(),
            )
            .into_response();
        }
        station_store::DeviceState::Consumed => {
            return plain::page(
                StatusCode::GONE,
                "This code was already used",
                "Reload the other screen for a new one.",
            );
        }
        station_store::DeviceState::Expired => {
            return plain::page(
                StatusCode::GONE,
                "This code expired",
                "Reload the other screen for a new code.",
            );
        }
    }

    match station_store::approve_device_login(&state.pool, &code_hash, user.id).await {
        Err(err) => internal(&err),
        // The conditional update lost a race with expiry or another approver.
        Ok(false) => plain::page(
            StatusCode::GONE,
            "This code is no longer active",
            "Reload the other screen for a new code.",
        ),
        Ok(true) => Redirect::to(&format!("/auth/device?code={code}&approved=1")).into_response(),
    }
}

#[derive(Debug, Deserialize)]
pub struct ApproveForm {
    code: String,
}

/// The eight characters, in the one shape a person reads and types.
pub fn format_code(code: &str) -> String {
    let (head, tail) = code.split_at(code.len().min(4));
    if tail.is_empty() {
        head.to_owned()
    } else {
        format!("{head}-{tail}")
    }
}

/// What a typed or scanned code means: uppercase, no separators, exactly eight
/// characters, each from the alphabet. Anything else is no code at all.
pub fn normalize_code(raw: &str) -> Option<String> {
    let code: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if code.len() != CODE_LEN || !code.bytes().all(|byte| CODE_ALPHABET.contains(&byte)) {
        return None;
    }
    Some(code)
}

/// The code a waiting browser shows: a keyed function of its secret, so a
/// reload shows the same code and the database only ever holds the hash.
///
/// Eight bytes of HMAC, each masked to the 32-letter alphabet. The secret is
/// 256 bits of randomness; the code exposes forty of them as a capability,
/// which is the point — a person types it.
fn code_for(key: &[u8; 32], secret: &str) -> String {
    let mut mac = match <HmacSha256 as Mac>::new_from_slice(key) {
        Ok(mac) => mac,
        Err(_) => return String::new(),
    };
    mac.update(b"device-code\0");
    mac.update(secret.as_bytes());
    let bytes = mac.finalize().into_bytes();
    bytes
        .iter()
        .take(CODE_LEN)
        // 256 is a multiple of 32, so masking is an unbiased index.
        .map(|byte| CODE_ALPHABET[usize::from(byte & 0x1f)] as char)
        .collect()
}

/// The waiting browser's half of the handoff: 32 random bytes, URL-safe.
fn new_secret() -> String {
    let mut bytes = [0u8; 32];
    // getrandom fails only where a platform has no entropy source, which is
    // not a condition a web service runs in.
    let _ = getrandom::fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn hash(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// The QR, inline: no image endpoint, no JavaScript library, no network. A
/// quiet zone of four modules is part of the code.
pub fn qr_svg(data: &str) -> Option<String> {
    let qr = qrcodegen::QrCode::encode_text(data, qrcodegen::QrCodeEcc::Medium).ok()?;
    let border = 4;
    let size = qr.size();
    let extent = size + border * 2;
    let mut path = String::new();
    for y in 0..size {
        for x in 0..size {
            if qr.get_module(x, y) {
                path.push_str(&format!("M{} {}h1v1h-1z", x + border, y + border));
            }
        }
    }
    Some(format!(
        concat!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {extent} {extent}\" ",
            "shape-rendering=\"crispEdges\" role=\"img\" aria-label=\"Sign-in QR code\">",
            "<rect width=\"{extent}\" height=\"{extent}\" fill=\"#ffffff\"/>",
            "<path d=\"{path}\" fill=\"#000000\"/></svg>"
        ),
        extent = extent,
        path = path
    ))
}

fn device_cookie(secret: String, insecure: bool) -> Cookie<'static> {
    let mut cookie = session::cookie(DEVICE_COOKIE, secret, CODE_TTL_SECONDS, insecure);
    cookie.set_same_site(SameSite::Lax);
    cookie
}

fn cleared_device_cookie(insecure: bool) -> Cookie<'static> {
    let mut cookie = session::cleared(DEVICE_COOKIE, insecure);
    cookie.set_same_site(SameSite::Lax);
    cookie
}

fn no_such_code() -> Response {
    plain::page(
        StatusCode::NOT_FOUND,
        "No such code",
        "That code is not active. Check the screen that shows it and try again.",
    )
}

fn internal(source: &station_store::StoreError) -> Response {
    tracing::error!(%source, "the device login");
    plain::page(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong",
        "The station could not complete this sign-in. Try again in a moment.",
    )
}

/// The login that returns to the approval page. `next` is a local path, which
/// the callback refuses to treat as anything else.
fn login_link(state: &AppState, code: &str) -> String {
    let mut url = state.config.base_url.clone();
    url.set_path("/auth/login");
    url.query_pairs_mut()
        .append_pair("next", &format!("/auth/device?code={code}"));
    url.to_string()
}

/// The waiting browser's user agent, shortened for the approver's eyes and cut
/// off before it becomes a paragraph.
fn user_agent(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.chars().take(200).collect())
}

/// What kind of browser is asking, in words a person recognises.
fn short_agent(agent: Option<&str>) -> String {
    let Some(agent) = agent else {
        return "An unknown browser".to_owned();
    };
    for (needle, name) in [
        ("iPhone", "An iPhone"),
        ("iPad", "An iPad"),
        ("Android", "An Android browser"),
        ("Firefox", "Firefox"),
        ("Edg/", "Edge"),
        ("Chrome", "Chrome"),
        ("Safari", "Safari"),
    ] {
        if agent.contains(needle) {
            return name.to_owned();
        }
    }
    agent.chars().take(80).collect()
}

fn when(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// The first hop a proxy names, then the direct peer; the rate-limit key.
pub(crate) fn client_ip(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            headers
                .get("x-real-ip")
                .and_then(|value| value.to_str().ok())
                .map(|value| value.trim().to_owned())
        })
        .unwrap_or_else(|| "unknown".to_owned())
}

/// A browser sends `Origin` on a form POST; when it does, it must be this
/// site. SameSite=Lax already keeps another site's cookie out of the request;
/// this is the second lock, and a request without the header (a test, curl)
/// still has to hold the session cookie.
fn same_origin(headers: &HeaderMap, base: &Url) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str().map(Url::parse) else {
        return false;
    };
    let Ok(origin) = origin else {
        return false;
    };
    origin.scheme() == base.scheme()
        && origin.host_str() == base.host_str()
        && origin.port_or_known_default() == base.port_or_known_default()
}

/// The poll, inline: small enough that the page needs no bundle. `approved`
/// means the status response already set the session cookie, so navigating
/// lands signed in. An ended code reloads the page, which mints a new one.
fn poll_script(app_url: &str) -> String {
    format!(
        r#"(() => {{
  const tick = () => {{
    fetch('/auth/device/status', {{cache: 'no-store'}})
      .then((response) => response.json())
      .then((body) => {{
        if (body.status === 'approved') {{ window.location.replace('{app_url}'); return; }}
        if (body.status === 'expired' || body.status === 'consumed') {{ window.location.reload(); return; }}
        setTimeout(tick, 2000);
      }})
      .catch(() => setTimeout(tick, 4000));
  }};
  setTimeout(tick, 1000);
}})();"#
    )
}

fn code_form(code: Option<&str>) -> Markup {
    html! {
        form method="get" action="/auth/device" {
            label for="code" { "Code on the other screen" }
            input
                id="code"
                name="code"
                type="text"
                inputmode="text"
                autocomplete="one-time-code"
                autocapitalize="characters"
                spellcheck="false"
                maxlength="9"
                placeholder="ABCD-EFGH"
                required
                value=(code.map(format_code).unwrap_or_default());
            button type="submit" class="button" { "Continue" }
        }
    }
}

fn device_page(title: &str, body: Markup) -> Markup {
    html! {
        (PreEscaped("<!DOCTYPE html>"))
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="robots" content="noindex";
                title { (title) " · flashcard-station" }
                style { (PreEscaped(STYLE)) }
            }
            body {
                main {
                    h1 { (title) }
                    (body)
                }
            }
        }
    }
}

const STYLE: &str = "\
:root { color-scheme: light dark; }\
body { margin: 0; min-height: 100vh; display: grid; place-items: center;\
 font-family: system-ui, sans-serif; }\
main { width: min(26rem, 100%); padding: 2rem; text-align: center; }\
h1 { font-size: 1.4rem; margin: 0 0 1rem; }\
p { line-height: 1.6; text-align: left; }\
a { color: #2563eb; }\
.qr { width: min(16rem, 70vw); margin: 1.5rem auto; padding: 0.75rem;\
 background: #ffffff; border-radius: 0.75rem; }\
.qr svg { display: block; width: 100%; height: auto; }\
.code { font-family: ui-monospace, SFMono-Regular, Menlo, monospace;\
 font-size: 2rem; font-weight: 700; letter-spacing: 0.16em; text-align: center;\
 margin: 1rem 0; }\
.meta { font-size: 0.9rem; opacity: 0.78; }\
form { display: grid; gap: 0.75rem; margin: 1.25rem 0; text-align: left; }\
label { font-size: 0.9rem; }\
input { font: inherit; padding: 0.7rem; border-radius: 0.5rem;\
 border: 1px solid #9ca3af; background: transparent; color: inherit; }\
.button, button { display: inline-block; padding: 0.7rem 1.2rem; border: 0;\
 border-radius: 0.6rem; background: #2563eb; color: #ffffff; cursor: pointer;\
 font: inherit; text-decoration: none; text-align: center; }\
button.button { width: 100%; }";

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn a_code_is_eight_letters_from_the_unambiguous_alphabet() {
        let code = code_for(&[7u8; 32], "a-secret");
        assert_eq!(code.len(), CODE_LEN);
        assert!(
            code.bytes().all(|byte| CODE_ALPHABET.contains(&byte)),
            "{code}"
        );
        for confused in ['I', 'O', '0', '1'] {
            assert!(!code.contains(confused));
        }
    }

    /// The code is what makes a reload show the same screen; it must not
    /// change between two derivations, and it must depend on both inputs.
    #[test]
    fn a_code_is_derived_from_the_secret_and_the_key() {
        let key = [7u8; 32];
        assert_eq!(code_for(&key, "one"), code_for(&key, "one"));
        assert_ne!(code_for(&key, "one"), code_for(&key, "two"));
        assert_ne!(code_for(&key, "one"), code_for(&[8u8; 32], "one"));
    }

    #[test]
    fn a_typed_code_normalizes_but_a_wrong_one_does_not() {
        assert_eq!(normalize_code("abcd-efgh").as_deref(), Some("ABCDEFGH"));
        assert_eq!(normalize_code(" ABCD EFGH ").as_deref(), Some("ABCDEFGH"));
        assert!(normalize_code("ABCD-EFG").is_none());
        assert!(normalize_code("ABCD-EFGHI").is_none());
        assert!(normalize_code("ABCD-EFG0").is_none(), "no zero");
        assert!(normalize_code("ABCD-EFGI").is_none(), "no I");
        assert!(normalize_code("").is_none());
    }

    #[test]
    fn a_code_is_formatted_in_two_groups() {
        assert_eq!(format_code("ABCDEFGH"), "ABCD-EFGH");
        assert_eq!(format_code("ABC"), "ABC");
    }

    #[test]
    fn the_qr_is_inline_svg_with_a_quiet_zone() {
        let svg = qr_svg("https://station.test/auth/device?code=ABCDEFGH").expect("a QR");
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("viewBox="));
        assert!(svg.contains("<path d=\"M"));
        assert!(svg.contains("aria-label=\"Sign-in QR code\""));
        assert!(qr_svg(&"x".repeat(10_000)).is_none(), "too much is refused");
    }

    #[test]
    fn a_secret_is_url_safe_and_long() {
        let secret = new_secret();
        assert!(secret.len() >= 40);
        assert!(
            secret
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert_ne!(secret, new_secret());
    }

    #[test]
    fn a_cross_site_origin_is_refused_and_a_missing_one_is_not() {
        let base = Url::parse("https://station.test").expect("base");
        let mut headers = HeaderMap::new();
        assert!(same_origin(&headers, &base), "curl has no Origin");
        headers.insert(header::ORIGIN, "https://station.test".parse().expect(""));
        assert!(same_origin(&headers, &base));
        headers.insert(header::ORIGIN, "https://evil.test".parse().expect(""));
        assert!(!same_origin(&headers, &base));
        headers.insert(header::ORIGIN, "http://station.test".parse().expect(""));
        assert!(!same_origin(&headers, &base), "scheme matters");
    }
}
