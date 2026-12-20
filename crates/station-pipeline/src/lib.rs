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
//! 3. **Dialogue hints** — only for a paste marked as the learner's own
//!    conversation: ask which words show a difficulty signal, validate the
//!    answer against the dialogue's words, and store hints. Never a review,
//!    and never fatal to the ingest.
//! 4. **Enrichment** — every word the dictionary holds without pinyin gets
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

pub mod exercise;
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
    HintTarget, IngestCounts, SlicedDump, TrainingStats, WordHintDraft, cache_word, cached_word,
    dump_hint_targets, index_dump, insert_hints, stats, update_word_dictionary,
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

/// Which script the learner wants a paste normalized to.
///
/// The preference is per paste, chosen in the browser's settings and carried
/// on the ingest job. `Any` leaves the text in the script it arrived in, which
/// is the historical behaviour; either preference rewrites the words (and the
/// sentences, as a deterministic safety net) before they are indexed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Script {
    Simplified,
    Traditional,
    #[default]
    Any,
}

impl Script {
    /// The value stored in `ingest_jobs.script`.
    pub fn as_str(self) -> &'static str {
        match self {
            Script::Simplified => "simplified",
            Script::Traditional => "traditional",
            Script::Any => "any",
        }
    }

    /// The stored value, or `Any` for an unknown one (a job from before the
    /// column existed, or a database edited by hand).
    pub fn from_stored(value: &str) -> Script {
        match value {
            "simplified" => Script::Simplified,
            "traditional" => Script::Traditional,
            _ => Script::Any,
        }
    }

    /// The text in the chosen script, or the same text for `Any`.
    fn normalize(self, text: &str) -> String {
        match self {
            Script::Simplified => hanconv::t2s(text),
            Script::Traditional => hanconv::s2t(text),
            Script::Any => text.to_owned(),
        }
    }

    /// A sentence and its words in the chosen script. The prompt asks for the
    /// words already converted; this is the deterministic backstop for a
    /// model that echoes the input instead.
    fn normalize_sentence(self, sentence: &mut station_store::SlicedSentence) {
        if self == Script::Any {
            return;
        }
        sentence.text = self.normalize(&sentence.text);
        for word in &mut sentence.words {
            *word = self.normalize(word);
        }
    }
}

