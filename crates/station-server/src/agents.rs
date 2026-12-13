//! The agent pages: unstyled plain HTML, written for a visiting language
//! model, not for a human eye.
//!
//! The first page is the phone menu: instructions that make the visitor into
//! a Chinese language tutor, and the signed-in person's projects, most
//! recently fed first. The second is the operator's manual for one of those
//! projects: the HSK rules, the words recent Again and Hard reviews say to
//! emphasise, the project's vocabulary, its sentences as material, and —
//! separately, because they are not reviews — any words an opt-in dialogue
//! analysis suspected were difficult.
//!
//! There are two doors to the same pages. `/agents` sits behind the session
//! guard, for the owner. `/a/<phrase>` is public and read-only: five words the
//! owner recited to the model, hashed in the database, expiring, and unable to
//! do anything but GET these pages. Neither door ever answers another person's
//! project: the project is looked up with the owner the door resolved.
//!
//! No CSS anywhere in here, on purpose: nothing in these pages is for a
//! browser to render nicely, and the day something wants styling is the day
//! it has grown a human audience by mistake.

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
};
use chrono::{DateTime, Duration, Utc};
use maud::{Markup, PreEscaped, html};
use url::Url;
use uuid::Uuid;

use crate::{
    device::client_ip,
    phrase, plain, state,
    state::{AppState, CurrentUser},
};

/// A new phrase replaces the old one; these keep a signed-in page from being
/// a phrase factory and a client from rotating everyone else's budget.
const PHRASE_CREATE_PER_MINUTE_USER: i32 = 5;
const PHRASE_CREATE_PER_MINUTE_IP: i32 = 10;

/// Revoked and expired phrases linger a month, so a late model gets "gone"
/// rather than a page that never existed.
const PHRASE_SWEEP_GRACE_SECONDS: i64 = 30 * 86_400;

/// Which person's pages these are, where their links point, and whether this
/// is the recited, read-only door.
struct Scope {
    owner_id: Uuid,
    /// `/agents` or `/a/<phrase>`, without a trailing slash.
    prefix: String,
    /// The expiry the recited page announces; `None` behind the session.
    expires_at: Option<DateTime<Utc>>,
}

/// `GET /agents`: the tutor's front door, and the owner's phrase for a model.
pub async fn index(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
) -> Response {
    let phrase = match current_phrase(&state, user.id, &client_ip(&headers)).await {
        Ok(phrase) => phrase,
        Err(err) => return internal(err),
    };
    let scope = Scope {
        owner_id: user.id,
        prefix: "/agents".to_owned(),
        expires_at: None,
    };
    match render_index(&state, &scope, phrase.as_ref()).await {
        Ok(page) => Html(page.into_string()).into_response(),
        Err(err) => internal(err),
    }
}

/// `GET /agents/{name}`: the conversational-partner prompt for one of the
/// signed-in person's projects, generated from what that project holds.
pub async fn project(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(name): Path<String>,
) -> Response {
    let scope = Scope {
        owner_id: user.id,
        prefix: "/agents".to_owned(),
        expires_at: None,
    };
    match render_project(&state, &scope, &name).await {
        Ok(Some(page)) => Html(page.into_string()).into_response(),
        Ok(None) => no_such_project(),
        Err(err) => internal(err),
    }
}

/// `GET /a/{phrase}`: the agent index, for a model that was given the words.
pub async fn recited_index(State(state): State<AppState>, Path(raw): Path<String>) -> Response {
    let scope = match read_only_scope(&state, &raw).await {
        Ok(scope) => scope,
        Err(response) => return response,
    };
    match render_index(&state, &scope, None).await {
        Ok(page) => Html(page.into_string()).into_response(),
        Err(err) => internal(err),
    }
}

/// `GET /a/{phrase}/{project}`: that person's project manual, read-only.
pub async fn recited_project(
    State(state): State<AppState>,
    Path((raw, project)): Path<(String, String)>,
) -> Response {
    let scope = match read_only_scope(&state, &raw).await {
        Ok(scope) => scope,
        Err(response) => return response,
    };
    match render_project(&state, &scope, &project).await {
        Ok(Some(page)) => Html(page.into_string()).into_response(),
        Ok(None) => no_such_project(),
        Err(err) => internal(err),
    }
}

