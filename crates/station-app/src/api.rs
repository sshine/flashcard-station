//! The API client: what the server's JSON looks like on this side, and the
//! two ways of talking to it — a plain request, and the paste, which streams.
//!
//! Everything here is hand-rolled over web-sys: the wasm ecosystem's fetch
//! wrappers change shape more often than fetch itself does.

use serde::de::DeserializeOwned;
use wasm_bindgen::{JsCast, prelude::*};
use wasm_bindgen_futures::JsFuture;

/// One project, as the picker and the paste screen list them.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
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

/// What the archive counts, as the ingest report quotes them.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize)]
pub struct IngestCounts {
    pub sentences: u64,
    pub occurrences: u64,
    pub distinct_words: u64,
    pub new_words: u64,
}

/// What one paste did, as the chat screen tells it.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
pub struct IngestReport {
    pub counts: IngestCounts,
    pub enriched: u64,
    pub stats: Stats,
    pub note: String,
}

/// One phase passing in the stream, in the pipeline's own words.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum PhaseEvent {
    Slicing,
    Indexed { counts: IngestCounts },
    Enriched { looked_up: u64 },
    Done { report: IngestReport },
}

/// What the stream sends: a phase, or the failure that stopped it — untagged,
/// because that is how the server writes them onto one wire.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(untagged)]
pub enum StreamItem {
    Phase(PhaseEvent),
    Failed { message: String },
}

/// A `GET`, answered as one value.
pub async fn get<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let window = window()?;
    let response = JsFuture::from(window.fetch_with_str(path))
        .await
        .map_err(js_error)?;
    let response: web_sys::Response = response.dyn_into().map_err(js_error)?;
    if !response.ok() {
        return Err(status_message(&response));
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
        return Err(status_message(&response));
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
        return Err(status_message(&response));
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
        return Err(status_message(&response));
    }
    Ok(())
}

/// A `POST` whose answer is a stream of events, each handed to `on_event`
/// as it arrives.
///
/// The server sends SSE, but `EventSource` cannot POST, so this reads the
/// response body by hand and splits the frames — the same bytes, a braver
/// reader.
pub async fn post_streaming<F>(path: &str, body: &str, on_event: F) -> Result<(), String>
where
    F: Fn(StreamItem),
{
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
        return Err(status_message(&response));
    }

    let body = response
        .body()
        .ok_or_else(|| "no body to read".to_owned())?;
    let reader = body.get_reader();
    let reader = reader
        .dyn_into::<web_sys::ReadableStreamDefaultReader>()
        .map_err(|reader| js_error(reader.into()))?;
    let decoder = web_sys::TextDecoder::new().map_err(js_error)?;

    let mut buffer = String::new();
    loop {
        let chunk = match JsFuture::from(reader.read()).await {
            Ok(chunk) => chunk,
            Err(err) => return Err(js_error(err)),
        };
        let done = js_sys::Reflect::get(&chunk, &JsValue::from_str("done"))
            .map(|value| value.as_bool().unwrap_or_default())
            .map_err(js_error)?;
        if done {
            break;
        }
        let value = js_sys::Reflect::get(&chunk, &JsValue::from_str("value"))
            .map_err(js_error)?
            .dyn_into::<js_sys::Uint8Array>()
            .map_err(js_error)?;
        let decoded = decoder
            .decode_with_u8_array(&value.to_vec())
            .map_err(js_error)?;
        buffer.push_str(&decoded);

        // Frames are blank-line separated; each carries one `data:` line.
        while let Some(position) = buffer.find("\n\n") {
            let frame = buffer[..position].to_owned();
            buffer = buffer[position + 2..].to_owned();
            for line in frame.lines() {
                if let Some(Ok(item)) = line
                    .strip_prefix("data:")
                    .map(serde_json::from_str::<StreamItem>)
                {
                    on_event(item);
                }
            }
        }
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
fn status_message(response: &web_sys::Response) -> String {
    if response.status() == 401 {
        "the session has expired; reload to log in again".to_owned()
    } else {
        format!("the server answered {}", response.status())
    }
}

fn js_error(value: JsValue) -> String {
    value
        .as_string()
        .unwrap_or_else(|| "a browser call failed".to_owned())
}
