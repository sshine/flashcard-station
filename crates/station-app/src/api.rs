//! The API client: what the server's JSON looks like on this side, and the
//! two ways of talking to it — a plain request, and the paste, which streams.
//!
//! Everything here is hand-rolled over web-sys: the wasm ecosystem's fetch
//! wrappers change shape more often than fetch itself does.

use serde::de::DeserializeOwned;
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::JsFuture;

/// One project, as the picker and the paste screen list them. `words` is the
/// project's active vocabulary, which the picker shows so two projects with
/// similar names can be told apart.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    /// Absent from the responses that only echo a project row, such as a
    /// create or a rename.
    #[serde(default)]
    pub words: i64,
}

/// What a training session holds.
#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Queue {
    pub due: Vec<Card>,
    pub new: Vec<Card>,
    pub stats: Stats,
}

/// One card: the front is `hanzi`; everything else is the back.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Card {
    pub word_id: String,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
}

/// The project's numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize)]
pub struct Stats {
    pub words: i64,
    pub cards: i64,
    pub due: i64,
    pub reviews: i64,
}

/// What one self-assessment did.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
pub struct ReviewOutcome {
    pub interval_days: f64,
    pub was_new: bool,
}

/// What one paste did, as the chat screen tells it — the job row's own
/// counts, read through `Job` now that a paste is queued rather than answered
/// inline.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Job {
    pub id: String,
    pub project_id: String,
    /// True when the paste was marked as a conversation the learner took
    /// part in, which opts it into dialogue analysis.
    pub dialogue: bool,
    /// queued | running | done | failed | cancelled
    pub status: String,
    /// queued | slicing | indexed | enriching | done
    pub phase: String,
    pub sentences: Option<i32>,
    pub words: Option<i32>,
    pub new_words: Option<i32>,
    pub enriched: i64,
    pub note: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    /// Claimed, and each phase's end: the timeline's wall times.
    pub started_at: Option<String>,
    pub sliced_at: Option<String>,
    pub indexed_at: Option<String>,
    pub enriched_at: Option<String>,
    pub finished_at: Option<String>,
    pub dump_id: Option<String>,
    /// When the load this job made was unloaded, if it is.
    pub unloaded_at: Option<String>,
}

/// A `GET`, answered as one value.
pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let window = window()?;
    let response = JsFuture::from(window.fetch_with_str(path))
        .await
        .map_err(js_error)?;
    let response: web_sys::Response = response.dyn_into().map_err(js_error)?;
    if !response.ok() {
        return Err(status_message(&response).await);
    }
    let text = JsFuture::from(response.text().map_err(js_error)?)
        .await
        .map_err(js_error)?
        .as_string()
        .unwrap_or_default();
    serde_json::from_str(&text).map_err(|err| format!("the reply was not the JSON expected: {err}"))
}

/// A `POST` with a JSON body, answered as one value.
pub async fn post<T: DeserializeOwned>(path: &str, body: &str) -> Result<T, String> {
    let window = window()?;
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_body(&JsValue::from_str(body));
    let request = web_sys::Request::new_with_str_and_init(path, &init).map_err(js_error)?;
    request
        .headers()
        .set("content-type", "application/json")
        .map_err(js_error)?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(js_error)?;
    let response: web_sys::Response = response.dyn_into().map_err(js_error)?;
    if !response.ok() {
        return Err(status_message(&response).await);
    }
    let text = JsFuture::from(response.text().map_err(js_error)?)
        .await
        .map_err(js_error)?
        .as_string()
        .unwrap_or_default();
    serde_json::from_str(&text).map_err(|err| format!("the reply was not the JSON expected: {err}"))
}

/// A `PATCH` with a JSON body, answered as one value.
pub async fn patch<T: DeserializeOwned>(path: &str, body: &str) -> Result<T, String> {
    let window = window()?;
    let init = web_sys::RequestInit::new();
    init.set_method("PATCH");
    init.set_body(&JsValue::from_str(body));
    let request = web_sys::Request::new_with_str_and_init(path, &init).map_err(js_error)?;
    request
        .headers()
        .set("content-type", "application/json")
        .map_err(js_error)?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(js_error)?;
    let response: web_sys::Response = response.dyn_into().map_err(js_error)?;
    if !response.ok() {
        return Err(status_message(&response).await);
    }
    let text = JsFuture::from(response.text().map_err(js_error)?)
        .await
        .map_err(js_error)?
        .as_string()
        .unwrap_or_default();
    serde_json::from_str(&text).map_err(|err| format!("the reply was not the JSON expected: {err}"))
}

