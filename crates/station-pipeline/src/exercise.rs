//! Exercise generation: crawl a word's complex, ensure its auxiliary words
//! have dictionary entries, and write one shuffle-and-rebuild sentence per
//! target word. Thin on purpose: every artifact is stored so the exercise
//! screen never asks the model anything.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use station_store::{
    ComplexCandidate, ComplexWord, SentenceLayout, SentenceWord, Word, cache_word, cached_word,
    character_components_for, complex_words, ensure_auxiliary_word, is_han_char,
    is_sentence_fixed_char, known_words_for_project, store_complex, store_exercise_character,
    store_exercise_sentence, update_word_dictionary, word_entry, words_without_dictionary,
};
use uuid::Uuid;

use crate::{DictEntry, Llm, PipelineError, entry_for, parse_json, prompts};

/// How many complex words make the cached complex sufficient; fewer than this
/// triggers a fresh crawl (which replaces the old edges).
pub const MIN_COMPLEX: usize = 3;

/// At most this many complex words are stored for one target.
pub const MAX_COMPLEX: usize = 4;

/// At most this many of the learner's known words are quoted into a sentence
/// prompt. Enough to give the writer a vocabulary, short enough not to bury
/// the target.
pub const KNOWN_WORD_SAMPLE: i64 = 60;

/// What one exercise set did, as the note the screen shows.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ExerciseReport {
    pub targets: usize,
    pub complexes_generated: usize,
    pub sentences_generated: usize,
    pub characters_generated: usize,
    pub auxiliary_words: usize,
}

impl ExerciseReport {
    pub fn note(&self) -> String {
        format!(
            "Exercises for {} words: {} new word complexes, {} sentences, {} character breakdowns, {} auxiliary words.",
            self.targets,
            self.complexes_generated,
            self.sentences_generated,
            self.characters_generated,
            self.auxiliary_words
        )
    }
}

