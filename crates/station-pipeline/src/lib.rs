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

mod slicing;

use std::collections::VecDeque;

use chrono::Utc;
use serde::Deserialize;
use tokio::sync::mpsc;
use uuid::Uuid;

use rig_core::completion::{AssistantContent, CompletionRequest};
use rig_core::driver::Model;
use rig_core::providers::openai::wire::Chat;
use rig_core::providers::opencode;

use slicing::SliceMerge;
use station_store::{
    IngestCounts, SlicedDump, TrainingStats, index_dump, stats, update_word_dictionary,
    words_without_dictionary,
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

/// How many output tokens one gateway answer may take unless the deployment
/// says otherwise.
///
/// This is the model's own ceiling on OpenCode Go, not a gateway constant:
/// `deepseek-v4.1-flash` allows 384,000 output tokens. It moves with the
/// model, so a deployment that switches models sets the chart's
/// `llm.maxTokens` to the new model's limit. Without an explicit cap the
/// gateway applies 8,192, which a paste of a few thousand characters
/// overruns: the JSON ends mid-string and no longer parses.
pub const DEFAULT_LLM_MAX_TOKENS: u64 = 384_000;

/// The gateway, as the pipeline sees it: one model, reached through
/// OpenCode Go.
#[derive(Clone)]
pub struct Llm {
    model: Model<Chat>,
    max_tokens: u64,
}

impl Llm {
    /// From `OPENCODE_API_KEY` (and `OPENCODE_GO_BASE_URL`, when it is not
    /// the public gateway), answering as `model` with at most `max_tokens`
    /// of output.
    ///
    /// The cap is the caller's, not rig's: without it the gateway applies a
    /// small default (8,192 on OpenCode Go), and a paste whose JSON runs
    /// longer is cut off mid-string rather than answered.
    pub fn from_env(model: &str, max_tokens: u64) -> Result<Self, PipelineError> {
        Ok(Llm {
            model: opencode::go_from_env()?.chat(model),
            max_tokens,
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
            .max_tokens(self.max_tokens)
            .additional_params(serde_json::json!({ "reasoning_effort": "none" }));
        // The gateway routes a conversation's turns together by this key; one
        // fresh key per call is one conversation per question.
        request.options.cache_key = Some(Uuid::new_v4().to_string());
        let response = self.model.call(request).await?;
        let finish = response.finish_reason();
        tracing::debug!(
            ?finish,
            usage = ?response.usage,
            max_tokens = self.max_tokens,
            "the gateway answered"
        );
        if matches!(finish, Some(rig_core::completion::FinishReason::Length)) {
            tracing::warn!(
                max_tokens = self.max_tokens,
                output_tokens = response.usage.output_tokens,
                "the model's reply hit the output-token cap and is truncated"
            );
        }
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

    #[error(
        "the model's reply was not the JSON asked for ({reason}); \
         it starts {head:?} and ends {tail:?}"
    )]
    Unparseable {
        /// The JSON parser's own objection, which says whether the reply was
        /// truncated (`EOF while parsing`) or malformed.
        reason: String,
        /// The first 200 characters, where the prompt and shape usually show.
        head: String,
        /// The last 200 characters, which is where a reply that ran out of
        /// output budget stops mid-string.
        tail: String,
    },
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

/// How many repair rounds one chunk gets before the pipeline gives up.
///
/// A repair re-asks only for the input the recovered sentences did not cover,
/// so every round is strictly shorter; this bounds a model that keeps
/// truncating at the same place instead of letting the loop run forever.
const SLICE_REPAIR_ATTEMPTS: usize = 8;

/// The future one slice question returns, boxed so the chunk loop can take an
/// asker without a new trait.
type AskFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, PipelineError>> + Send + 'a>>;

/// The universal prompt's first half: classify, and if there is Chinese,
/// segment it into sentences and cut each into its words.
///
/// The paste is split into pieces sized by the measured growth of the reply
/// (see the `slicing` module), each piece is asked for on its own, and the
/// replies are merged: identical sentences are kept once, so a repeated line
/// is not indexed or dictionary-looked-up twice. A reply that still runs out
/// of output keeps its complete sentences and re-asks for the uncovered tail.
pub async fn slice_and_dice(llm: &Llm, text: &str) -> Result<SliceOutcome, PipelineError> {
    let llm = llm.clone();
    slice_with(text, move |chunk| {
        let llm = llm.clone();
        Box::pin(async move { llm.ask(prompts::SLICE_AND_DICE, chunk).await })
    })
    .await
}

/// The same loop with the question abstracted, so tests can script the
/// gateway's answers without a network or a database.
async fn slice_with<F>(text: &str, ask: F) -> Result<SliceOutcome, PipelineError>
where
    F: for<'a> Fn(&'a str) -> AskFuture<'a>,
{
    let mut merge = SliceMerge::default();
    let mut pending: VecDeque<(String, usize)> = slicing::chunks(text)
        .into_iter()
        .map(|chunk| (chunk.to_owned(), 0))
        .collect();

    while let Some((chunk, repairs)) = pending.pop_front() {
        // A piece with no Han characters has nothing to index. Asking the
        // model about it only invites the answer `contains_chinese: false`,
        // which the repair path below would read as a reply that lost its
        // sentences: it would halve the piece and ask again until it gave up.
        // That made every English-only paste — and every transcript with a
        // long English stretch — fail instead of reporting no Chinese.
        if !slicing::contains_han(&chunk) {
            continue;
        }

        let reply = ask(&chunk).await?;

        let parsed = match slicing::parse_or_repair(&reply) {
            Ok(Some(parsed)) => parsed,
            Ok(None) => {
                // Nothing complete was in the reply, so there is no prefix to
                // trust; halve the chunk and ask again.
                let pieces = halves(&chunk);
                if repairs >= SLICE_REPAIR_ATTEMPTS || pieces.len() < 2 {
                    return Err(truncated_error(
                        &reply,
                        "EOF while parsing, and no complete sentence object survived",
                    ));
                }
                for piece in pieces.into_iter().rev() {
                    pending.push_front((piece, repairs + 1));
                }
                continue;
            }
            Err(err) => return Err(err),
        };

        let resume = slicing::resume_offset(&chunk, &parsed.sentences);
        let recovered_sentences = parsed.sentences.len();
        let recovered_words: usize = parsed.sentences.iter().map(|s| s.words.len()).sum();
        let tail = &chunk[resume..];

        if tail.trim().is_empty() {
            merge.add(parsed);
            continue;
        }
        if resume == 0 {
            // The recovered sentences were not found in the input, so there is
            // no safe place to resume from. Retry the chunk in smaller pieces
            // rather than re-asking the same text forever.
            let pieces = halves(&chunk);
            if repairs >= SLICE_REPAIR_ATTEMPTS || pieces.len() < 2 {
                return Err(truncated_error(
                    &reply,
                    "the recovered sentences did not match the chunk",
                ));
            }
            for piece in pieces.into_iter().rev() {
                pending.push_front((piece, repairs + 1));
            }
            continue;
        }
        if repairs >= SLICE_REPAIR_ATTEMPTS {
            return Err(truncated_error(
                &reply,
                "the model kept truncating; the remainder still needs asking",
            ));
        }

        tracing::warn!(
            recovered_sentences,
            recovered_words,
            resumed_chars = tail.chars().count(),
            resumed_lines = tail.lines().count(),
            "the model's reply was truncated; kept its complete sentences and will re-ask for the remainder"
        );
        merge.add(parsed);
        pending.push_front((tail.to_owned(), repairs + 1));
    }

    Ok(merge.finish())
}

/// The error a repair path reports when it cannot finish the job.
fn truncated_error(reply: &str, reason: &str) -> PipelineError {
    PipelineError::Unparseable {
        reason: reason.to_owned(),
        head: reply.chars().take(200).collect(),
        tail: reply
            .chars()
            .rev()
            .take(200)
            .collect::<String>()
            .chars()
            .rev()
            .collect(),
    }
}

/// Halves a chunk for a retry, on line boundaries where [`slicing::chunks_with`]
/// can find them. An input too short to split returns no pieces.
fn halves(chunk: &str) -> Vec<String> {
    let half = chunk.chars().count() / 2;
    if half == 0 {
        return Vec::new();
    }
    slicing::chunks_with(chunk, half)
        .into_iter()
        .map(str::to_owned)
        .collect()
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
            let Some(entry) = entry_for(&entries, &word.hanzi) else {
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

/// One dictionary lookup's reply entry.
#[derive(Debug, Deserialize)]
struct DictEntry {
    hanzi: String,
    pinyin: String,
    gloss: String,
    char_class: String,
    hsk_level: Option<u8>,
}

/// The reply entry for a requested word.
///
/// An exact echo wins. Otherwise the entry whose simplified form matches the
/// word's is used, which is how a traditional word still gets its pinyin when
/// the model answers in simplified characters (or the other way around). Two
/// entries that fold to the same key are ambiguous and match neither: giving a
/// word the other word's gloss is worse than leaving it for the next batch.
fn entry_for<'a>(entries: &'a [DictEntry], word: &str) -> Option<&'a DictEntry> {
    if let Some(exact) = entries.iter().find(|entry| entry.hanzi == word) {
        return Some(exact);
    }
    let key = station_store::lookup_key(word);
    let mut folded = entries
        .iter()
        .filter(|entry| station_store::lookup_key(&entry.hanzi) == key);
    let only = folded.next()?;
    if folded.next().is_some() {
        None
    } else {
        Some(only)
    }
}

/// Strips the one thing models reliably do wrong: wrapping the object in a
/// Markdown code fence. A truncated reply has no closing fence, so one is
/// optional.
pub(crate) fn without_fence(reply: &str) -> &str {
    reply
        .strip_prefix("```json")
        .or_else(|| reply.strip_prefix("```"))
        .map(|body| body.strip_suffix("```").unwrap_or(body))
        .unwrap_or(reply)
}

/// Parses a model reply as JSON, forgiving a Markdown code fence.
fn parse_json<T: serde::de::DeserializeOwned>(reply: &str) -> Result<T, PipelineError> {
    let trimmed = reply.trim();
    serde_json::from_str(without_fence(trimmed)).map_err(|err| PipelineError::Unparseable {
        reason: err.to_string(),
        head: trimmed.chars().take(200).collect(),
        tail: trimmed
            .chars()
            .rev()
            .take(200)
            .collect::<String>()
            .chars()
            .rev()
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use crate::slicing::SlicedReply;

    #[test]
    fn a_fenced_reply_still_parses() {
        let parsed: SlicedReply =
            parse_json(r#"```json {"contains_chinese": false, "sentences": []} ```"#)
                .expect("fence stripped");
        assert!(!parsed.contains_chinese);
    }

    #[test]
    fn a_reply_that_is_not_json_names_the_reason_and_both_ends() {
        let err = parse_json::<SlicedReply>("很高兴认识你！").expect_err("not JSON");
        let PipelineError::Unparseable { reason, head, tail } = err else {
            panic!("wrong error: {err:?}");
        };
        assert!(reason.contains("expected value"), "{reason}");
        assert_eq!(head, "很高兴认识你！");
        assert_eq!(tail, "很高兴认识你！");
    }

    #[test]
    fn a_truncated_reply_says_where_it_stopped() {
        // The shape that exposed an 8,192-token default: a JSON string that
        // ends mid-sentence, with the parser's EOF as the only clue.
        let mut reply = String::from(
            r#"{"contains_chinese": true, "sentences": [{"text": "你的表裡有文明", "words": ["你", "的", "表", "裡", "有", "文明"]}, {"text": "意思有點接近", "words": ["#,
        );
        reply.push('"');
        let err = parse_json::<SlicedReply>(&reply).expect_err("truncated JSON");
        let PipelineError::Unparseable { reason, tail, .. } = err else {
            panic!("wrong error: {err:?}");
        };
        assert!(reason.contains("EOF"), "{reason}");
        assert!(tail.ends_with("\"words\": [\""), "{tail:?}");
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

    /// The incident this pins: a transcript that starts with a long English
    /// stretch used to fail the whole ingest. The first chunk had no Chinese,
    /// the model answered `contains_chinese: false`, and the repair path read
    /// that as a truncated reply with no recovered sentences: it halved the
    /// chunk and re-asked until it reported "the recovered sentences did not
    /// match the chunk". A chunk with no Han characters needs no question.
    #[tokio::test]
    async fn an_english_paste_is_not_chinese_without_asking_the_model() {
        let asked = std::cell::Cell::new(0);
        let outcome = slice_with("Hello, world. This is an English sentence.", |_| {
            asked.set(asked.get() + 1);
            Box::pin(async { Ok(r#"{"contains_chinese": false, "sentences": []}"#.to_owned()) })
        })
        .await
        .expect("a non-Chinese paste is a normal outcome");
        assert!(matches!(outcome, SliceOutcome::NotChinese));
        assert_eq!(
            asked.get(),
            0,
            "no question about text without Han characters"
        );
    }

    #[tokio::test]
    async fn a_traditional_reply_is_merged_with_its_original_characters() {
        let traditional = r#"{"contains_chinese": true, "sentences": [
            {"text": "這個學生說他學習中國的語言和詞彙。",
             "words": ["這個", "學生", "說", "他", "學習", "中國", "的", "語言", "和", "詞彙"]}
        ]}"#;
        let outcome = slice_with(
            "這個學生說他學習中國的語言和詞彙。",
            |_| Box::pin(async move { Ok(traditional.to_owned()) }),
        )
        .await
        .expect("a traditional paste slices");
        let SliceOutcome::Chinese(dump) = outcome else {
            panic!("Chinese expected");
        };
        assert_eq!(dump.sentences.len(), 1);
        assert_eq!(dump.sentences[0].text, "這個學生說他學習中國的語言和詞彙。");
        assert_eq!(
            dump.sentences[0].words,
            [
                "這個", "學生", "說", "他", "學習", "中國", "的", "語言", "和", "詞彙"
            ]
        );
    }

    #[tokio::test]
    async fn an_english_only_chunk_inside_a_mixed_paste_is_skipped() {
        // Two chunks: the first is long English-only text, the second is
        // Chinese. Only the Chinese chunk is asked about.
        let english = "word ".repeat(600);
        let text = format!("{english}\n這個學生說他學習中國的語言。");
        let asked = std::cell::Cell::new(0);
        let outcome = slice_with(&text, |chunk| {
            asked.set(asked.get() + 1);
            assert!(chunk.contains('學'), "only the Chinese chunk is asked");
            Box::pin(async {
                Ok(r#"{"contains_chinese": true, "sentences": [
                        {"text": "這個學生說他學習中國的語言。",
                         "words": ["這個", "學生", "說", "他", "學習", "中國", "的", "語言"]}
                    ]}"#
                .to_owned())
            })
        })
        .await
        .expect("the mixed paste slices");
        let SliceOutcome::Chinese(dump) = outcome else {
            panic!("Chinese expected");
        };
        assert_eq!(dump.sentences.len(), 1);
        assert_eq!(asked.get(), 1);
    }

    /// The enrichment incident: the dictionary was asked for traditional
    /// words and answered in simplified ones. Exact matching found nothing,
    /// so the batch updated zero rows and the pipeline stopped with every
    /// word still blank. Folding the lookup key makes the answer usable.
    #[test]
    fn a_simplified_dictionary_reply_enriches_a_traditional_word() {
        let entries: Vec<DictEntry> = parse_json(
            r#"[{"hanzi":"词汇","pinyin":"cíhuì","gloss":"vocabulary","char_class":"noun","hsk_level":5}]"#,
        )
        .expect("one entry");
        let entry = entry_for(&entries, "詞彙").expect("the folded form matches");
        assert_eq!(entry.pinyin, "cíhuì");
        assert_eq!(entry.gloss, "vocabulary");
    }

    #[test]
    fn an_exact_echo_wins_over_a_folded_one() {
        let entries: Vec<DictEntry> = parse_json(
            r#"[{"hanzi":"词汇","pinyin":"a","gloss":"a","char_class":"noun","hsk_level":1},
                {"hanzi":"詞彙","pinyin":"b","gloss":"b","char_class":"noun","hsk_level":1}]"#,
        )
        .expect("two entries");
        assert_eq!(entry_for(&entries, "詞彙").expect("exact").pinyin, "b");
    }

    #[test]
    fn an_ambiguous_fold_matches_neither_word() {
        // 發 and 髮 both fold to 发; a reply that contains both cannot say
        // which one the requested 发 was.
        let entries: Vec<DictEntry> = parse_json(
            r#"[{"hanzi":"發","pinyin":"fā","gloss":"to send","char_class":"verb","hsk_level":1},
                {"hanzi":"髮","pinyin":"fà","gloss":"hair","char_class":"noun","hsk_level":1}]"#,
        )
        .expect("two entries");
        assert!(entry_for(&entries, "发").is_none());
    }
}
