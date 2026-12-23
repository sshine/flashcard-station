//! Exercise generation: crawl a word's complex, ensure its auxiliary words
//! have dictionary entries, and write one shuffle-and-rebuild sentence per
//! target word. Thin on purpose: every artifact is stored so the exercise
//! screen never asks the model anything.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use station_store::{
    ComplexCandidate, ComplexWord, Word, cache_word, cached_word, character_components_for,
    complex_words, ensure_auxiliary_word, known_words_for_project, store_complex,
    store_exercise_character, store_exercise_sentence, update_word_dictionary, word_entry,
    words_without_dictionary,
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
struct SentenceEntry {
    sentence: String,
    translation: String,
    parts: Vec<String>,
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

/// One sentence from the model, checked against what the shuffle-and-rebuild
/// exercise needs: it must contain the target, and its tiles must rebuild it
/// exactly. A reply with inconsistent parts is repaired by falling back to
/// per-character tiles; a reply without the target is rejected.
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
    let mut parts: Vec<String> = entry
        .parts
        .into_iter()
        .map(|part| part.trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.join("") != sentence {
        parts = sentence.chars().map(|ch| ch.to_string()).collect();
    }
    if parts.len() < 2 {
        return None;
    }
    Some(ValidSentence {
        sentence,
        translation,
        parts,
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

    #[test]
    fn a_sentence_partition_is_kept_and_a_bad_one_falls_back_to_characters() {
        let good = validate_sentence(
            "牙膏",
            SentenceEntry {
                sentence: "我买了牙膏。".to_owned(),
                translation: "I bought toothpaste.".to_owned(),
                parts: vec!["我".into(), "买了".into(), "牙膏。".into()],
            },
        )
        .unwrap();
        assert_eq!(good.parts, vec!["我", "买了", "牙膏。"]);

        let repaired = validate_sentence(
            "牙膏",
            SentenceEntry {
                sentence: "我买了牙膏。".to_owned(),
                translation: "I bought toothpaste.".to_owned(),
                parts: vec!["我买了".into(), "牙刷。".into()],
            },
        )
        .unwrap();
        assert_eq!(repaired.parts.concat(), "我买了牙膏。");
        assert_eq!(repaired.parts.len(), "我买了牙膏。".chars().count());
    }

    #[test]
    fn a_sentence_without_the_target_is_rejected() {
        assert!(
            validate_sentence(
                "牙膏",
                SentenceEntry {
                    sentence: "我买了牙刷。".to_owned(),
                    translation: "I bought a toothbrush.".to_owned(),
                    parts: vec!["我".into(), "买了".into(), "牙刷。".into()],
                },
            )
            .is_none()
        );
    }
}