#[derive(Debug, Deserialize)]
struct ComplexEntry {
    hanzi: String,
    relation: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
struct SentenceWordEntry {
    #[serde(default, alias = "text", alias = "word")]
    hanzi: String,
    #[serde(default)]
    pinyin: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SentenceEntry {
    sentence: String,
    translation: String,
    #[serde(default)]
    words: Vec<SentenceWordEntry>,
    #[serde(default, alias = "parts")]
    coarse: Vec<String>,
    #[serde(default)]
    medium: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct CharAid {
    character: String,
    memory_aid: String,
}

/// A sentence that passed validation and is ready to store.
#[derive(Clone, Debug, PartialEq)]
struct ValidSentence {
    pub sentence: String,
    pub translation: String,
    pub parts: Vec<String>,
    pub layout: SentenceLayout,
}

/// The relations a word complex may carry. Anything else from the model is
/// dropped rather than stored unlabelled.
const RELATIONS: [&str; 7] = [
    "shared-character",
    "semantic",
    "phonetic",
    "component",
    "collocate",
    "measure",
    "related",
];

fn normalize_relation(raw: &str) -> Option<String> {
    let relation = raw.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    if RELATIONS.contains(&relation.as_str()) {
        Some(relation)
    } else {
        None
    }
}

fn shares_character(left: &str, right: &str) -> bool {
    let right_chars: HashSet<char> = right.chars().collect();
    left.chars().any(|ch| right_chars.contains(&ch))
}

/// The model's complex proposal, filtered to real-looking adjacent words in
/// the same script as the target: the target is never its own complex, a
/// shared-character claim must actually share a character, and the list is
/// bounded and deduplicated.
fn validate_complex(target: &str, entries: Vec<ComplexEntry>) -> Vec<ComplexCandidate> {
    let target_key = station_store::lookup_key(target);
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for entry in entries {
        let hanzi = entry.hanzi.trim().to_owned();
        if hanzi.is_empty() || hanzi == target || station_store::lookup_key(&hanzi) == target_key {
            continue;
        }
        if !hanzi
            .chars()
            .any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
        {
            continue;
        }
        let Some(relation) = normalize_relation(&entry.relation) else {
            continue;
        };
        // The same script as the target: a mixed list is a model slip.
        let traditional = target_key.as_ref() != target;
        let hanzi_traditional = station_store::lookup_key(&hanzi).as_ref() != hanzi.as_str();
        if traditional != hanzi_traditional {
            continue;
        }
        if relation == "shared-character" && !shares_character(target, &hanzi) {
            continue;
        }
        if !seen.insert(hanzi.clone()) {
            continue;
        }
        let reason: String = entry.reason.trim().chars().take(160).collect();
        let reason = if reason.is_empty() {
            relation.replace('-', " ")
        } else {
            reason
        };
        kept.push(ComplexCandidate {
            hanzi,
            relation,
            reason,
        });
        if kept.len() >= MAX_COMPLEX {
            break;
        }
    }
    kept
}

/// Parses the complex prompt's reply into storable candidates.
fn parse_complex_reply(target: &str, reply: &str) -> Result<Vec<ComplexCandidate>, PipelineError> {
    let entries: Vec<ComplexEntry> = parse_json(reply)?;
    Ok(validate_complex(target, entries))
}

fn provided_words(entries: &[SentenceWordEntry]) -> Option<Vec<(String, Option<String>)>> {
    let mut words = Vec::new();
    for entry in entries {
        let text = entry.hanzi.trim();
        if text.is_empty() {
            continue;
        }
        if text.chars().any(is_sentence_fixed_char) {
            return None;
        }
        let pinyin = entry
            .pinyin
            .as_deref()
            .map(str::trim)
            .filter(|pinyin| !pinyin.is_empty())
            .map(str::to_owned);
        words.push((text.to_owned(), pinyin));
    }
    (!words.is_empty()).then_some(words)
}

/// Finds the words in reading order inside the sentence and returns the fixed
/// gaps before each word and after the last. A Han character left in a gap
/// means the word list skipped a word, so the partition is rejected.
fn gaps_for_words(sentence: &str, words: &[(String, Option<String>)]) -> Option<Vec<String>> {
    let mut gaps = Vec::with_capacity(words.len() + 1);
    let mut cursor = 0usize;
    for (text, _) in words {
        let rest = sentence.get(cursor..)?;
        let offset = rest.find(text)?;
        let gap = &rest[..offset];
        if gap.chars().any(is_han_char) {
            return None;
        }
        gaps.push(gap.to_owned());
        cursor += offset + text.len();
    }
    let trailing = sentence.get(cursor..)?;
    if trailing.chars().any(is_han_char) {
        return None;
    }
    gaps.push(trailing.to_owned());
    Some(gaps)
}

/// Turns a list of punctuation-free chunks into a group id per word. Every
/// chunk must be an exact concatenation of consecutive words, and no chunk may
/// span a fixed punctuation gap.
fn groups_from_chunks(
    chunks: &[String],
    words: &[(String, Option<String>)],
    gaps: &[String],
) -> Option<Vec<i32>> {
    if chunks.is_empty() || words.is_empty() {
        return None;
    }
    let mut ids = Vec::with_capacity(words.len());
    let mut word_index = 0usize;
    for (group_index, chunk) in chunks.iter().enumerate() {
        let chunk = chunk.trim();
        if chunk.is_empty() || chunk.chars().any(is_sentence_fixed_char) {
            return None;
        }
        let mut matched = String::new();
        let mut group_words = 0usize;
        while word_index < words.len() && matched.len() < chunk.len() {
            if group_words > 0 && !gaps[word_index].is_empty() {
                return None;
            }
            matched.push_str(&words[word_index].0);
            ids.push(i32::try_from(group_index).ok()?);
            word_index += 1;
            group_words += 1;
            if matched.len() > chunk.len() {
                return None;
            }
        }
        if matched != chunk || group_words == 0 {
            return None;
        }
    }
    (word_index == words.len()).then_some(ids)
}

fn group_count(ids: &[i32]) -> usize {
    let mut seen = HashSet::new();
    ids.iter().filter(|id| seen.insert(**id)).count()
}

fn default_groups(words_len: usize, gaps: &[String], max_words: usize) -> Vec<i32> {
    let mut ids = Vec::with_capacity(words_len);
    let mut group = 0i32;
    let mut count = 0usize;
    for (index, gap) in gaps.iter().take(words_len).enumerate() {
        if index > 0 && (!gap.is_empty() || count >= max_words) {
            group += 1;
            count = 0;
        }
        ids.push(group);
        count += 1;
    }
    ids
}

/// Coarsens medium groups to phrase chunks by merging at most two adjacent
/// medium groups within a punctuation-free run.
fn coarsen_ids(medium_ids: &[i32], gaps: &[String]) -> Vec<i32> {
    let Some(&first) = medium_ids.first() else {
        return Vec::new();
    };
    let mut coarse = Vec::with_capacity(medium_ids.len());
    let mut coarse_id = 0i32;
    let mut previous_medium = first;
    let mut medium_groups_in_coarse = 1usize;
    coarse.push(coarse_id);
    for index in 1..medium_ids.len() {
        if medium_ids[index] == previous_medium {
            coarse.push(coarse_id);
            continue;
        }
        let punctuation_break = !gaps[index].is_empty();
        if punctuation_break || medium_groups_in_coarse >= 2 {
            coarse_id += 1;
            medium_groups_in_coarse = 0;
        }
        coarse.push(coarse_id);
        medium_groups_in_coarse += 1;
        previous_medium = medium_ids[index];
    }
    coarse
}

fn layout_from_words(
    sentence: &str,
    words: Vec<(String, Option<String>)>,
    coarse_chunks: &[String],
    medium_chunks: &[String],
) -> Option<SentenceLayout> {
    let gaps = gaps_for_words(sentence, &words)?;
    let medium_ids = groups_from_chunks(medium_chunks, &words, &gaps)
        .unwrap_or_else(|| default_groups(words.len(), &gaps, 2));
    let medium_count = group_count(&medium_ids);
    let coarse_ids = groups_from_chunks(coarse_chunks, &words, &gaps)
        .filter(|ids| group_count(ids) <= medium_count)
        .unwrap_or_else(|| coarsen_ids(&medium_ids, &gaps));
    let layout_words = words
        .into_iter()
        .enumerate()
        .map(|(index, (text, pinyin))| SentenceWord {
            text,
            pinyin,
            coarse: coarse_ids[index],
            medium: medium_ids[index],
        })
        .collect();
    let layout = SentenceLayout {
        words: layout_words,
        gaps,
    };
    (layout.reconstruct() == sentence).then_some(layout)
}

/// Last-resort repair when the model's word tokens do not partition the
/// sentence: one movable tile per non-punctuation character, with punctuation
/// still fixed in its gaps and no pinyin.
fn fallback_layout(sentence: &str) -> Option<SentenceLayout> {
    let mut raw_words = Vec::new();
    let mut gaps = vec![String::new()];
    for character in sentence.chars() {
        if is_sentence_fixed_char(character) {
            gaps.last_mut()?.push(character);
        } else {
            raw_words.push((character.to_string(), None));
            gaps.push(String::new());
        }
    }
    if raw_words.is_empty() {
        return None;
    }
    let word_count = raw_words.len();
    let medium_ids = default_groups(word_count, &gaps, 2);
    let coarse_ids = coarsen_ids(&medium_ids, &gaps);
    let words = raw_words
        .into_iter()
        .enumerate()
        .map(|(index, (text, pinyin))| SentenceWord {
            text,
            pinyin,
            coarse: coarse_ids[index],
            medium: medium_ids[index],
        })
        .collect();
    let layout = SentenceLayout { words, gaps };
    (layout.reconstruct() == sentence).then_some(layout)
}

fn build_layout(
    sentence: &str,
    entries: Vec<SentenceWordEntry>,
    coarse_chunks: &[String],
    medium_chunks: &[String],
) -> Option<SentenceLayout> {
    let Some(words) = provided_words(&entries) else {
        return fallback_layout(sentence);
    };
    let Some(layout) = layout_from_words(sentence, words, coarse_chunks, medium_chunks) else {
        return fallback_layout(sentence);
    };
    if let Some(levels) = layout.levels()
        && levels.coarse.reconstruct() == sentence
        && levels
            .medium
            .as_ref()
            .is_none_or(|level| level.reconstruct() == sentence)
        && levels
            .fine
            .as_ref()
            .is_none_or(|level| level.reconstruct() == sentence)
    {
        return Some(layout);
    }
    fallback_layout(sentence)
}

/// One sentence from the model, checked against what the shuffle-and-rebuild
/// exercise needs: it must contain the target, its movable words must rebuild
/// the sentence around fixed punctuation, and every granularity must preserve
/// that exact sentence. A reply with inconsistent words or chunks is repaired
/// by falling back to per-character movable tiles; a reply without the target
/// is rejected.
fn validate_sentence(target: &str, entry: SentenceEntry) -> Option<ValidSentence> {
    let sentence = entry.sentence.trim().to_owned();
    if sentence.is_empty() {
        return None;
    }
    let target_key = station_store::lookup_key(target);
    let sentence_key = station_store::lookup_key(&sentence);
    if !sentence_key.contains(target_key.as_ref()) {
        return None;
    }
    let translation = entry.translation.trim().to_owned();
    let layout = build_layout(&sentence, entry.words, &entry.coarse, &entry.medium)?;
    let levels = layout.levels()?;
    let words_text: String = layout.words.iter().map(|word| word.text.as_str()).collect();
    if !station_store::lookup_key(&words_text).contains(target_key.as_ref()) {
        return None;
    }
    let parts: Vec<String> = levels
        .coarse
        .tiles
        .iter()
        .map(|tile| tile.text.clone())
        .collect();
    Some(ValidSentence {
        sentence,
        translation,
        parts,
        layout,
    })
}

/// Parses the sentence prompt's reply.
fn parse_sentence_reply(target: &str, reply: &str) -> Result<Option<ValidSentence>, PipelineError> {
    let entry: SentenceEntry = parse_json(reply)?;
    Ok(validate_sentence(target, entry))
}

/// Generates the artifacts for one claimed set. A model failure for one word
/// is logged and skipped: a set with partial dictionary entries or a missing
/// sentence is still a usable exercise page, and the other words still get
/// theirs.
pub async fn generate_set(
    llm: &Llm,
    pool: &station_store::Pool,
    owner_id: Uuid,
    project_id: Uuid,
    set_id: Uuid,
) -> Result<ExerciseReport, PipelineError> {
    let targets = station_store::exercise_set_targets(pool, set_id).await?;
    let known = known_words_for_project(pool, owner_id, project_id, KNOWN_WORD_SAMPLE).await?;
    let mut report = ExerciseReport {
        targets: targets.len(),
        complexes_generated: 0,
        sentences_generated: 0,
        characters_generated: 0,
        auxiliary_words: 0,
    };

    // The project's existing words — dictionary members that are not cards
    // yet, and auxiliary words from earlier exercises — are a free source of
    // shared-character neighbours. Mine them first; ask the model only to
    // fill whatever the project does not already hold.
    let project_words = station_store::project_vocabulary_words(pool, owner_id, project_id)
        .await
        .unwrap_or_else(|err| {
            tracing::warn!(%err, "could not read the project vocabulary for word complexes");
            Vec::new()
        });

    station_store::exercise_set_phase(pool, set_id, "complex").await?;
    for target in &targets {
        'target: {
            match complex_words(pool, project_id, target.id).await {
                Ok(existing) if existing.len() >= MIN_COMPLEX => break 'target,
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(%err, word = %target.hanzi, "could not read a word complex");
                    break 'target;
                }
            }
            let mut candidates = project_complex_candidates(&target.hanzi, &project_words);
            if candidates.len() < MIN_COMPLEX {
                let user = format!(
                    "{}\nMeaning: {}",
                    target.hanzi,
                    target.gloss.as_deref().unwrap_or("(unknown)")
                );
                match llm.ask(prompts::WORD_COMPLEX, &user).await {
                    Ok(reply) => match parse_complex_reply(&target.hanzi, &reply) {
                        Ok(more) => {
                            for candidate in more {
                                if !candidates.iter().any(|c| {
                                    station_store::lookup_key(&c.hanzi)
                                        == station_store::lookup_key(&candidate.hanzi)
                                }) {
                                    candidates.push(candidate);
                                }
                            }
                        }
                        Err(err) => {
                            tracing::warn!(%err, word = %target.hanzi, "the word complex reply did not parse");
                        }
                    },
                    Err(err) => {
                        tracing::warn!(%err, word = %target.hanzi, "the word complex prompt failed");
                    }
                }
            }
            candidates.truncate(MAX_COMPLEX);
            if candidates.is_empty() {
                break 'target;
            }
            let words = match store_complex(pool, owner_id, project_id, target.id, &candidates)
                .await
            {
                Ok(words) => words,
                Err(err) => {
                    tracing::warn!(%err, word = %target.hanzi, "could not store a word complex");
                    break 'target;
                }
            };
            report.complexes_generated += 1;
            report.auxiliary_words += words.len();
            // Dictionary entries for the auxiliary words: the shared cache first,
            // only then the model. Failure leaves the words in the complex with
            // their entries missing rather than failing the set.
            if let Err(err) = enrich_words(llm, pool, owner_id).await {
                tracing::warn!(%err, word = %target.hanzi, "auxiliary word enrichment failed");
            }
        }
        station_store::exercise_set_word_done(pool, set_id).await?;
    }