/// A `DELETE`, answered with nothing but its status.
pub async fn delete(path: &str) -> Result<(), String> {
    let window = window()?;
    let init = web_sys::RequestInit::new();
    init.set_method("DELETE");
    let request = web_sys::Request::new_with_str_and_init(path, &init).map_err(js_error)?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(js_error)?;
    let response: web_sys::Response = response.dyn_into().map_err(js_error)?;
    if !response.ok() {
        return Err(status_message(&response).await);
    }
    Ok(())
}

/// A `POST` with no answer to read, for the buttons that only change state.
pub async fn post_empty(path: &str) -> Result<(), String> {
    let window = window()?;
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    let request = web_sys::Request::new_with_str_and_init(path, &init).map_err(js_error)?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(js_error)?;
    let response: web_sys::Response = response.dyn_into().map_err(js_error)?;
    if !response.ok() {
        return Err(status_message(&response).await);
    }
    Ok(())
}

/// Reads the clipboard, for the paste button. The browser asks the human
/// for permission; a refusal is an ordinary error here.
pub async fn read_clipboard() -> Result<String, String> {
    let window = window()?;
    let clipboard = window.navigator().clipboard();
    let text = JsFuture::from(clipboard.read_text())
        .await
        .map_err(js_error)?
        .as_string()
        .unwrap_or_default();
    Ok(text)
}

fn window() -> Result<web_sys::Window, String> {
    web_sys::window().ok_or_else(|| "the app is not in a browser".to_owned())
}

/// What a failed request says. The 401 is the session guard: the fetch
/// followed the login redirect, which no JSON call should have to parse.
/// Every other failure reads the server's `{ "error": "..." }` body so the
/// person sees what the server refused, not just its status code.
async fn status_message(response: &web_sys::Response) -> String {
    let status = response.status();
    if status == 401 {
        return "the session has expired; reload to log in again".to_owned();
    }
    let detail = response.text().ok().map(|future| async move {
        JsFuture::from(future)
            .await
            .ok()?
            .as_string()
            .filter(|body| !body.trim().is_empty())
    });
    let detail = match detail {
        Some(future) => future.await,
        None => None,
    }
    .map(|body| {
        let body = body.trim();
        serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|value| value.get("error")?.as_str().map(str::to_owned))
            .unwrap_or_else(|| body.chars().take(500).collect())
    });
    match detail {
        Some(detail) if !detail.is_empty() => {
            format!("the server answered {status}: {detail}")
        }
        _ => format!("the server answered {status}"),
    }
}

fn js_error(value: JsValue) -> String {
    value
        .as_string()
        .unwrap_or_else(|| "a browser call failed".to_owned())
}

/// One load as the global list shows it: the job and the project it went
/// into.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct JobEntry {
    #[serde(flatten)]
    pub job: Job,
    pub project_name: String,
}

/// One word on a dictionary page.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct DictionaryWord {
    pub word_id: String,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    pub occurrences: i64,
}

/// One word in a helper set, either the target or a helper.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct HelperWord {
    pub word_id: String,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
}

/// One helper beside a target word. The server flattens the word's own
/// fields into the object and adds where the helper came from.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct HelperCard {
    pub word_id: String,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    /// shared-character | component | related
    pub kind: String,
    pub reason: String,
}

/// A target word and the footholds the server found for it. `helpers` being
/// empty is the honest answer for a word that stands alone.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct HelperSet {
    pub target: HelperWord,
    pub helpers: Vec<HelperCard>,
}

/// One load and the words it added.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct LoadView {
    pub dump_id: String,
    pub project_id: String,
    pub project_name: String,
    pub created_at: String,
    pub unloaded_at: Option<String>,
    pub words: Vec<DictionaryWord>,
}

/// What an unload or restore changed: how many lines, memberships and cards
/// the load took with it, or brought back.
#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
pub struct LoadChange {
    pub unloaded: bool,
    pub sentences: i64,
    pub words: i64,
    pub cards: i64,
}

/// A project's whole vocabulary.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct DictionaryView {
    pub project: Project,
    pub words: Vec<DictionaryWord>,
}

