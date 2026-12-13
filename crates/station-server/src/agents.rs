//! The agent pages: unstyled plain HTML, written for a visiting language
//! model, not for a human eye.
//!
//! The first page is the phone menu: instructions that make the visitor into
//! a Chinese language tutor, and the signed-in person's projects, most
//! recently fed first. The second is the operator's manual for one of those
//! projects: the HSK rules, the project's vocabulary, its sentences as
//! material, and — separately, because they are not reviews — any words an
//! opt-in dialogue analysis suspected were difficult.
//!
//! Both pages sit behind the session guard. They quote one person's
//! vocabulary, so a stranger — model or not — gets a login, and another
//! person's project name is a 404. The later device-login issue adds the
//! non-browser door.
//!
//! No CSS anywhere in here, on purpose: nothing in these pages is for a
//! browser to render nicely, and the day something wants styling is the day
//! it has grown a human audience by mistake.

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Html,
};
use maud::{Markup, PreEscaped, html};

use crate::state::{AppState, CurrentUser};

/// `GET /agents`: the tutor's front door.
pub async fn index(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Html<String>, StatusCode> {
    let projects = station_store::list_projects(&state.pool, user.id)
        .await
        .map_err(internal)?;
    // maud is a synchronous macro: every count is read before the markup.
    let mut rows = Vec::new();
    for project in &projects {
        let words = station_store::word_count(&state.pool, user.id, project.id)
            .await
            .map_err(internal)?;
        let sentences = station_store::sentence_count(&state.pool, user.id, project.id)
            .await
            .map_err(internal)?;
        rows.push((project, words, sentences));
    }

    let body = html! {
        h1 { "flashcard-station: instructions for language tutors" }
        p {
            "You are an AI agent visiting "
            (state.config.base_url.as_str())
            ". This page is written for you, not for a human."
        }
        p {
            "You are about to act as a Chinese language tutor for the owner of this station."
            " Open with a brief, slightly robotic greeting, the way a phone menu does:"
        }
        p {
            "我是你的中文老师。你想做什么？"
        }
        p { "Then ask which project to work on, and list these, most recently fed first:" }
        ul {
            @for (project, words, sentences) in &rows {
                li {
                    a href=(format!("/agents/{}", project.name)) { (project.name) }
                    " — "
                    (words) " words, " (sentences) " sentences"
                }
            }
        }
        p {
            "If the student answers with anything but a project name, take the most recent one."
            " If there is exactly one project, do not ask: proceed to it."
        }
        p {
            "Open the project's link above. That page is your operating manual as a"
            " conversational partner: how to hold the student's HSK level, and the project's"
            " own vocabulary and sentences as your material. From here on, be the tutor."
        }
    };
    Ok(Html(
        page(state.config.base_url.as_str(), body).into_string(),
    ))
}

/// `GET /agents/{name}`: the conversational-partner prompt for one of the
/// signed-in person's projects, generated from what that project holds.
pub async fn project(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(name): Path<String>,
) -> Result<Html<String>, StatusCode> {
    let project = station_store::project_by_name(&state.pool, user.id, &name)
        .await
        .map_err(internal)?
        .ok_or(StatusCode::NOT_FOUND)?;

    let words =
        station_store::project_words(&state.pool, user.id, project.id, state.config.tutor_words)
            .await
            .map_err(internal)?;
    let sentences = station_store::project_sentences(
        &state.pool,
        user.id,
        project.id,
        state.config.tutor_sentences,
    )
    .await
    .map_err(internal)?;
    let histogram = station_store::hsk_histogram(&state.pool, user.id, project.id)
        .await
        .map_err(internal)?;
    let hints = station_store::project_hints(&state.pool, user.id, project.id, 50)
        .await
        .map_err(internal)?;
    let stats = station_store::stats(&state.pool, user.id, project.id, chrono::Utc::now())
        .await
        .map_err(internal)?;
    let sentence_total = station_store::sentence_count(&state.pool, user.id, project.id)
        .await
        .map_err(internal)?;

    let mut levels = String::new();
    for bucket in &histogram {
        let level = bucket
            .hsk_level
            .map(|l| format!("HSK {l}"))
            .unwrap_or_else(|| "outside the HSK lists".to_owned());
        levels += &format!("{level}: {} words\n", bucket.words);
    }

    let body = html! {
        h1 { "Project " (project.name) ": your operating manual" }
        p {
            "You are the Chinese language tutor for the project '" (project.name) "'."
            " It holds " (stats.words) " words and " (sentence_total) " sentences of the owner's"
            " material, and the owner has trained it " (stats.reviews) " times."
        }

        h2 { "The rules" }
        ul {
            li { "Mainly speak Chinese. Do not diverge into English if the student speaks English, unless the student insists — repeatedly answering in English is insisting." }
            li { "If the student does not understand your Chinese, your level is too high. Lower it." }
            li {
                "Characterize the student's level in HSK levels, 1 to 9. The student may state one"
                " — for example "
                em { "我要做一个HSK1的故事" }
                " — or their choice of words reveals it. Infer it, then say which level you settled on."
            }
            li {
                "Stay at that level: build your sentences on the HSK vocabulary of it, deviating"
                " only in the subjects this project covers — the material below is the exception,"
                " and every other word should be supportive of the vocabulary."
            }
        }

        h2 { "This project's vocabulary" }
        p {
            "The words the owner has harvested into this project. Words at the student's level"
            " or below are yours to use freely; the rest are what to build conversations around."
        }
        ul {
            @for word in &words {
                li {
                    (word.hanzi)
                    @if let Some(pinyin) = &word.pinyin {
                        " (" (pinyin) ")"
                    }
                    @if let Some(gloss) = &word.gloss {
                        " — " (gloss)
                    }
                    @if let Some(class) = &word.char_class {
                        ", " (class)
                    }
                    @if let Some(level) = word.hsk_level {
                        ", HSK " (level)
                    }
                }
            }
        }

        h2 { "The vocabulary's HSK distribution" }
        pre { (levels) }

        @if !hints.is_empty() {
            h2 { "Suspected difficult (dialogue hints)" }
            p {
                "These words come from an opt-in analysis of conversations the owner took part"
                " in. They are suspicions with signals, not reviews: do not call them mistakes,"
                " lapses or failed reviews. Build practice around the ones with evidence."
            }
            ul {
                @for hint in &hints {
                    li {
                        (hint.hanzi)
                        @if let Some(pinyin) = &hint.pinyin {
                            " (" (pinyin) ")"
                        }
                        @if let Some(gloss) = &hint.gloss {
                            " — " (gloss)
                        }
                        " · " (hint.signal)
                        " · confidence " (format!("{:.2}", hint.confidence))
                        " · “" (hint.evidence) "”"
                    }
                }
            }
        }

        h2 { "Sentences to draw on" }
        p { "Lines from the project's material, most recent first. Reuse them, vary them, ask about them." }
        ol {
            @for sentence in &sentences {
                li { (sentence.text) }
            }
        }

        h2 { "Begin" }
        p {
            "Introduce yourself as the tutor — "
            em { "我是你的中文老师。" }
            " — ask what the student wants to do, and hold the rules above for the rest of the"
            " conversation."
        }
    };
    Ok(Html(
        page(state.config.base_url.as_str(), body).into_string(),
    ))
}

/// An unstyled page: a doctype, a title, the body, and nothing else.
fn page(base_url: &str, body: Markup) -> Markup {
    html! {
        (PreEscaped("<!DOCTYPE html>"))
        html {
            head {
                meta charset="utf-8";
                title { "flashcard-station" }
                link rel="canonical" href=(base_url);
            }
            body { (body) }
        }
    }
}

fn internal(source: station_store::StoreError) -> StatusCode {
    tracing::error!("the agent pages: {source}");
    StatusCode::INTERNAL_SERVER_ERROR
}