    station_store::exercise_set_phase(pool, set_id, "breakdown").await?;
    for target in &targets {
        match write_breakdown(llm, pool, owner_id, project_id, set_id, target).await {
            Ok(count) => report.characters_generated += count,
            Err(err) => {
                tracing::warn!(%err, word = %target.hanzi, "could not write the character breakdown");
            }
        }
        station_store::exercise_set_word_done(pool, set_id).await?;
    }

    station_store::exercise_set_phase(pool, set_id, "sentences").await?;
    for target in &targets {
        'target: {
            let complex = complex_words(pool, project_id, target.id)
                .await
                .unwrap_or_default();
            let sentence = match write_sentence(llm, target, &complex, &known).await {
                Ok(Some(sentence)) => sentence,
                Ok(None) => {
                    tracing::warn!(word = %target.hanzi, "the sentence reply lacked the target word");
                    break 'target;
                }
                Err(err) => {
                    tracing::warn!(%err, word = %target.hanzi, "the sentence prompt failed");
                    break 'target;
                }
            };
            if let Err(err) = store_exercise_sentence(
                pool,
                set_id,
                target.id,
                &sentence.sentence,
                &sentence.translation,
                &sentence.parts,
                &sentence.layout,
            )
            .await
            {
                tracing::warn!(%err, word = %target.hanzi, "could not store an exercise sentence");
                break 'target;
            }
            report.sentences_generated += 1;
        }
        station_store::exercise_set_word_done(pool, set_id).await?;
    }
    Ok(report)
}