/// The statistics snapshot, as the stats screen reads it.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Totals {
    pub words: i64,
    pub trained: i64,
    pub cards: i64,
    pub due: i64,
    pub reviews: i64,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ProjectStats {
    pub project_id: String,
    pub name: String,
    pub words: i64,
    pub trained: i64,
    pub unencountered: i64,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Day {
    pub date: String,
    pub reviews: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize)]
pub struct Streak {
    pub current: i64,
    pub longest: i64,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Statistics {
    pub totals: Totals,
    pub projects: Vec<ProjectStats>,
    pub daily: Vec<Day>,
    pub streak: Streak,
}

/// One arm of the holdout comparison: n, the count recalled, and the Wilson
/// 95% interval. Rates are absent when the arm has no observations.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize)]
pub struct Recall {
    pub n: i64,
    pub recalled: i64,
    pub rate: Option<f64>,
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
}

/// Trained against held-out recall at one fixed interval. The difference and
/// its interval are absent below the minimum sample of 30 per arm.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct IntervalComparison {
    pub day: i32,
    pub holdout: Recall,
    pub trained: Recall,
    pub difference_pp: Option<f64>,
    pub difference_ci_low_pp: Option<f64>,
    pub difference_ci_high_pp: Option<f64>,
    pub cohens_h: Option<f64>,
    pub enough: bool,
}

/// The holdout section's whole snapshot.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct HoldoutReport {
    pub pool_size: i64,
    pub contaminated: i64,
    pub seed: Option<i64>,
    pub algorithm: Option<String>,
    pub probe_algorithms: Vec<String>,
    pub intervals: Vec<IntervalComparison>,
    pub primary_day: i32,
    pub enough: bool,
    pub note: String,
}

/// One word on the exercise generation screen: its entry, how hard it has
/// been, and the latest ratings drawn as coloured squares.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ExerciseWord {
    pub word_id: String,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    pub stability: Option<f64>,
    pub review_count: i64,
    pub failure_rate: f64,
    pub recent_ratings: Vec<i16>,
}

/// One manual generation run.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ExerciseSet {
    pub id: String,
    pub project_id: String,
    pub status: String,
    pub phase: String,
    /// Words processed in the current phase; `word_count` is the total.
    pub phase_done: i32,
    pub note: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    /// Claimed, and each phase's end: the timeline's wall times.
    pub started_at: Option<String>,
    pub complex_at: Option<String>,
    pub breakdown_at: Option<String>,
    pub sentences_at: Option<String>,
    pub updated_at: String,
    pub finished_at: Option<String>,
    pub word_count: i64,
}

/// One auxiliary word beside a target.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ComplexWord {
    pub word_id: String,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    pub relation: String,
    pub reason: String,
}

/// One curated component edge of a character.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct CharacterComponent {
    pub component: String,
    pub kind: String,
    pub confidence: f64,
}

/// One character of a target word, with its entry, memory aid and components.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ExerciseCharacter {
    pub character: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub memory_aid: String,
    pub components: Vec<CharacterComponent>,
}

/// One movable tile at a granularity, with its pinyin when known.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct SentenceTile {
    pub text: String,
    pub pinyin: Option<String>,
}

/// One granularity of a sentence: movable tiles in canonical order and the
/// fixed punctuation gaps before, between and after them.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct SentenceLevel {
    pub tiles: Vec<SentenceTile>,
    pub gaps: Vec<String>,
}

/// The three granularities available for one sentence. Legacy rows only have
/// the coarse level.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct SentenceLevels {
    pub coarse: SentenceLevel,
    pub medium: Option<SentenceLevel>,
    pub fine: Option<SentenceLevel>,
}

/// One generated sentence and its shuffle tiles.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ExerciseSentence {
    pub word_id: String,
    pub sentence: String,
    pub translation: String,
    pub levels: SentenceLevels,
}

/// One target word's whole exercise page.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ExerciseBundle {
    pub word_id: String,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    pub complex: Vec<ComplexWord>,
    pub characters: Vec<ExerciseCharacter>,
    pub sentence: Option<ExerciseSentence>,
}

/// A set and its exercise pages.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct ExerciseSetView {
    #[serde(flatten)]
    pub set: ExerciseSet,
    pub exercises: Vec<ExerciseBundle>,
}
