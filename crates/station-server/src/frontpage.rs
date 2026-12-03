//! The public front page: what a human lands on and what a visiting agent
//! reads. One page, a little styling, and the one line of text an agent is
//! here for.
//!
//! The interactive service — the paste box, the flashcards, the settings —
//! lives behind the login at `/app`, as a client-side app. This page links
//! to it, and names the agent instructions, and that is all it does.

use std::sync::OnceLock;

use axum::{extract::State, response::Html};
use maud::{PreEscaped, html};

use crate::state::AppState;

/// When this process started. With one replica and a Recreate strategy, that
/// is the last time the Deployment rolled — a chart fix that restarts the
/// pod moves it, while the image's own stamp stays put.
static ROLLED_AT: OnceLock<chrono::DateTime<chrono::Utc>> = OnceLock::new();

/// Records the rollout time, once, at startup.
pub fn mark_rolled() {
    let _ = ROLLED_AT.set(chrono::Utc::now());
}

/// `GET /`: the landing page.
pub async fn page(State(state): State<AppState>) -> Html<String> {
    let agents_url = crate::state::absolute(&state.config.base_url, "/agents");
    let app_url = crate::state::absolute(&state.config.base_url, "/app");
    let released = image_line();
    let rolled = rolled_line();

    let body = html! {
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
                    p.agent {
                        "Agents are encouraged to visit "
                        a href="/agents" { (agents_url) }
                        "."
                    }
                    nav {
                        a.button href=(format!("{app_url}#paste")) { "Paste text" }
                        a.button href=(format!("{app_url}#projects")) { "Flashcards" }
                        a.button.secondary href=(format!("{app_url}#stats")) { "Statistics" }
                        a.button.secondary href="/agents" { "Agent instructions" }
                    }
                    p.release { (released) }
                    p.release { (rolled) }
                }
            }
        }
    };
    Html(body.into_string())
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
.release { font-size: 0.85rem; opacity: 0.7; margin-top: 1.5rem; }\
.agent { font-size: 0.9rem; opacity: 0.85; }";