/// Existing project words that share a character with the target, simplest
/// (lowest HSK) and best-known first.
fn project_complex_candidates(
    target: &str,
    words: &[station_store::ProjectRelatedWord],
) -> Vec<ComplexCandidate> {
    let mut matching: Vec<&station_store::ProjectRelatedWord> = words
        .iter()
        .filter(|word| {
            word.hanzi != target
                && word.hanzi.chars().count() >= 2
                && shares_character(target, &word.hanzi)
        })
        .collect();
    matching.sort_by(|left, right| {
        left.hsk_level
            .unwrap_or(i16::MAX)
            .cmp(&right.hsk_level.unwrap_or(i16::MAX))
            .then_with(|| {
                right
                    .stability
                    .unwrap_or(f64::NEG_INFINITY)
                    .total_cmp(&left.stability.unwrap_or(f64::NEG_INFINITY))
            })
            .then_with(|| left.hanzi.cmp(&right.hanzi))
    });
    let mut seen = HashSet::new();
    matching
        .into_iter()
        .filter(|word| seen.insert(word.hanzi.clone()))
        .take(MAX_COMPLEX)
        .map(|word| {
            let shared: String = target
                .chars()
                .find(|ch| word.hanzi.contains(*ch))
                .map(|ch| ch.to_string())
                .unwrap_or_default();
            ComplexCandidate {
                hanzi: word.hanzi.clone(),
                relation: "shared-character".to_owned(),
                reason: if shared.is_empty() {
                    "already in this project".to_owned()
                } else {
                    format!("shares {shared} · already in this project")
                },
            }
        })
        .collect()
}

