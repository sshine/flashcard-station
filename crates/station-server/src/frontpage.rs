//! The public front page: the one entry. A human lands here and a visiting
//! agent reads it, and both get the same server-rendered HTML — no wasm, no
//! JavaScript: the navigation and the login state are in the markup.
//!
//! Signed out, the page says what the station is, points at the agent
//! instructions, and offers the login. Signed in, it is the way into the
//! workspace: the app, the flashcards, the statistics, the settings, the
//! logout. The app at `/app` is what a login opens; this page is where the
//! visitor decides to go there.

use std::sync::OnceLock;

use axum::{extract::State, http::HeaderMap, response::Html};
use maud::{Markup, PreEscaped, html};
use url::Url;

use crate::{session, state, state::AppState};

/// When this process started. With one replica and a Recreate strategy, that
/// is the last time the Deployment rolled — a chart fix that restarts the
/// pod moves it, while the image's own stamp stays put.
static ROLLED_AT: OnceLock<chrono::DateTime<chrono::Utc>> = OnceLock::new();

/// Records the rollout time, once, at startup.
pub fn mark_rolled() {
    let _ = ROLLED_AT.set(chrono::Utc::now());
}

/// `GET /`: the landing page, in the variant the cookie jar asks for.
pub async fn page(State(state): State<AppState>, headers: HeaderMap) -> Html<String> {
    let signed_in = session::signed_in(&headers, &state.config.session_key);
    Html(render(&state.config.base_url, signed_in).into_string())
}

/// The page's markup. Pure, so the signed-out and signed-in variants are a
/// test's business rather than a browser's.
fn render(base: &Url, signed_in: bool) -> Markup {
    let agents_url = state::absolute(base, "/agents");
    let app = |fragment: &str| format!("{}#{fragment}", state::absolute(base, "/app"));
    let login_url = state::absolute(base, "/auth/login");
    let logout_url = state::absolute(base, "/auth/logout");
    let released = image_line();
    let rolled = rolled_line();

    html! {
        (PreEscaped(r#"<!DOCTYPE html>"#))
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { "flashcard-station" }
                meta name="description" content="A Chinese-learning station: paste text, train its words.";
                link rel="manifest" href="/manifest.webmanifest";
                link rel="icon" href="/icons/icon.svg" type="image/svg+xml";
                style { (PreEscaped(STYLE)) }
            }
            body {
                main {
                    h1 { "flashcard-station" }
                    p {
                        "A Chinese-learning station. Paste Chinese text — a sentence, a chapter,"
                        " a film's subtitles — and it is sliced into words and archived;"
                        " train the words as flashcards."
                    }
                    @if signed_in {
                        p.session { "Signed in." }
                        nav {
                            a.button href=(app("paste")) { "Open the app" }
                            a.button.secondary href=(app("projects")) { "Flashcards" }
                            a.button.secondary href=(app("stats")) { "Statistics" }
                            a.button.secondary href=(app("settings")) { "Settings" }
                            a.button.secondary href=(logout_url) { "Log out" }
                            a.button.secondary href="/how" { "How it remembers" }
                            a.button.secondary href="/agents" { "Agent instructions" }
                        }
                        p.agent {
                            "The agent instructions live at "
                            a href="/agents" { (agents_url) }
                            " and need no login."
                        }
                    } @else {
                        p {
                            "The workspace behind it is private: log in to paste Chinese text"
                            " and train its words as flashcards."
                        }
                        p.agent {
                            "Agents are encouraged to visit "
                            a href="/agents" { (agents_url) }
                            "."
                        }
                        nav {
                            a.button href=(login_url) { "Log in" }
                            a.button.secondary href="/auth/device" { "Sign in with another device" }
                            a.button.secondary href="/how" { "How it remembers" }
                            a.button.secondary href="/agents" { "Agent instructions" }
                        }
                    }
                    p.release { (released) }
                    p.release { (rolled) }
                }
            }
        }
    }
}

/// When this image was released: the git commit's timestamp, embedded at
/// build time by the flake. A dirty-tree build has none.
///
/// A chart-only change does not move this, because the image did not change;
/// [`rolled_line`] is the one that moves on every rollout.
fn image_line() -> String {
    let epoch = option_env!("STATION_RELEASE_EPOCH")
        .and_then(|raw| raw.parse::<i64>().ok())
        .filter(|epoch| *epoch > 1);
    match epoch.and_then(|epoch| chrono::DateTime::from_timestamp(epoch, 0)) {
        Some(released) => format!("Image released {} UTC", released.format("%Y-%m-%d %H:%M")),
        None => "Image released as a development build".to_owned(),
    }
}

/// When the Deployment last rolled: this process's start.
fn rolled_line() -> String {
    match ROLLED_AT.get() {
        Some(rolled) => format!("Deployment rolled {} UTC", rolled.format("%Y-%m-%d %H:%M")),
        None => "Deployment roll time not recorded".to_owned(),
    }
}

const STYLE: &str = "\
:root { color-scheme: light dark; }\
body { margin: 0; min-height: 100vh; display: grid; place-items: center;\
 font-family: system-ui, sans-serif; }\
main { max-width: 34rem; padding: 2rem; }\
h1 { font-size: 1.6rem; margin: 0 0 1rem; }\
p { line-height: 1.6; }\
nav { display: flex; flex-wrap: wrap; gap: 0.75rem; margin-top: 1.5rem; }\
.button { display: inline-block; padding: 0.7rem 1.2rem; border-radius: 0.6rem;\
 background: #2563eb; color: white; text-decoration: none; }\
.button.secondary { background: #6b7280; }\
.session { font-weight: 600; margin-bottom: 0; }\
.release { font-size: 0.85rem; opacity: 0.7; margin-top: 1.5rem; }\
.agent { font-size: 0.9rem; opacity: 0.85; }";

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    fn base() -> Url {
        Url::parse("https://station.test").expect("a base url")
    }

    /// Signed out: the login, the one sentence for agents, and no door into
    /// the workspace that would only redirect.
    #[test]
    fn signed_out_offers_the_login_and_the_agent_page() {
        let page = render(&base(), false).into_string();
        assert!(page.contains("href=\"https://station.test/auth/login\""));
        assert!(page.contains("Log in"));
        assert!(!page.contains("/auth/logout"));
        assert!(!page.contains("/app#"), "no app links before a login");
        assert!(page.contains("https://station.test/agents"));
        assert!(page.contains("Agents are encouraged to visit"));
        assert!(page.contains("href=\"/how\""));
        assert!(page.contains("How it remembers"));
    }

    /// Signed in: every screen the app has, the logout, and the agent page.
    #[test]
    fn signed_in_offers_the_workspace_navigation_and_the_logout() {
        let page = render(&base(), true).into_string();
        for fragment in ["paste", "projects", "stats", "settings"] {
            assert!(
                page.contains(&format!("https://station.test/app#{fragment}")),
                "the signed-in page links #{fragment}"
            );
        }
        assert!(page.contains("href=\"https://station.test/auth/logout\""));
        assert!(page.contains("Log out"));
        assert!(!page.contains("/auth/login"));
        assert!(page.contains("https://station.test/agents"));
        assert!(page.contains("href=\"/how\""));
    }

    /// The page an agent reads is the page a human lands on: no wasm, no
    /// script, no JavaScript needed to see the navigation.
    #[test]
    fn the_page_needs_no_javascript() {
        for signed_in in [false, true] {
            let page = render(&base(), signed_in).into_string();
            assert!(
                !page.to_lowercase().contains("<script"),
                "the landing page renders without wasm"
            );
            assert!(page.contains("flashcard-station"));
        }
    }
}