/// `POST /agents/rotate`: a new phrase, and the old URL stops working in the
/// same transaction.
pub async fn rotate(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
) -> Response {
    let ip = client_ip(&headers);
    match station_store::allow_rate(
        &state.pool,
        "phrase-rotate-user",
        &user.id.to_string(),
        PHRASE_CREATE_PER_MINUTE_USER,
    )
    .await
    {
        Err(err) => return internal(err),
        Ok(false) => return rate_limited(),
        Ok(true) => {}
    }
    match station_store::allow_rate(
        &state.pool,
        "phrase-rotate-ip",
        &ip,
        PHRASE_CREATE_PER_MINUTE_IP,
    )
    .await
    {
        Err(err) => return internal(err),
        Ok(false) => return rate_limited(),
        Ok(true) => {}
    }
    match mint_phrase(&state, user.id).await {
        Ok(_) => Redirect::to("/agents").into_response(),
        Err(err) => internal(err),
    }
}

/// The person's live phrase, or a fresh one when they have none.
///
/// A page view is not a rotation: an existing phrase is shown again, and only
/// an absent or expired one is created. When the creation budget is spent, the
/// page still renders — with a note instead of a phrase — because the projects
/// are the part the person came for.
async fn current_phrase(
    state: &AppState,
    user_id: Uuid,
    ip: &str,
) -> Result<Option<(String, DateTime<Utc>)>, station_store::StoreError> {
    if let Some(row) = station_store::active_agent_phrase(&state.pool, user_id).await? {
        let phrase = phrase::derive(&state.config.session_key, row.user_id, &row.seed);
        return Ok(Some((phrase, row.expires_at)));
    }
    if !station_store::allow_rate(
        &state.pool,
        "phrase-create-user",
        &user_id.to_string(),
        PHRASE_CREATE_PER_MINUTE_USER,
    )
    .await?
    {
        return Ok(None);
    }
    if !station_store::allow_rate(
        &state.pool,
        "phrase-create-ip",
        ip,
        PHRASE_CREATE_PER_MINUTE_IP,
    )
    .await?
    {
        return Ok(None);
    }
    Ok(Some(mint_phrase(state, user_id).await?))
}

/// Creates a phrase, revoking the person's previous one, and answers the words
/// to show and the expiry to announce.
async fn mint_phrase(
    state: &AppState,
    user_id: Uuid,
) -> Result<(String, DateTime<Utc>), station_store::StoreError> {
    if let Err(err) =
        station_store::sweep_agent_phrases(&state.pool, PHRASE_SWEEP_GRACE_SECONDS).await
    {
        tracing::warn!(%err, "sweeping ended agent phrases");
    }
    let seed = phrase::new_seed();
    let words = phrase::derive(&state.config.session_key, user_id, &seed);
    let expires_at = Utc::now() + Duration::hours(state.config.agent_phrase_hours);
    let row = station_store::create_agent_phrase(
        &state.pool,
        user_id,
        &phrase::hash(&words),
        &seed,
        expires_at,
    )
    .await?;
    Ok((words, row.expires_at))
}

/// The owner a recited phrase names, or the plain answer that there is none.
async fn read_only_scope(state: &AppState, raw: &str) -> Result<Scope, Response> {
    let Some(canonical) = phrase::normalize(raw) else {
        return Err(plain::page(
            StatusCode::NOT_FOUND,
            "No such agent link",
            "This link is not one the station made. The five words must match a phrase its owner recited.",
        ));
    };
    let lookup = match station_store::agent_phrase(&state.pool, &phrase::hash(&canonical)).await {
        Ok(lookup) => lookup,
        Err(err) => return Err(internal(err)),
    };
    let Some(lookup) = lookup else {
        return Err(plain::page(
            StatusCode::NOT_FOUND,
            "No such agent link",
            "This link is not one the station made, or its owner has already replaced it.",
        ));
    };
    if lookup.revoked_at.is_some() || lookup.expires_at <= Utc::now() {
        return Err(plain::page(
            StatusCode::GONE,
            "This agent link has expired",
            "Ask the station's owner for a new phrase; the old link cannot be revived.",
        ));
    }
    Ok(Scope {
        owner_id: lookup.user_id,
        prefix: format!("/a/{canonical}"),
        expires_at: Some(lookup.expires_at),
    })
}