fn fallback_aid(character: &str, pinyin: Option<&str>, gloss: Option<&str>) -> String {
    match (pinyin, gloss) {
        (Some(pinyin), Some(gloss)) if !gloss.is_empty() => {
            format!("{character} ({pinyin}) — {gloss}.")
        }
        (Some(pinyin), _) => format!("{character} sounds {pinyin}."),
        (_, Some(gloss)) if !gloss.is_empty() => format!("{character} means {gloss}."),
        _ => format!("{character} is one character of the word."),
    }
}

/// Splits one target word into its Han characters, gives each an auxiliary
/// dictionary entry, writes a memory aid grounded in its meaning and curated
/// components, and stores the breakdown for the exercise page.
async fn write_breakdown(
    llm: &Llm,
    pool: &station_store::Pool,
    owner_id: Uuid,
    project_id: Uuid,
    set_id: Uuid,
    target: &Word,
) -> Result<usize, PipelineError> {
    let chars: Vec<char> = target
        .hanzi
        .chars()
        .filter(|ch| ('\u{4e00}'..='\u{9fff}').contains(ch))
        .collect();
    if chars.is_empty() {
        return Ok(0);
    }
    let mut entries = Vec::with_capacity(chars.len());
    for character in &chars {
        let text = character.to_string();
        let word = ensure_auxiliary_word(pool, owner_id, project_id, &text).await?;
        entries.push((character.to_string(), word));
    }
    if entries.iter().any(|(_, word)| word.pinyin.is_none())
        && let Err(err) = enrich_words(llm, pool, owner_id).await
    {
        tracing::warn!(%err, "character dictionary enrichment failed");
    }

    let mut enriched = Vec::with_capacity(entries.len());
    let mut prompt = format!(
        "Word: {}\nMeaning: {}\nCharacters:\n",
        target.hanzi,
        target.gloss.as_deref().unwrap_or("(unknown)")
    );
    for (character, word) in entries {
        let current = word_entry(pool, owner_id, word.id).await?.unwrap_or(word);
        let components = character_components_for(pool, &character).await?;
        let component_text = if components.is_empty() {
            "none".to_owned()
        } else {
            components
                .iter()
                .map(|c| format!("{} ({}, {:.1})", c.component, c.kind, c.confidence))
                .collect::<Vec<_>>()
                .join(", ")
        };
        prompt.push_str(&format!(
            "- {}: {} — {}; components: {}\n",
            character,
            current.pinyin.as_deref().unwrap_or("?"),
            current.gloss.as_deref().unwrap_or("unknown"),
            component_text
        ));
        enriched.push((character, current));
    }

    let mut aids: HashMap<String, String> = HashMap::new();
    match llm.ask(prompts::CHARACTER_AID, &prompt).await {
        Ok(reply) => match parse_json::<Vec<CharAid>>(&reply) {
            Ok(list) => {
                for aid in list {
                    let character = aid.character.trim().to_owned();
                    let memory = aid.memory_aid.trim().chars().take(200).collect::<String>();
                    if !character.is_empty() && !memory.is_empty() {
                        aids.insert(character, memory);
                    }
                }
            }
            Err(err) => {
                tracing::warn!(%err, word = %target.hanzi, "the character breakdown reply did not parse");
            }
        },
        Err(err) => {
            tracing::warn!(%err, word = %target.hanzi, "the character breakdown prompt failed");
        }
    }

    let mut stored = 0;
    for (position, (character, word)) in enriched.into_iter().enumerate() {
        let aid = aids.get(&character).cloned().unwrap_or_else(|| {
            fallback_aid(&character, word.pinyin.as_deref(), word.gloss.as_deref())
        });
        store_exercise_character(
            pool,
            set_id,
            target.id,
            position as i32,
            &character,
            word.pinyin.as_deref(),
            word.gloss.as_deref(),
            &aid,
        )
        .await?;
        stored += 1;
    }
    Ok(stored)
}