/// The per-paste choices that change how the pipeline reads a text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IngestOptions {
    /// The paste screen's opt-in: only then is the dialogue analysed for
    /// difficulty hints.
    pub dialogue: bool,
    /// The learner's conversion preference, carried from their settings.
    pub script: Script,
}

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
        self.ask_at(system, user, 0.0).await
    }

    /// Like [`Llm::ask`], with an explicit sampling temperature: exercise
    /// sentences ask for a fresh scene each set, so they are not pinned to a
    /// single greedy answer.
    pub async fn ask_at(
        &self,
        system: &str,
        user: &str,
        temperature: f64,
    ) -> Result<String, PipelineError> {
        let mut request = CompletionRequest::new(user)
            .preamble(system)
            .temperature(temperature)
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
    /// Difficulty hints the opt-in dialogue analysis stored. Zero for an
    /// ordinary paste, for a dialogue with no suspicion, and for an analysis
    /// that failed — the ingest itself still succeeds.
    pub hints: u64,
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
/// `options.dialogue` is the paste screen's opt-in: only then does the
/// pipeline ask for difficulty hints, and only after the archive phase has
/// given the dialogue's words rows to attach them to. `options.script` is the
/// learner's conversion preference for the sliced words.
///
/// `progress` is the server's channel; a dropped listener (a closed browser
/// tab) does not stop the ingest — the archive still fills.
pub async fn ingest(
    llm: &Llm,
    pool: &station_store::Pool,
    owner_id: Uuid,
    project_id: Uuid,
    text: &str,
    options: IngestOptions,
    progress: mpsc::Sender<PhaseEvent>,
) -> Result<IngestReport, PipelineError> {
    let llm = llm.clone();
    let ask = move |system: &str, user: &str| boxed_ask(&llm, system, user);
    ingest_with(pool, owner_id, project_id, text, options, progress, ask).await
}

/// One gateway question as the pipeline's boxed future, so the phase loops
/// can take it through a plain `Fn` bound.
fn boxed_ask(llm: &Llm, system: &str, user: &str) -> AskFuture {
    let llm = llm.clone();
    let system = system.to_owned();
    let user = user.to_owned();
    Box::pin(async move { llm.ask(&system, &user).await })
}

/// The pipeline with the gateway abstracted.
///
/// Every phase that asks a question goes through `ask`, which is what lets a
/// test script the answers — including a failure, which the dialogue phase
/// must survive — without a network.
async fn ingest_with<F>(
    pool: &station_store::Pool,
    owner_id: Uuid,
    project_id: Uuid,
    text: &str,
    options: IngestOptions,
    progress: mpsc::Sender<PhaseEvent>,
    ask: F,
) -> Result<IngestReport, PipelineError>
where
    F: Fn(&str, &str) -> AskFuture,
{
    let _ = progress.send(PhaseEvent::Slicing).await;
    let slice_prompt = prompts::slice_and_dice(options.script);
    let sliced = match slice_with(text, options.script, |chunk| ask(&slice_prompt, chunk)).await? {
        SliceOutcome::Chinese(sliced) => sliced,
        SliceOutcome::NotChinese => {
            let stats = stats(pool, owner_id, project_id, Utc::now()).await?;
            let report = IngestReport {
                project_id,
                dump_id: None,
                counts: IngestCounts::default(),
                enriched: 0,
                hints: 0,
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

    let indexed = index_dump(pool, owner_id, project_id, text, &sliced, options.dialogue).await?;
    let _ = progress
        .send(PhaseEvent::Indexed {
            dump_id: indexed.dump_id,
            counts: indexed.counts,
        })
        .await;

    // A hint is a convenience, never the reason the paste exists. The
    // analysis runs after indexing, so the words it names have rows, and a
    // failure anywhere inside it — gateway, parse, database — is logged and
    // swallowed: the ingest has already succeeded.
    let hints = if options.dialogue {
        match analyse_dialogue(&ask, pool, owner_id, project_id, indexed.dump_id, &sliced).await {
            Ok(hints) => hints,
            Err(err) => {
                tracing::warn!(%err, "the dialogue analysis failed; the ingest continues without hints");
                0
            }
        }
    } else {
        0
    };

    let enriched = enrich_with(
        pool,
        owner_id,
        ENRICH_BATCH,
        ENRICH_CAP_PER_INGEST,
        |lookup| ask(prompts::DICTIONARY, lookup),
    )
    .await?;
    let _ = progress
        .send(PhaseEvent::Enriched {
            looked_up: enriched,
        })
        .await;

    let stats = stats(pool, owner_id, project_id, Utc::now()).await?;
    let mut note = format!(
        "Indexed {} sentences, {} words ({} new); looked up {} dictionary entries.",
        indexed.counts.sentences, indexed.counts.distinct_words, indexed.counts.new_words, enriched
    );
    if options.dialogue {
        let word = if hints == 1 { "word" } else { "words" };
        note.push_str(&format!(
            " The dialogue analysis suspected {hints} difficult {word}."
        ));
    }
    let report = IngestReport {
        project_id,
        dump_id: Some(indexed.dump_id),
        counts: indexed.counts,
        enriched,
        hints,
        stats,
        note,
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

/// The future one gateway question returns, boxed so the phase loops can take
/// an asker without a new trait. The future owns its prompt text: the real
/// asker copies the user message into it, which is what lets the same `Fn`
/// serve every phase and every test.
type AskFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, PipelineError>> + Send>>;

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
    let prompt = prompts::slice_and_dice(Script::Any);
    slice_with(text, Script::Any, move |chunk| {
        boxed_ask(&llm, &prompt, chunk)
    })
    .await
}

/// The same loop with the question abstracted, so tests can script the
/// gateway's answers without a network or a database.
async fn slice_with<F>(text: &str, script: Script, ask: F) -> Result<SliceOutcome, PipelineError>
where
    F: Fn(&str) -> AskFuture,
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

    let outcome = merge.finish();
    Ok(match outcome {
        SliceOutcome::Chinese(mut dump) => {
            for sentence in &mut dump.sentences {
                script.normalize_sentence(sentence);
            }
            SliceOutcome::Chinese(dump)
        }
        SliceOutcome::NotChinese => SliceOutcome::NotChinese,
    })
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

/// The enrichment phase: every word in one owner's dictionary without
/// pinyin, filled from the shared cache where it can and looked up in batches
/// otherwise, until the cap or the backlog runs out.
///
/// The cache is what keeps two users from paying for the same word: a hit
/// writes the user's row and never reaches the model, and a miss's answer is
/// written to both the user's row and the cache. The cap counts words sent to
/// the model; filling a row from the cache is free and does not spend it.
///
/// A batch that parses into nothing stops the loop rather than spinning on a
/// word the model keeps failing to place; its words stay NULL and the next
/// ingest tries again, while the cache serves whoever already has them.
pub async fn enrich_missing(
    llm: &Llm,
    pool: &station_store::Pool,
    owner_id: Uuid,
    batch: usize,
    cap: u64,
) -> Result<u64, PipelineError> {
    let llm = llm.clone();
    enrich_with(pool, owner_id, batch, cap, move |lookup| {
        boxed_ask(&llm, prompts::DICTIONARY, lookup)
    })
    .await
}

/// The enrichment loop with the question abstracted, so a test can script the
/// gateway's answers (or count that none were asked) without a network.
async fn enrich_with<F>(
    pool: &station_store::Pool,
    owner_id: Uuid,
    batch: usize,
    cap: u64,
    ask: F,
) -> Result<u64, PipelineError>
where
    F: Fn(&str) -> AskFuture,
{
    let mut filled: u64 = 0;
    let mut asked: u64 = 0;
    while asked < cap {
        let missing = words_without_dictionary(pool, owner_id, batch as i64).await?;
        if missing.is_empty() {
            break;
        }

        // Cache first: the answer, if it is there, is already paid for.
        let mut misses = Vec::new();
        let mut updated = 0u64;
        for word in &missing {
            match cached_word(pool, &word.hanzi).await? {
                Some(entry) => {
                    update_word_dictionary(
                        pool,
                        owner_id,
                        word.id,
                        &entry.pinyin,
                        &entry.gloss,
                        &entry.char_class,
                        entry.hsk_level,
                    )
                    .await?;
                    updated += 1;
                }
                None => misses.push(word),
            }
        }

        if !misses.is_empty() {
            let mut lookup = String::new();
            for (i, word) in misses.iter().enumerate() {
                if i > 0 {
                    lookup.push('\n');
                }
                lookup.push_str(&word.hanzi);
            }
            let reply = ask(&lookup).await?;
            let entries: Vec<DictEntry> = parse_json(&reply)?;
            asked += misses.len() as u64;

            for word in &misses {
                let Some(entry) = entry_for(&entries, &word.hanzi) else {
                    continue;
                };
                let hsk_level = entry.hsk_level.map(i16::from);
                // The cache is written under the word's own writing, so the
                // next harvest of this exact hanzi is an exact hit; a word in
                // the other script still finds it through the folded form.
                cache_word(
                    pool,
                    &word.hanzi,
                    &entry.pinyin,
                    &entry.gloss,
                    &entry.char_class,
                    hsk_level,
                )
                .await?;
                update_word_dictionary(
                    pool,
                    owner_id,
                    word.id,
                    &entry.pinyin,
                    &entry.gloss,
                    &entry.char_class,
                    hsk_level,
                )
                .await?;
                updated += 1;
            }
        }

        if updated == 0 {
            tracing::warn!(
                "an enrichment batch of {} produced no usable entries",
                missing.len()
            );
            break;
        }
        filled += updated;
    }
    Ok(filled)
}

/// How much of a model's evidence quote survives: a short phrase, never a
/// transcript. The prompt asks for less; this is the bound that makes an
/// over-long answer safe to store.
pub const HINT_EVIDENCE_CHARS: usize = 160;

/// The signals a hint may carry, normalized from what the model answered.
///
/// The four families the proposal names: repetition by the learner, an
/// explicit request to repeat or explain, self-correction or code-switching
/// around the word, and avoidance. An answer outside them is dropped rather
/// than stored as an unlabelled suspicion.
fn normalize_signal(raw: &str) -> Option<&'static str> {
    let signal = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    match signal.as_str() {
        "repeated" | "repeat" | "repetition" | "repeated_by_the_learner" => Some("repeated"),
        "asked_to_repeat"
        | "asked_for_repetition"
        | "asked_to_explain"
        | "asked_for_explanation"
        | "requested_explanation"
        | "explicit_request" => Some("asked_to_explain"),
        "self_correction" | "self_corrected" | "corrected_self" => Some("self_correction"),
        "code_switching" | "code_switch" | "switched_to_english" => Some("code_switching"),
        "avoided" | "avoidance" | "avoided_the_word" | "answered_around" => Some("avoided"),
        _ => None,
    }
}

/// One entry of the analysis' reply, before validation.
#[derive(Debug, Deserialize)]
struct HintEntry {
    hanzi: String,
    signal: String,
    evidence: String,
    confidence: f64,
}

/// The dialogue's lines as one prompt body, numbered so the model can quote
/// a sentence without quoting the whole paste.
fn dialogue_text(sliced: &SlicedDump) -> String {
    let mut text = String::new();
    for (index, sentence) in sliced.sentences.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        text.push_str(&format!("{}. {}", index + 1, sentence.text));
    }
    text
}

/// The target a reply's hanzi names, exact or uniquely folded.
///
/// A word the dialogue does not contain is dropped, as are two words that
/// fold to the same simplified key: guessing which one the model meant would
/// put a hint on the wrong card.
fn target_for<'a>(targets: &'a [HintTarget], word: &str) -> Option<&'a HintTarget> {
    if let Some(exact) = targets.iter().find(|target| target.hanzi == word) {
        return Some(exact);
    }
    let key = station_store::lookup_key(word);
    let mut folded = targets
        .iter()
        .filter(|target| station_store::lookup_key(&target.hanzi) == key);
    let only = folded.next()?;
    if folded.next().is_some() {
        None
    } else {
        Some(only)
    }
}

/// The reply's entries, kept only where they name a word the dialogue used.
///
/// This is the validation the issue asks for: invented words are dropped,
/// unknown signals are dropped, a non-finite confidence is dropped, an
/// out-of-range confidence is clamped, and the evidence is bounded. A word
/// named twice keeps its strongest hint.
fn validate_hints(entries: Vec<HintEntry>, targets: &[HintTarget]) -> Vec<WordHintDraft> {
    let mut kept: Vec<WordHintDraft> = Vec::new();
    for entry in entries {
        let hanzi = entry.hanzi.trim();
        if hanzi.is_empty() {
            continue;
        }
        let Some(target) = target_for(targets, hanzi) else {
            continue;
        };
        let Some(signal) = normalize_signal(&entry.signal) else {
            continue;
        };
        if !entry.confidence.is_finite() {
            continue;
        }
        let confidence = entry.confidence.clamp(0.0, 1.0);
        let evidence: String = entry
            .evidence
            .trim()
            .chars()
            .take(HINT_EVIDENCE_CHARS)
            .collect();
        if evidence.is_empty() {
            continue;
        }
        let draft = WordHintDraft {
            word_id: target.word_id,
            signal: signal.to_owned(),
            confidence,
            evidence,
        };
        match kept.iter_mut().find(|hint| hint.word_id == draft.word_id) {
            Some(existing) if draft.confidence > existing.confidence => *existing = draft,
            Some(_) => {}
            None => kept.push(draft),
        }
    }
    // Strongest first, so the store writes the ones that matter first and a
    // test can assert an order without knowing the model's order.
    kept.sort_by(|left, right| right.confidence.total_cmp(&left.confidence));
    kept
}

/// The opt-in dialogue pass: ask for difficulty signals, validate the answer
/// against the dialogue's own words, and store the survivors as hints.
///
/// Nothing here touches `reviews`: a hint is a prior for the new-word order,
/// not an assessment. The caller decides what a failure means; [`ingest_with`]
/// logs and continues.
async fn analyse_dialogue<F>(
    ask: &F,
    pool: &station_store::Pool,
    owner_id: Uuid,
    project_id: Uuid,
    dump_id: Uuid,
    sliced: &SlicedDump,
) -> Result<u64, PipelineError>
where
    F: Fn(&str, &str) -> AskFuture,
{
    let targets = dump_hint_targets(pool, owner_id, dump_id).await?;
    if targets.is_empty() {
        return Ok(0);
    }
    let conversation = dialogue_text(sliced);
    if conversation.trim().is_empty() {
        return Ok(0);
    }
    let reply = ask(prompts::DIALOGUE_HINTS, &conversation).await?;
    let entries: Vec<HintEntry> = parse_json(&reply)?;
    let drafts = validate_hints(entries, &targets);
    if drafts.is_empty() {
        return Ok(0);
    }
    let inserted = insert_hints(pool, owner_id, project_id, dump_id, &drafts).await?;
    Ok(inserted)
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

    /// The database these tests share, when this run has one; `just test-db`
    /// is the door in, and plain `cargo test` skips them.
    async fn test_pool() -> Option<station_store::Pool> {
        let url = std::env::var("STATION_TEST_DATABASE_URL").ok()?;
        let pool = station_store::connect(&url, 4).await.ok()?;
        station_store::migrate(&pool).await.ok()?;
        Some(pool)
    }

    /// Two owners harvest the same word. The first pays for the lookup; the
    /// second is served from the shared cache without the model being asked,
    /// and still gets a dictionary row of their own.
    #[tokio::test]
    async fn the_second_owner_of_a_word_gets_it_from_the_cache_without_a_question() {
        let Some(pool) = test_pool().await else {
            eprintln!(
                "skipping the shared dictionary cache: set STATION_TEST_DATABASE_URL (just test-db)"
            );
            return;
        };
        // A fake word unique to this run: a database that was not thrown away
        // cannot already hold it, so the first owner really is a miss.
        let word = format!("学{}", Uuid::new_v4().simple());
        let sentence = format!("我{word}中文。");
        let sliced = station_store::SlicedDump {
            sentences: vec![station_store::SlicedSentence {
                text: sentence.clone(),
                words: vec![word.clone()],
            }],
        };

        let alice = station_store::sign_in(
            &pool,
            &format!("alice-{}", Uuid::new_v4().simple()),
            None,
            None,
        )
        .await
        .expect("sign alice in");
        let bob = station_store::sign_in(
            &pool,
            &format!("bob-{}", Uuid::new_v4().simple()),
            None,
            None,
        )
        .await
        .expect("sign bob in");
        let alice_project = station_store::seed_default_project(&pool, alice.id)
            .await
            .expect("alice's Main");
        let bob_project = station_store::seed_default_project(&pool, bob.id)
            .await
            .expect("bob's Main");
        station_store::index_dump(&pool, alice.id, alice_project.id, &sentence, &sliced, false)
            .await
            .expect("index alice's word");
        station_store::index_dump(&pool, bob.id, bob_project.id, &sentence, &sliced, false)
            .await
            .expect("index bob's word");

        // Alice's dictionary does not have the word, so the model is asked
        // once and the answer lands in her row and the cache.
        let asked = std::cell::Cell::new(0u32);
        let reply = format!(
            r#"[{{"hanzi":"{word}","pinyin":"xuéxí","gloss":"to study","char_class":"verb","hsk_level":1}}]"#
        );
        let filled = enrich_with(&pool, alice.id, 50, 500, |_lookup| {
            asked.set(asked.get() + 1);
            let reply = reply.clone();
            Box::pin(async move { Ok(reply) })
        })
        .await
        .expect("enrich alice's word");
        assert_eq!(asked.get(), 1);
        assert_eq!(filled, 1);

        // Bob's dictionary does not have it either, but the cache does. The
        // closure would fail the test if it were ever called.
        let calls = std::cell::Cell::new(0u32);
        let filled = enrich_with(&pool, bob.id, 50, 500, |_lookup| {
            calls.set(calls.get() + 1);
            Box::pin(async {
                Err(PipelineError::Unparseable {
                    reason: "the cache should have answered this".to_owned(),
                    head: String::new(),
                    tail: String::new(),
                })
            })
        })
        .await
        .expect("enrich bob's word from the cache");
        assert_eq!(calls.get(), 0, "the second owner does not call the model");
        assert_eq!(filled, 1);

        let words = station_store::project_words(&pool, bob.id, bob_project.id, 10)
            .await
            .expect("bob's dictionary");
        assert_eq!(words.len(), 1, "bob still has a dictionary row of his own");
        assert_eq!(words[0].pinyin.as_deref(), Some("xuéxí"));
        assert_eq!(words[0].gloss.as_deref(), Some("to study"));
        assert_eq!(words[0].hsk_level, Some(1));
        let cached = station_store::cached_word(&pool, &word)
            .await
            .expect("read the cache")
            .expect("the word is cached");
        assert_eq!(cached.pinyin, "xuéxí");
    }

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
        let outcome = slice_with(
            "Hello, world. This is an English sentence.",
            Script::Any,
            |_| {
                asked.set(asked.get() + 1);
                Box::pin(async { Ok(r#"{"contains_chinese": false, "sentences": []}"#.to_owned()) })
            },
        )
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
            Script::Any,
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
    async fn a_simplified_preference_rewrites_every_sentence_and_word() {
        let traditional_reply = r#"{"contains_chinese": true, "sentences": [
            {"text": "這個學生說他學習中國的語言和詞彙。",
             "words": ["這個", "學生", "說", "他", "學習", "中國", "的", "語言", "和", "詞彙"]}
        ]}"#;
        let outcome = slice_with(
            "這個學生說他學習中國的語言和詞彙。",
            Script::Simplified,
            |_| Box::pin(async move { Ok(traditional_reply.to_owned()) }),
        )
        .await
        .expect("the reply slices and converts");
        let SliceOutcome::Chinese(dump) = outcome else {
            panic!("Chinese expected");
        };
        assert_eq!(dump.sentences[0].text, "这个学生说他学习中国的语言和词汇。");
        assert_eq!(
            dump.sentences[0].words,
            [
                "这个", "学生", "说", "他", "学习", "中国", "的", "语言", "和", "词汇"
            ]
        );
    }

    #[tokio::test]
    async fn a_traditional_preference_rewrites_simplified_words() {
        let simplified_reply = r#"{"contains_chinese": true, "sentences": [
            {"text": "这个学生说中文。", "words": ["这个", "学生", "说", "中文"]}
        ]}"#;
        let outcome = slice_with("这个学生说中文。", Script::Traditional, |_| {
            Box::pin(async move { Ok(simplified_reply.to_owned()) })
        })
        .await
        .expect("the reply slices and converts");
        let SliceOutcome::Chinese(dump) = outcome else {
            panic!("Chinese expected");
        };
        assert_eq!(dump.sentences[0].words, ["這個", "學生", "說", "中文"]);
    }

    #[test]
    fn the_slice_prompt_states_the_learners_preference() {
        let any = prompts::slice_and_dice(Script::Any);
        assert!(any.contains("never convert between the two scripts"));
        let simplified = prompts::slice_and_dice(Script::Simplified);
        assert!(simplified.contains("write every word in Simplified Chinese"));
        assert!(!simplified.contains("never convert"));
        let traditional = prompts::slice_and_dice(Script::Traditional);
        assert!(traditional.contains("write every word in Traditional Chinese"));
    }

    #[tokio::test]
    async fn an_english_only_chunk_inside_a_mixed_paste_is_skipped() {
        // Two chunks: the first is long English-only text, the second is
        // Chinese. Only the Chinese chunk is asked about.
        let english = "word ".repeat(600);
        let text = format!("{english}\n這個學生說他學習中國的語言。");
        let asked = std::cell::Cell::new(0);
        let outcome = slice_with(&text, Script::Any, |chunk| {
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

    fn target(word_id: Uuid, hanzi: &str) -> HintTarget {
        HintTarget {
            word_id,
            hanzi: hanzi.to_owned(),
        }
    }

    fn hint_entries(reply: &str) -> Vec<HintEntry> {
        parse_json(reply).expect("hint entries")
    }

    /// The validation the issue asks for: an invented word is dropped, an
    /// unknown signal is dropped, the evidence is bounded and the confidence
    /// is clamped to 0..1.
    #[test]
    fn hints_keep_only_words_the_dialogue_used_and_bound_their_evidence() {
        let study = Uuid::new_v4();
        let chinese = Uuid::new_v4();
        let targets = [target(study, "学习"), target(chinese, "中文")];
        let long = "这".repeat(500);
        let entries = hint_entries(&format!(
            r#"[{{"hanzi":"学习","signal":"repeated","evidence":"我学习，学习中文。","confidence":0.8}},
                {{"hanzi":"发明","signal":"repeated","evidence":"invented","confidence":0.9}},
                {{"hanzi":"中文","signal":"made_up_signal","evidence":"x","confidence":0.9}},
                {{"hanzi":"中文","signal":"avoided","evidence":"{long}","confidence":1.7}}]"#
        ));
        let kept = validate_hints(entries, &targets);
        assert_eq!(
            kept.len(),
            2,
            "the invented word and the bad signal are gone"
        );
        let study_hint = kept
            .iter()
            .find(|hint| hint.word_id == study)
            .expect("学习 is present");
        assert_eq!(study_hint.signal, "repeated");
        assert_eq!(study_hint.confidence, 0.8);
        let chinese_hint = kept
            .iter()
            .find(|hint| hint.word_id == chinese)
            .expect("中文 is present");
        assert_eq!(chinese_hint.signal, "avoided");
        assert_eq!(chinese_hint.confidence, 1.0, "1.7 is clamped");
        assert_eq!(chinese_hint.evidence.chars().count(), HINT_EVIDENCE_CHARS);
        assert!(kept[0].confidence >= kept[1].confidence, "strongest first");
    }

    /// One hint per word: the model may name a word twice, and the stronger
    /// suspicion is the one stored.
    #[test]
    fn a_word_named_twice_keeps_its_strongest_hint() {
        let word = Uuid::new_v4();
        let targets = [target(word, "学习")];
        let entries = hint_entries(
            r#"[{"hanzi":"学习","signal":"repeated","evidence":"学习","confidence":0.3},
                {"hanzi":"学习","signal":"asked_to_explain","evidence":"学习是什么意思？","confidence":0.9}]"#,
        );
        let kept = validate_hints(entries, &targets);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].signal, "asked_to_explain");
        assert_eq!(kept[0].confidence, 0.9);
    }

    /// A brain and a workspace for one ingest test.
    async fn one_project(pool: &station_store::Pool) -> (Uuid, Uuid) {
        let owner = station_store::sign_in(
            pool,
            &format!("dialogue-{}", Uuid::new_v4().simple()),
            None,
            None,
        )
        .await
        .expect("sign in")
        .id;
        let project = station_store::seed_default_project(pool, owner)
            .await
            .expect("Main")
            .id;
        (owner, project)
    }

    /// The slice reply for one three-word sentence, whichever text asks.
    fn one_sentence(text: &str, words: &[&str]) -> String {
        serde_json::json!({
            "contains_chinese": true,
            "sentences": [{ "text": text, "words": words }],
        })
        .to_string()
    }

    /// Without the checkbox there is no dialogue call and no hint: the
    /// ordinary paste path must not pay for the analysis.
    #[tokio::test]
    async fn a_paste_without_the_checkbox_never_asks_for_hints() {
        let Some(pool) = test_pool().await else {
            return;
        };
        let (owner, project) = one_project(&pool).await;
        let analyses = std::cell::Cell::new(0);
        let (tx, _rx) = mpsc::channel(16);
        let report = ingest_with(
            &pool,
            owner,
            project,
            "我学习中文。",
            IngestOptions::default(),
            tx,
            |system: &str, user: &str| {
                if system == prompts::DIALOGUE_HINTS {
                    analyses.set(analyses.get() + 1);
                    return Box::pin(async { Ok("[]".to_owned()) });
                }
                let reply = if system.starts_with("You are the lexical analyzer") {
                    one_sentence("我学习中文。", &["我", "学习", "中文"])
                } else {
                    "[]".to_owned()
                };
                let _ = user;
                Box::pin(async move { Ok(reply) })
            },
        )
        .await
        .expect("an ordinary paste succeeds");
        assert_eq!(analyses.get(), 0, "no checkbox, no analysis call");
        assert_eq!(report.hints, 0);
        let hints = station_store::project_hints(&pool, owner, project, 10)
            .await
            .expect("read the hints");
        assert!(hints.is_empty());
    }

    /// With the checkbox, a mocked gateway's hints are validated against the
    /// dialogue's words, stored, and never counted as reviews — and the
    /// resulting prior puts the most strongly suspected word first in the
    /// cold-start queue.
    #[tokio::test]
    async fn dialogue_hints_are_validated_stored_and_never_become_reviews() {
        let Some(pool) = test_pool().await else {
            return;
        };
        let (owner, project) = one_project(&pool).await;
        let (tx, _rx) = mpsc::channel(16);
        let report = ingest_with(
            &pool,
            owner,
            project,
            "我学习中文。",
            IngestOptions {
                dialogue: true,
                script: Script::Any,
            },
            tx,
            |system: &str, user: &str| {
                let reply = match system {
                    _ if system.starts_with("You are the lexical analyzer") => {
                        one_sentence("我学习中文。", &["我", "学习", "中文"])
                    }
                    prompts::DICTIONARY => "[]".to_owned(),
                    prompts::DIALOGUE_HINTS => {
                        assert!(user.contains("我学习中文。"), "the dialogue is the prompt");
                        r#"[{"hanzi":"学习","signal":"repeated","evidence":"我学习，学习中文。","confidence":0.8},
                            {"hanzi":"发明","signal":"repeated","evidence":"invented","confidence":0.9},
                            {"hanzi":"我","signal":"asked_to_explain","evidence":"我是什么意思？","confidence":0.95}]"#
                            .to_owned()
                    }
                    other => panic!("unexpected prompt: {other}"),
                };
                Box::pin(async move { Ok(reply) })
            },
        )
        .await
        .expect("a dialogue ingest succeeds");
        assert_eq!(report.hints, 2, "the invented word is dropped");
        assert!(report.note.contains("suspected 2 difficult words"));

        let hints = station_store::project_hints(&pool, owner, project, 10)
            .await
            .expect("read the hints");
        assert_eq!(hints.len(), 2);
        assert!(
            !hints.iter().any(|hint| hint.hanzi == "发明"),
            "a word the dialogue does not contain is not a hint"
        );

        // No review, no card, no error: hints are a separate table and a
        // separate idea.
        let stats = station_store::stats(&pool, owner, project, Utc::now())
            .await
            .expect("the project's numbers");
        assert_eq!(stats.reviews, 0, "a hint is never a review");
        assert_eq!(stats.cards, 0);

        // Cold start: the stronger suspicion is introduced first, even
        // though 我 was harvested before 学习.
        let new = station_store::new_words(&pool, owner, project, 10)
            .await
            .expect("the new pile");
        assert_eq!(new[0].hanzi, "我");
        assert_eq!(new[0].real_reviews, 0);
        assert_eq!(new[0].hint_confidence, 0.95);
    }

    /// A gateway failure in the analysis logs and continues: the archive
    /// phase already succeeded, so the job must finish rather than fail.
    #[tokio::test]
    async fn a_dialogue_analysis_failure_does_not_fail_the_ingest() {
        let Some(pool) = test_pool().await else {
            return;
        };
        let (owner, project) = one_project(&pool).await;
        let (tx, _rx) = mpsc::channel(16);
        let report = ingest_with(
            &pool,
            owner,
            project,
            "我学习中文。",
            IngestOptions {
                dialogue: true,
                script: Script::Any,
            },
            tx,
            |system: &str, _user: &str| {
                let result = match system {
                    _ if system.starts_with("You are the lexical analyzer") => {
                        Ok(one_sentence("我学习中文。", &["我", "学习", "中文"]))
                    }
                    prompts::DICTIONARY => Ok("[]".to_owned()),
                    prompts::DIALOGUE_HINTS => Err(PipelineError::Unparseable {
                        reason: "the gateway is down".to_owned(),
                        head: String::new(),
                        tail: String::new(),
                    }),
                    other => panic!("unexpected prompt: {other}"),
                };
                Box::pin(async move { result })
            },
        )
        .await
        .expect("the ingest survives a failed analysis");
        assert_eq!(report.hints, 0);
        assert_eq!(report.counts.sentences, 1);
        let hints = station_store::project_hints(&pool, owner, project, 10)
            .await
            .expect("read the hints");
        assert!(hints.is_empty());
    }
}
