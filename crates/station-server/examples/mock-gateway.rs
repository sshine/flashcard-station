//! A stand-in for the OpenCode Go gateway, for the e2e suite.
//!
//! It answers the two prompts the pipeline sends — the slice and the
//! dictionary — with valid JSON after an optional delay, so browser tests can
//! watch progress, navigate away and cancel without an LLM or a key.
//!
//! `cargo run -p station-server --example mock-gateway`, with `MOCK_BIND`
//! (default 127.0.0.1:8090) and `MOCK_DELAY_MS` (default 0). Point the app at
//! it with `OPENCODE_GO_BASE_URL=http://127.0.0.1:8090`.

use std::collections::BTreeSet;
use std::time::Duration;

use axum::{Json, Router, extract::State, routing::post};
use serde_json::{Value, json};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bind = std::env::var("MOCK_BIND").unwrap_or_else(|_| "127.0.0.1:8090".to_owned());
    let delay = std::env::var("MOCK_DELAY_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0u64);
    let app = Router::new()
        .route("/{*path}", post(reply))
        .with_state(delay);
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    println!("mock gateway on {bind} (delay {delay} ms)");
    axum::serve(listener, app).await?;
    Ok(())
}

/// One message's text: rig sends the system prompt as an array of content
/// parts, and the user prompt as a plain string.
fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

/// One chat completion, in the gateway's OpenAI-compatible shape.
async fn reply(State(delay): State<u64>, Json(body): Json<Value>) -> Json<Value> {
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let system = text(
        messages
            .first()
            .map(|message| &message["content"])
            .unwrap_or(&Value::Null),
    );
    let user = messages
        .iter()
        .rev()
        .find(|message| message["role"] == "user")
        .map(|message| text(&message["content"]))
        .unwrap_or_default();
    let user = user.as_str();

    let content = if system.contains("lexical analyzer") {
        // One sentence — the paste itself — and its characters as words.
        // Every word is a substring of the sentence, which the archive now
        // enforces; punctuation is left out the way the prompt asks.
        let mut words: BTreeSet<String> = user
            .chars()
            .filter(|character| character.is_alphanumeric())
            .map(|character| character.to_string())
            .collect();
        // A couple of compounds, so the browser suite has a multi-character
        // target and a helper that shares a character with it. The default
        // one-word-per-character slice has no such pair.
        for compound in ["牙膏", "牙刷"] {
            if user.contains(compound) {
                words.insert(compound.to_owned());
            }
        }
        json!({
            "contains_chinese": true,
            "sentences": [{ "text": user, "words": words }],
        })
        .to_string()
    } else if system.contains("You are the dictionary") {
        let entries: Vec<Value> = user
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|word| {
                json!({
                    "hanzi": word.trim(),
                    "pinyin": "mó",
                    "gloss": "mock entry",
                    "char_class": "noun",
                    "hsk_level": 1,
                })
            })
            .collect();
        Value::Array(entries).to_string()
    } else if system.contains("word-complex organizer") {
        // The target is the first line's word. A couple of compounds that
        // really share a character, so the freezes see a useful complex.
        let target = user
            .lines()
            .next()
            .unwrap_or("")
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_owned();
        let candidates: Vec<(String, &str, &str)> = match target.as_str() {
            "牙膏" => vec![
                (
                    "牙刷".to_owned(),
                    "shared-character",
                    "both are dental care",
                ),
                ("牙齿".to_owned(), "shared-character", "same 牙"),
                ("牙医".to_owned(), "shared-character", "same 牙"),
            ],
            "牙刷" => vec![
                (
                    "牙膏".to_owned(),
                    "shared-character",
                    "both are dental care",
                ),
                ("牙齿".to_owned(), "shared-character", "same 牙"),
                ("牙医".to_owned(), "shared-character", "same 牙"),
            ],
            other if !other.is_empty() => vec![
                // A synthetic but valid shared-character compound.
                (
                    format!("{other}子"),
                    "shared-character",
                    "contains the target character",
                ),
            ],
            _ => Vec::new(),
        };
        let candidates: Vec<Value> = candidates
            .into_iter()
            .map(|(hanzi, relation, reason)| {
                json!({ "hanzi": hanzi, "relation": relation, "reason": reason })
            })
            .collect();
        if target.is_empty() {
            "[]".to_owned()
        } else {
            Value::Array(candidates).to_string()
        }
    } else if system.contains("character breakdown writer") {
        let word = user
            .lines()
            .find_map(|line| line.strip_prefix("Word: "))
            .and_then(|line| line.split_whitespace().next())
            .unwrap_or("牙膏");
        let entries: Vec<Value> = word
            .chars()
            .filter(|ch| ('\u{4e00}'..='\u{9fff}').contains(ch))
            .map(|ch| {
                json!({
                    "character": ch.to_string(),
                    "memory_aid": format!("{ch} is one piece of {word}."),
                })
            })
            .collect();
        Value::Array(entries).to_string()
    } else if system.contains("sentence writer") {
        let target = user
            .lines()
            .find_map(|line| line.strip_prefix("Target word: "))
            .map(str::trim)
            .unwrap_or("牙膏")
            .to_owned();
        let sentence = format!("我今天买了{target}。");
        let target_pinyin = match target.as_str() {
            "牙膏" => "yágāo",
            "牙刷" => "yáshuā",
            _ => "mó",
        };
        // Three deterministic granularities: phrases, compound groups, and
        // single words. Punctuation is never in any of them; the screen keeps
        // the trailing 。 fixed.
        let words = vec![
            json!({ "hanzi": "我", "pinyin": "wǒ" }),
            json!({ "hanzi": "今天", "pinyin": "jīntiān" }),
            json!({ "hanzi": "买", "pinyin": "mǎi" }),
            json!({ "hanzi": "了", "pinyin": "le" }),
            json!({ "hanzi": target, "pinyin": target_pinyin }),
        ];
        let coarse = vec!["我", "今天买了", target.as_str()];
        let medium = vec!["我", "今天", "买了", target.as_str()];
        json!({
            "sentence": sentence,
            "translation": format!("I bought {target} today."),
            "words": words,
            "coarse": coarse,
            "medium": medium,
        })
        .to_string()
    } else if system.contains("difficulty detector") {
        // One word the dialogue really contains — the first Han character —
        // and one the model invented, so the pipeline's validation has
        // something to drop.
        let hanzi = user
            .chars()
            .find(|character| ('\u{4e00}'..='\u{9fff}').contains(character))
            .map(|character| character.to_string())
            .unwrap_or_else(|| "我".to_owned());
        Value::Array(vec![
            json!({
                "hanzi": hanzi,
                "signal": "repeated",
                "evidence": format!("{hanzi}{hanzi}"),
                "confidence": 0.8,
            }),
            json!({
                "hanzi": "不存在的词",
                "signal": "repeated",
                "evidence": "invented",
                "confidence": 0.9,
            }),
        ])
        .to_string()
    } else {
        "ok".to_owned()
    };

    Json(json!({
        "id": "mock",
        "choices": [{
            "index": 0,
            "message": { "role": "assistant", "content": content },
            "finish_reason": "stop",
        }],
        "usage": { "prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0 },
    }))
}