async fn write_sentence(
    llm: &Llm,
    target: &Word,
    complex: &[ComplexWord],
    known: &[String],
) -> Result<Option<ValidSentence>, PipelineError> {
    let complex_line = complex
        .iter()
        .map(|word| word.hanzi.as_str())
        .collect::<Vec<_>>()
        .join("、");
    let known_line = known
        .iter()
        .filter(|word| word.as_str() != target.hanzi)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("、");
    let user = format!(
        "Target word: {}\nMeaning: {}\nWord complex: {}\nAlready known: {}",
        target.hanzi,
        target.gloss.as_deref().unwrap_or("(unknown)"),
        complex_line,
        known_line,
    );
    let reply = llm.ask_at(prompts::EXERCISE_SENTENCE, &user, 0.6).await?;
    parse_sentence_reply(&target.hanzi, &reply)
}

/// Fills missing dictionary entries for the owner's words, shared cache first
/// and model second — the same rule ingest enrichment uses, so another user's
/// or another exercise's lookup is never paid for twice.
async fn enrich_words(
    llm: &Llm,
    pool: &station_store::Pool,
    owner_id: Uuid,
) -> Result<(), PipelineError> {
    const BATCH: i64 = 50;
    const CAP: usize = 200;
    let mut asked = 0usize;
    while asked < CAP {
        let missing = words_without_dictionary(pool, owner_id, BATCH).await?;
        if missing.is_empty() {
            break;
        }
        let mut misses = Vec::new();
        let mut updated = 0usize;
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
            let lookup = misses
                .iter()
                .map(|word| word.hanzi.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            let reply = llm.ask(prompts::DICTIONARY, &lookup).await?;
            let entries: Vec<DictEntry> = parse_json(&reply)?;
            asked += misses.len();
            for word in &misses {
                let Some(entry) = entry_for(&entries, &word.hanzi) else {
                    continue;
                };
                let hsk_level = entry.hsk_level.map(i16::from);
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
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn entry(hanzi: &str, relation: &str, reason: &str) -> ComplexEntry {
        ComplexEntry {
            hanzi: hanzi.to_owned(),
            relation: relation.to_owned(),
            reason: reason.to_owned(),
        }
    }

    #[test]
    fn complex_keeps_shared_character_words_and_drops_the_target() {
        let kept = validate_complex(
            "牙膏",
            vec![
                entry("牙膏", "shared-character", "itself"),
                entry("牙刷", "shared-character", "same 牙"),
                entry("牙齿", "shared-character", "same 牙"),
                entry("牙刷", "shared-character", "duplicate"),
                entry("苹果", "shared-character", "no shared character"),
                entry("牙医", "unknown", "bad relation"),
            ],
        );
        let hanzi: Vec<&str> = kept.iter().map(|c| c.hanzi.as_str()).collect();
        assert_eq!(hanzi, vec!["牙刷", "牙齿"]);
        assert_eq!(kept[0].relation, "shared-character");
    }

    #[test]
    fn complex_never_claims_shared_character_without_one() {
        let kept = validate_complex("学生", vec![entry("苹果", "shared-character", "谎")]);
        assert!(kept.is_empty());
    }

    fn word(hanzi: &str, pinyin: &str) -> SentenceWordEntry {
        SentenceWordEntry {
            hanzi: hanzi.to_owned(),
            pinyin: Some(pinyin.to_owned()),
        }
    }

    fn tile_texts(level: &station_store::SentenceLevel) -> Vec<&str> {
        level.tiles.iter().map(|tile| tile.text.as_str()).collect()
    }

    fn assert_no_punctuation_in_tiles(levels: &station_store::SentenceLevels, sentence: &str) {
        for level in [
            levels.coarse.clone(),
            levels.medium.clone().unwrap(),
            levels.fine.clone().unwrap(),
        ] {
            for tile in &level.tiles {
                assert!(
                    !tile.text.chars().any(is_sentence_fixed_char),
                    "tile {:?} must not contain fixed punctuation",
                    tile.text
                );
                assert!(
                    !tile.text.contains('。') && !tile.text.contains('，'),
                    "tile {:?} leaked punctuation",
                    tile.text
                );
            }
            assert_eq!(level.reconstruct(), sentence);
        }
    }

    #[test]
    fn three_granularities_preserve_sentence_punctuation_and_pinyin() {
        let sentence = "他站在太空舱里，朝透明的窗外看。";
        let good = validate_sentence(
            "窗外",
            SentenceEntry {
                sentence: "他站在太空舱里，朝透明的窗外看。".to_owned(),
                translation: "He stands in the space capsule and looks out.".to_owned(),
                words: vec![
                    word("他", "tā"),
                    word("站", "zhàn"),
                    word("在", "zài"),
                    word("太空舱", "tài kōng cāng"),
                    word("里", "lǐ"),
                    word("朝", "cháo"),
                    word("透明", "tòu míng"),
                    word("的", "de"),
                    word("窗外", "chuāng wài"),
                    word("看", "kàn"),
                ],
                coarse: vec!["他站在太空舱里".into(), "朝透明的窗外看".into()],
                medium: vec![
                    "他".into(),
                    "站在".into(),
                    "太空舱里".into(),
                    "朝".into(),
                    "透明".into(),
                    "的".into(),
                    "窗外".into(),
                    "看".into(),
                ],
            },
        )
        .unwrap();
        assert_eq!(good.sentence, sentence);
        let levels = good.layout.levels().unwrap();
        assert_eq!(
            tile_texts(&levels.coarse),
            vec!["他站在太空舱里", "朝透明的窗外看"]
        );
        assert_eq!(
            tile_texts(levels.medium.as_ref().unwrap()),
            vec!["他", "站在", "太空舱里", "朝", "透明", "的", "窗外", "看"]
        );
        assert_eq!(
            tile_texts(levels.fine.as_ref().unwrap()),
            vec![
                "他",
                "站",
                "在",
                "太空舱",
                "里",
                "朝",
                "透明",
                "的",
                "窗外",
                "看"
            ]
        );
        assert_eq!(
            levels.medium.as_ref().unwrap().tiles[2].pinyin.as_deref(),
            Some("tài kōng cāng lǐ")
        );
        assert_eq!(
            levels.coarse.tiles[0].pinyin.as_deref(),
            Some("tā zhàn zài tài kōng cāng lǐ")
        );
        assert_eq!(
            levels.fine.as_ref().unwrap().tiles[9].pinyin.as_deref(),
            Some("kàn")
        );
        assert_eq!(good.layout.gaps[5], "，");
        assert_eq!(good.layout.gaps[10], "。");
        assert_no_punctuation_in_tiles(&levels, sentence);
        assert_eq!(
            good.parts,
            vec!["他站在太空舱里".to_owned(), "朝透明的窗外看".to_owned()]
        );
    }

    #[test]
    fn a_bad_word_partition_falls_back_to_character_tiles_without_moving_punctuation() {
        let repaired = validate_sentence(
            "牙膏",
            SentenceEntry {
                sentence: "我买了牙膏。".to_owned(),
                translation: "I bought toothpaste.".to_owned(),
                words: vec![
                    word("我", "wǒ"),
                    word("买了", "mǎi le"),
                    word("牙刷", "yáshuā"),
                ],
                coarse: vec!["我".into(), "买了".into(), "牙刷".into()],
                medium: vec!["我".into(), "买了".into(), "牙刷".into()],
            },
        )
        .unwrap();
        assert_eq!(repaired.sentence, "我买了牙膏。");
        let levels = repaired.layout.levels().unwrap();
        assert_eq!(
            tile_texts(levels.fine.as_ref().unwrap()),
            vec!["我", "买", "了", "牙", "膏"]
        );
        assert_eq!(repaired.parts.concat(), "我买了牙膏");
        assert!(
            repaired
                .layout
                .words
                .iter()
                .all(|word| word.pinyin.is_none())
        );
        assert_eq!(repaired.layout.gaps.last().map(String::as_str), Some("。"));
        assert_no_punctuation_in_tiles(&levels, "我买了牙膏。");
    }

    #[test]
    fn malformed_chunks_are_repaired_to_word_groups_and_keep_pinyin() {
        let repaired = validate_sentence(
            "牙膏",
            SentenceEntry {
                sentence: "我今天买了牙膏。".to_owned(),
                translation: "I bought toothpaste today.".to_owned(),
                words: vec![
                    word("我", "wǒ"),
                    word("今天", "jīntiān"),
                    word("买", "mǎi"),
                    word("了", "le"),
                    word("牙膏", "yágāo"),
                ],
                // Model slipped punctuation into a coarse chunk; it must be
                // rejected and repaired, never handed to the screen as a tile.
                coarse: vec!["我".into(), "今天买了。".into(), "牙膏".into()],
                medium: vec!["我".into(), "今天".into(), "买了".into(), "牙膏".into()],
            },
        )
        .unwrap();
        let levels = repaired.layout.levels().unwrap();
        assert_no_punctuation_in_tiles(&levels, "我今天买了牙膏。");
        assert_eq!(
            tile_texts(levels.medium.as_ref().unwrap()),
            vec!["我", "今天", "买了", "牙膏"]
        );
        assert_eq!(
            levels.medium.as_ref().unwrap().tiles[2].pinyin.as_deref(),
            Some("mǎi le")
        );
        assert_eq!(
            tile_texts(levels.fine.as_ref().unwrap()),
            vec!["我", "今天", "买", "了", "牙膏"]
        );
        assert!(levels.coarse.tiles.len() <= levels.medium.as_ref().unwrap().tiles.len());
        assert_eq!(levels.coarse.reconstruct(), "我今天买了牙膏。");
    }

    #[test]
    fn parse_sentence_reply_reads_word_tokens_and_three_levels() {
        let reply = r#"{
            "sentence": "我今天买了牙膏。",
            "translation": "I bought toothpaste today.",
            "words": [
                {"hanzi": "我", "pinyin": "wǒ"},
                {"hanzi": "今天", "pinyin": "jīntiān"},
                {"hanzi": "买", "pinyin": "mǎi"},
                {"hanzi": "了", "pinyin": "le"},
                {"hanzi": "牙膏", "pinyin": "yágāo"}
            ],
            "coarse": ["我", "今天买了", "牙膏"],
            "medium": ["我", "今天", "买了", "牙膏"]
        }"#;
        let sentence = parse_sentence_reply("牙膏", reply).unwrap().unwrap();
        assert_eq!(sentence.parts, vec!["我", "今天买了", "牙膏"]);
        let levels = sentence.layout.levels().unwrap();
        assert_eq!(tile_texts(&levels.coarse), vec!["我", "今天买了", "牙膏"]);
        assert_eq!(
            tile_texts(levels.medium.as_ref().unwrap()),
            vec!["我", "今天", "买了", "牙膏"]
        );
        assert_eq!(
            tile_texts(levels.fine.as_ref().unwrap()),
            vec!["我", "今天", "买", "了", "牙膏"]
        );
    }

    #[test]
    fn a_sentence_without_the_target_is_rejected() {
        assert!(
            validate_sentence(
                "牙膏",
                SentenceEntry {
                    sentence: "我买了牙刷。".to_owned(),
                    translation: "I bought a toothbrush.".to_owned(),
                    words: vec![
                        word("我", "wǒ"),
                        word("买了", "mǎi le"),
                        word("牙刷", "yáshuā")
                    ],
                    coarse: vec!["我".into(), "买了".into(), "牙刷".into()],
                    medium: vec!["我".into(), "买了".into(), "牙刷".into()],
                },
            )
            .is_none()
        );
    }

    #[test]
    fn an_empty_sentence_or_empty_reply_is_rejected() {
        assert!(
            validate_sentence(
                "牙膏",
                SentenceEntry {
                    sentence: "   ".to_owned(),
                    translation: "nothing".to_owned(),
                    words: Vec::new(),
                    coarse: Vec::new(),
                    medium: Vec::new(),
                },
            )
            .is_none()
        );
        assert!(
            validate_sentence(
                "牙膏",
                SentenceEntry {
                    sentence: "牙膏。".to_owned(),
                    translation: "toothpaste".to_owned(),
                    words: Vec::new(),
                    coarse: Vec::new(),
                    medium: Vec::new(),
                },
            )
            .is_some()
        );
    }
}
