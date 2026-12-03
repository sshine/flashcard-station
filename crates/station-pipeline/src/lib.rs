//! The paste pipeline: slice-and-dice, indexing, enrichment.
//!
//! One pasted chunk travels through here in phases, each announced on a
//! channel as it starts and finishes, which is what the chat screen streams:
//!
//! 1. **Slice-and-dice** — the universal prompt. Whatever was pasted is
//!    classified; Chinese text is segmented into sentences and its words cut
//!    out as lexemes, metadata (subtitle numbering, timestamps) ignored. A
//!    paste with no Chinese ends the pipeline here.
//! 2. **Indexing** — the sliced dump lands in the database under a project:
//!    sentences as lines, words into the dictionary, occurrences linking each
//!    word back to the sentence, dump and project it came from.
//! 3. **Enrichment** — every word the dictionary holds without pinyin gets
//!    looked up in batches: pinyin, a short gloss, its character class and
//!    HSK level. Only the missing ones, which is what keeps a shared
//!    dictionary from paying twice for the same word.
//!
//! The phases are plain structured prompts today rather than a tool-calling
//! loop: each has one job and one JSON shape. When the loop earns its
//! keep — a phase that wants to retry, re-ask or consult another tool — this
//! is the crate it grows in, on the same [`Llm`] handle.
//!
//! The LLM is reached through the OpenCode Go gateway, which routes one
//! conversation's turns together by the `x-opencode-session` header; each
//! call here sets that key, so a batch and its follow-up share a cache.

pub mod prompts;

use std::collections::HashSet;

use chrono::Utc;
use serde::Deserialize;
use tokio::sync::mpsc;
use uuid::Uuid;

use rig_core::completion::{AssistantContent, CompletionRequest};
use rig_core::driver::Model;
use rig_core::providers::openai::wire::Chat;
use rig_core::providers::opencode;

use station_store::{
    IngestCounts, SlicedDump, SlicedSentence, TrainingStats, index_dump, stats,
    update_word_dictionary, words_without_dictionary,
};

/// The largest paste the pipeline will take in one piece.
///
/// A two-hour film's subtitles are well inside this; anything larger is
/// better fed in parts, which is also how a project for one movie is meant to
/// be filled — a few pastes, one dictionary.
pub const MAX_PASTE_CHARS: usize = 300_000;

/// How many missing words one enrichment prompt looks up at once.
pub const ENRICH_BATCH: usize = 50;

/// How many lookups one ingest will pay for, however much is missing.
///
/// The queue keeps its place — the next ingest picks up where this one
/// stopped, so a big dump does not have to finish in one sitting.
pub const ENRICH_CAP_PER_INGEST: u64 = 500;

/// The gateway, as the pipeline sees it: one model, reached through
/// OpenCode Go.
#[derive(Clone)]
pub struct Llm {
    model: Model<Chat>,
}

impl Llm {
    /// From `OPENCODE_API_KEY` (and `OPENCODE_GO_BASE_URL`, when it is not
    /// the public gateway), answering as `model`.
    pub fn from_env(model: &str) -> Result<Self, PipelineError> {
        Ok(Llm {
            model: opencode::go_from_env()?.chat(model),
        })
    }

    /// One question, one answer: a system prompt, a user prompt, and the
    /// reply's text. Structured output is the caller's prompt discipline.
    /// Public because the live gateway test asks one question of the exact
    /// model the chart deploys, which is the one check no offline suite can
    /// make.
    ///
    /// No deliberation: both calls are mechanical extraction (segment this
    /// text, look up these words), and the deployed model will otherwise sit
    /// on ~11k reasoning tokens for a dictionary batch — measured at 113s
    /// with reasoning against 8s without it.
    pub async fn ask(&self, system: &str, user: &str) -> Result<String, PipelineError> {
        let mut request = CompletionRequest::new(user)
            .preamble(system)
            .temperature(0.0)
            .additional_params(serde_json::json!({ "reasoning_effort": "none" }));
        // The gateway routes a conversation's turns together by this key; one
        // fresh key per call is one conversation per question.
        request.options.cache_key = Some(Uuid::new_v4().to_string());
        let response = self.model.call(request).await?;
        let text = response
            .choice
            .into_iter()
            .filter_map(|content| match content {
                AssistantContent::Text(text) => Some(text.text),
                _ => None,
            })
            .collect::<String>();
        Ok(text)
    }
}