/// The tutor's front door, for whichever door the visitor came through.
async fn render_index(
    state: &AppState,
    scope: &Scope,
    phrase: Option<&(String, DateTime<Utc>)>,
) -> Result<Markup, station_store::StoreError> {
    let projects = station_store::list_projects(&state.pool, scope.owner_id).await?;
    // maud is a synchronous macro: every count is read before the markup.
    let mut rows = Vec::new();
    for project in &projects {
        let words = station_store::word_count(&state.pool, scope.owner_id, project.id).await?;
        let sentences =
            station_store::sentence_count(&state.pool, scope.owner_id, project.id).await?;
        rows.push((project, words, sentences));
    }

    let body = html! {
        h1 { "flashcard-station: instructions for language tutors" }
        (read_only_notice(scope))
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
                    a href=(project_href(&state.config.base_url, &scope.prefix, &project.name)) {
                        (project.name)
                    }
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
        @if scope.expires_at.is_none() {
            (phrase_section(state, phrase))
        }
    };
    Ok(page(state.config.base_url.as_str(), body))
}

/// The conversational-partner prompt for one project, or `None` when the owner
/// has no project by that name.
async fn render_project(
    state: &AppState,
    scope: &Scope,
    name: &str,
) -> Result<Option<Markup>, station_store::StoreError> {
    let Some(project) = station_store::project_by_name(&state.pool, scope.owner_id, name).await?
    else {
        return Ok(None);
    };

    let words = station_store::project_words(
        &state.pool,
        scope.owner_id,
        project.id,
        state.config.tutor_words,
    )
    .await?;
    let sentences = station_store::project_sentences(
        &state.pool,
        scope.owner_id,
        project.id,
        state.config.tutor_sentences,
    )
    .await?;
    let struggled = station_store::struggled_words(
        &state.pool,
        scope.owner_id,
        project.id,
        Utc::now() - Duration::days(state.config.tutor_struggled_days.max(0)),
        state.config.tutor_struggled_words,
    )
    .await?;
    let histogram = station_store::hsk_histogram(&state.pool, scope.owner_id, project.id).await?;
    let hints = station_store::project_hints(&state.pool, scope.owner_id, project.id, 50).await?;
    let stats = station_store::stats(&state.pool, scope.owner_id, project.id, Utc::now()).await?;
    let sentence_total =
        station_store::sentence_count(&state.pool, scope.owner_id, project.id).await?;

    let mut levels = String::new();
    for bucket in &histogram {
        let level = bucket
            .hsk_level
            .map(|l| format!("HSK {l}"))
            .unwrap_or_else(|| "outside the HSK lists".to_owned());
        levels += &format!("{level}: {} words\n", bucket.words);
    }

    let index_href = state::absolute(&state.config.base_url, &scope.prefix);
    let body = html! {
        h1 { "Project " (project.name) ": your operating manual" }
        (read_only_notice(scope))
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

        @if !struggled.is_empty() {
            h2 { "Words to emphasise in this conversation" }
            p {
                "The owner rated these words Again or Hard recently. Build two or three"
                " new sentences around each one, use each at least twice, and revisit"
                " them before the conversation ends. Do not merely list them."
            }
            ul {
                @for word in &struggled {
                    li {
                        (word.hanzi)
                        @if let Some(pinyin) = &word.pinyin {
                            " (" (pinyin) ")"
                        }
                        @if let Some(gloss) = &word.gloss {
                            " — " (gloss)
                        }
                        @if let Some(level) = word.hsk_level {
                            " · HSK " (level)
                        }
                        " · " (struggle_reason(word, state.config.tutor_struggled_days))
                    }
                }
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
        p { a href=(index_href) { "Back to the projects" } }
    };
    Ok(Some(page(state.config.base_url.as_str(), body)))
}

/// The one line a recited page must carry: it is read-only, and the words stop
/// working at a known time.
fn read_only_notice(scope: &Scope) -> Markup {
    match scope.expires_at {
        Some(expires_at) => html! {
            p.readonly {
                "This is a read-only view: there is no login, no API and no way to change anything"
                " from here. The link expires " (when(expires_at)) "."
            }
        },
        None => html! {},
    }
}

/// The signed-in owner's own phrase, the URL a model opens with it, and the
/// button that replaces both.
fn phrase_section(state: &AppState, phrase: Option<&(String, DateTime<Utc>)>) -> Markup {
    match phrase {
        Some((words, expires_at)) => {
            let url = state::absolute(&state.config.base_url, &format!("/a/{words}"));
            html! {
                h2 { "Read-only link for a visiting model" }
                p {
                    "Recite these five words to the model: "
                    strong { (words) }
                }
                p {
                    "It then opens " a href=(url) { (url) } " and reads this page and the project"
                    " manuals, read-only, without a login."
                }
                p {
                    "The link expires " (when(*expires_at)) ". Rotating it makes a new phrase and"
                    " stops the old one immediately."
                }
                form method="post" action="/agents/rotate" {
                    button type="submit" { "Rotate the phrase" }
                }
            }
        }
        None => html! {
            h2 { "Read-only link for a visiting model" }
            p {
                "A new phrase is rate-limited right now. Reload in a minute, or rotate from a"
                " session that has not made one this minute."
            }
        },
    }
}

/// An unstyled page: a doctype, a title, the body, and nothing else.
fn page(base_url: &str, body: Markup) -> Markup {
    html! {
        (PreEscaped("<!DOCTYPE html>"))
        html {
            head {
                meta charset="utf-8";
                meta name="robots" content="noindex";
                title { "flashcard-station" }
                link rel="canonical" href=(base_url);
            }
            body { (body) }
        }
    }
}

/// A project link under whichever door this page came through. Segments are
/// pushed rather than formatted, so a project name with a space or a slash is
/// one segment of the path and not two.
fn project_href(base: &Url, prefix: &str, name: &str) -> String {
    let mut url = base.clone();
    if let Ok(mut segments) = url.path_segments_mut() {
        segments.pop_if_empty();
        for segment in prefix.split('/').filter(|segment| !segment.is_empty()) {
            segments.push(segment);
        }
        segments.push(name);
    }
    url.to_string()
}

fn when(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// The reason one emphasised word is on the list, as the agent page states
/// it: the Again and Hard counts that qualified it, over the configured
/// window.
fn struggle_reason(word: &station_store::StruggledWord, days: i64) -> String {
    let mut counts = Vec::new();
    if word.again > 0 {
        counts.push(format!("Again {}", word.again));
    }
    if word.hard > 0 {
        counts.push(format!("Hard {}", word.hard));
    }
    if counts.is_empty() {
        return "rated Again or Hard recently".to_owned();
    }
    let days = days.max(1);
    let unit = if days == 1 { "day" } else { "days" };
    format!("{} in the last {} {}", counts.join(", "), days, unit)
}

fn no_such_project() -> Response {
    plain::page(
        StatusCode::NOT_FOUND,
        "No such project",
        "This station has no project by that name. Open the project list and use its link.",
    )
}

fn rate_limited() -> Response {
    plain::page(
        StatusCode::TOO_MANY_REQUESTS,
        "Too many new phrases",
        "Wait a minute before rotating again.",
    )
}

fn internal(source: station_store::StoreError) -> Response {
    tracing::error!("the agent pages: {source}");
    plain::page(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Something went wrong",
        "The station could not read this page. Try again in a moment.",
    )
}

// The agent pages quote `state::absolute`; the module is imported at the top.

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn a_project_link_is_one_path_segment_under_the_door() {
        let base = Url::parse("https://station.test").expect("base");
        assert_eq!(
            project_href(&base, "/agents", "Main"),
            "https://station.test/agents/Main"
        );
        assert_eq!(
            project_href(&base, "/a/amber-anchor-anvil-arrow-ash", "My Film"),
            "https://station.test/a/amber-anchor-anvil-arrow-ash/My%20Film"
        );
        assert_eq!(
            project_href(&base, "/a/amber-anchor-anvil-arrow-ash", "a/b"),
            "https://station.test/a/amber-anchor-anvil-arrow-ash/a%2Fb",
            "a slash in a name is not a new segment"
        );
    }
}