/// What one pasted chunk did, as the chat screen tells it.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct IngestReport {
    pub project_id: Uuid,
    /// The dump the paste became, when it contained Chinese.
    pub dump_id: Option<Uuid>,
    pub counts: IngestCounts,
    /// Dictionary entries the enrichment phase looked up.
    pub enriched: u64,
    /// The project's training numbers after the ingest.
    pub stats: TrainingStats,
    /// A sentence for a paste that was not Chinese, or the summary line.
    pub note: String,
}

/// What each phase says as it passes, on the channel the server turns into
/// the stream the chat screen reads.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum PhaseEvent {
    Slicing,
    Sliced,
    Indexed { dump_id: Uuid, counts: IngestCounts },
    Enriched { looked_up: u64 },
    Done { report: IngestReport },
}

/// What can go wrong on the way through.
#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    // Boxed: rig's error is 176 bytes, and this travels in every Result.
    #[error("the LLM gateway: {0}")]
    Llm(#[from] Box<rig_core::error::ProviderError>),

    #[error("the gateway's environment (OPENCODE_API_KEY): {0}")]
    Env(#[from] rig_core::client::env::EnvError),

    #[error("the database: {0}")]
    Store(#[from] station_store::StoreError),

    #[error("the model's reply was not the JSON asked for: {excerpt}")]
    Unparseable { excerpt: String },
}

impl From<rig_core::error::ProviderError> for PipelineError {
    fn from(source: rig_core::error::ProviderError) -> Self {
        PipelineError::Llm(Box::new(source))
    }
}

/// Runs the whole pipeline for one paste, announcing phases on `progress`
/// as they finish.
///
/// `progress` is the server's channel; a dropped listener (a closed browser
/// tab) does not stop the ingest — the archive still fills.
pub async fn ingest(
    llm: &Llm,
    pool: &station_store::Pool,
    project_id: Uuid,
    text: &str,
    progress: mpsc::Sender<PhaseEvent>,
) -> Result<IngestReport, PipelineError> {
    let _ = progress.send(PhaseEvent::Slicing).await;
    let sliced = match slice_and_dice(llm, text).await? {
        SliceOutcome::Chinese(sliced) => sliced,
        SliceOutcome::NotChinese => {
            let stats = stats(pool, project_id, Utc::now()).await?;
            let report = IngestReport {
                project_id,
                dump_id: None,
                counts: IngestCounts::default(),
                enriched: 0,
                stats,
                note: "No Chinese found in the paste. \
                       Translation into Chinese is not a thing this service does yet."
                    .to_owned(),
            };
            let _ = progress
                .send(PhaseEvent::Done {
                    report: report.clone(),
                })
                .await;
            return Ok(report);
        }
    };
    let _ = progress.send(PhaseEvent::Sliced).await;

    let indexed = index_dump(pool, project_id, text, &sliced).await?;
    let _ = progress
        .send(PhaseEvent::Indexed {
            dump_id: indexed.dump_id,
            counts: indexed.counts,
        })
        .await;

    let enriched = enrich_missing(llm, pool, ENRICH_BATCH, ENRICH_CAP_PER_INGEST).await?;
    let _ = progress
        .send(PhaseEvent::Enriched {
            looked_up: enriched,
        })
        .await;

    let stats = stats(pool, project_id, Utc::now()).await?;
    let report = IngestReport {
        project_id,
        dump_id: Some(indexed.dump_id),
        counts: indexed.counts,
        enriched,
        stats,
        note: format!(
            "Indexed {} sentences, {} words ({} new); looked up {} dictionary entries.",
            indexed.counts.sentences,
            indexed.counts.distinct_words,
            indexed.counts.new_words,
            enriched
        ),
    };
    let _ = progress
        .send(PhaseEvent::Done {
            report: report.clone(),
        })
        .await;
    Ok(report)
}

/// Which way a paste went.
pub enum SliceOutcome {
    /// Chinese, segmented: sentences as lines with their lexemes.
    Chinese(SlicedDump),
    /// Nothing to slice.
    NotChinese,
}

/// The universal prompt's first half: classify, and if there is Chinese,
/// segment it into sentences and cut each into its words.
pub async fn slice_and_dice(llm: &Llm, text: &str) -> Result<SliceOutcome, PipelineError> {
    let reply = llm.ask(prompts::SLICE_AND_DICE, text).await?;
    let parsed: SlicedReply = parse_json(&reply)?;

    if !parsed.contains_chinese {
        return Ok(SliceOutcome::NotChinese);
    }

    // The same subtitle line can repeat; the archive keeps one of each.
    let mut seen: HashSet<String> = HashSet::new();
    let mut sentences = Vec::new();
    for sentence in parsed.sentences {
        if seen.insert(sentence.text.clone()) {
            sentences.push(SlicedSentence {
                text: sentence.text,
                words: sentence.words,
            });
        }
    }
    Ok(SliceOutcome::Chinese(SlicedDump { sentences }))
}

/// The enrichment phase: every word in the dictionary without pinyin, looked
/// up in batches until the cap or the backlog runs out.
///
/// A batch that parses into nothing stops the loop rather than spinning on a
/// word the model keeps failing to place; its words stay NULL and the next
/// ingest tries again.
pub async fn enrich_missing(
    llm: &Llm,
    pool: &station_store::Pool,
    batch: usize,
    cap: u64,
) -> Result<u64, PipelineError> {
    let mut total: u64 = 0;
    while total < cap {
        let missing = words_without_dictionary(pool, batch as i64).await?;
        if missing.is_empty() {
            break;
        }
        let mut lookup = String::new();
        for (i, word) in missing.iter().enumerate() {
            if i > 0 {
                lookup.push('\n');
            }
            lookup.push_str(&word.hanzi);
        }
        let reply = llm.ask(prompts::DICTIONARY, &lookup).await?;
        let entries: Vec<DictEntry> = parse_json(&reply)?;

        let mut updated = 0u64;
        for word in &missing {
            let Some(entry) = entries.iter().find(|e| e.hanzi == word.hanzi) else {
                continue;
            };
            update_word_dictionary(
                pool,
                word.id,
                &entry.pinyin,
                &entry.gloss,
                &entry.char_class,
                entry.hsk_level.map(i16::from),
            )
            .await?;
            updated += 1;
        }
        if updated == 0 {
            tracing::warn!(
                "an enrichment batch of {} produced no usable entries",
                missing.len()
            );
            break;
        }
        total += updated;
    }
    Ok(total)
}

/// The universal prompt's reply, as asked for.
#[derive(Debug, Deserialize)]
struct SlicedReply {
    contains_chinese: bool,
    #[serde(default)]
    sentences: Vec<SlicedSentenceRaw>,
}

#[derive(Debug, Deserialize)]
struct SlicedSentenceRaw {
    text: String,
    words: Vec<String>,
}

/// One dictionary lookup's reply entry.
#[derive(Debug, Deserialize)]
struct DictEntry {
    hanzi: String,
    pinyin: String,
    gloss: String,
    char_class: String,
    hsk_level: Option<u8>,
}

/// Parses a model reply as JSON, forgiving the one thing models reliably do
/// wrong: wrapping the object in a Markdown code fence.
fn parse_json<T: serde::de::DeserializeOwned>(reply: &str) -> Result<T, PipelineError> {
    let trimmed = reply.trim();
    let without_fence = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .map(|body| body.strip_suffix("```").unwrap_or(body))
        .unwrap_or(trimmed);
    serde_json::from_str(without_fence).map_err(|_| PipelineError::Unparseable {
        excerpt: trimmed.chars().take(200).collect(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn a_fenced_reply_still_parses() {
        let parsed: SlicedReply =
            parse_json(r#"```json {"contains_chinese": false, "sentences": []} ```"#)
                .expect("fence stripped");
        assert!(!parsed.contains_chinese);
    }

    #[test]
    fn a_reply_that_is_not_json_names_the_excerpt() {
        let err = parse_json::<SlicedReply>("很高兴认识你！").expect_err("not JSON");
        let PipelineError::Unparseable { excerpt } = err else {
            panic!("wrong error: {err:?}");
        };
        assert_eq!(excerpt, "很高兴认识你！");
    }

    #[test]
    fn the_dictionary_reply_arrives_as_an_array() {
        let entries: Vec<DictEntry> = parse_json(
            r#"[{"hanzi":"忙","pinyin":"máng","gloss":"busy","char_class":"adjective","hsk_level":1}]"#,
        )
        .expect("one entry");
        assert_eq!(entries[0].hanzi, "忙");
        assert_eq!(entries[0].hsk_level, Some(1));
    }
}
