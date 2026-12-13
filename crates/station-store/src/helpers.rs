//! Helper cards: footholds for a hard word, from the owner's own dictionary.
//!
//! The selection itself is pure and lives in `station-srs-components`; this
//! module supplies it with the project's words and their training state, and
//! joins each chosen helper back to a dictionary row. A helper is read-only:
//! it is never inserted as a card, never queued and never reviewed.
//!
//! The archive has no character-decomposition table yet, so the component
//! path is given no edges here. Shared-character and HSK-band helpers still
//! work; radical decomposition is the reason the pure function takes a
//! decomposition list at all, and wiring one in is a follow-up rather than an
//! invention of etymology.

use std::collections::{HashMap, HashSet};

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;
use station_srs_components::{Candidate, Component, Decomposition};

/// One word as a helper card shows it: the dictionary entry, nothing about
/// scheduling.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct HelperWord {
    pub word_id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
}

/// A helper beside the target: the word, the source that found it, and why.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct HelperCard {
    #[serde(flatten)]
    pub word: HelperWord,
    /// `shared-character`, `component` or `related`.
    pub kind: String,
    pub reason: String,
}

/// A target and its helpers. An empty `helpers` list is the honest answer
/// when no word in the project is a foothold: the target is shown alone.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct HelperSet {
    pub target: HelperWord,
    pub helpers: Vec<HelperCard>,
}

/// One row of the project's dictionary, with what selection needs.
#[derive(Debug)]
struct CandidateRow {
    word_id: Uuid,
    hanzi: String,
    pinyin: Option<String>,
    gloss: Option<String>,
    char_class: Option<String>,
    hsk_level: Option<i16>,
    occurrences: i64,
    known: bool,
}

impl CandidateRow {
    fn word(&self) -> HelperWord {
        HelperWord {
            word_id: self.word_id,
            hanzi: self.hanzi.clone(),
            pinyin: self.pinyin.clone(),
            gloss: self.gloss.clone(),
            char_class: self.char_class.clone(),
            hsk_level: self.hsk_level,
        }
    }
}

/// The helper cards for one word in one of the owner's projects.
///
/// The project and the word are both scoped to the owner, and the word must
/// be part of that project's dictionary. Anything else — another owner's
/// project, another owner's word, or a word that belongs to a different
/// project — is the same `NotFound` a missing id is.
pub async fn word_helpers(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    word_id: Uuid,
) -> Result<HelperSet, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let rows = candidates(pool, owner_id, project_id).await?;
    let target = rows
        .iter()
        .find(|row| row.word_id == word_id)
        .ok_or(StoreError::NoWord(word_id))?;

    let candidates: Vec<Candidate> = rows
        .iter()
        .map(|row| {
            Candidate::new(&row.hanzi, row.occurrences as f64)
                .with_hsk_level(row.hsk_level)
                .with_known(row.known)
        })
        .collect();

    let decompositions = decompositions_for(pool, &target.hanzi).await?;
    let selected = station_srs_components::helpers(&target.hanzi, &candidates, &decompositions);
    let by_text: HashMap<&str, &CandidateRow> =
        rows.iter().map(|row| (row.hanzi.as_str(), row)).collect();
    let helpers = selected
        .into_iter()
        .filter_map(|helper| {
            let row = by_text.get(helper.text())?;
            Some(HelperCard {
                word: row.word(),
                kind: helper.kind().as_str().to_owned(),
                reason: helper.reason().to_owned(),
            })
        })
        .collect();

    Ok(HelperSet {
        target: target.word(),
        helpers,
    })
}

/// The component edges for the characters of one target, from the shared
/// `character_components` table.
///
/// The table is synthetic data, not a person's: the same edges serve every
/// owner. A character with no row contributes no decomposition, and the
/// selector then simply has no component path for it.
async fn decompositions_for(pool: &PgPool, target: &str) -> Result<Vec<Decomposition>, StoreError> {
    let characters: Vec<String> = target
        .chars()
        .map(String::from)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if characters.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query!(
        r#"SELECT character, component, kind, confidence
           FROM character_components
           WHERE character = ANY($1)"#,
        &characters
    )
    .fetch_all(pool)
    .await?;

    let mut by_character: HashMap<String, Vec<Component>> = HashMap::new();
    for row in rows {
        let component = match row.kind.as_str() {
            "semantic" => Component::semantic(row.component, row.confidence),
            "phonetic" => Component::phonetic(row.component, row.confidence),
            _ => Component::structural(row.component, row.confidence),
        };
        by_character
            .entry(row.character)
            .or_default()
            .push(component);
    }

    Ok(target
        .chars()
        .filter_map(|character| {
            let components = by_character.remove(&character.to_string())?;
            Some(Decomposition::new(character.to_string(), components))
        })
        .collect())
}

/// The project's dictionary words, how often this project uses each, and
/// whether the learner has reviewed it here.
///
/// Rows without an occurrence do not appear: the dictionary page is built
/// from the material, and a word that no paste brought in has nothing to be a
/// foothold for.
async fn candidates(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<Vec<CandidateRow>, StoreError> {
    let rows = sqlx::query_as!(
        CandidateRow,
        r#"SELECT w.id AS word_id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  count(o.sentence_id) AS "occurrences!",
                  EXISTS (
                      SELECT 1 FROM cards c
                      WHERE c.user_id = p.owner_id AND c.word_id = w.id
                        AND c.last_review IS NOT NULL
                  ) AS "known!"
           FROM project_words pw
           JOIN projects p ON p.id = pw.project_id
           JOIN words w ON w.id = pw.word_id
           LEFT JOIN word_occurrences o
                  ON o.project_id = pw.project_id AND o.word_id = pw.word_id
                 AND o.dump_id IN (SELECT id FROM dumps WHERE unloaded_at IS NULL)
           WHERE pw.project_id = $1 AND p.owner_id = $2 AND pw.retired_at IS NULL
           GROUP BY w.id, p.owner_id
           ORDER BY w.hanzi ASC"#,
        project_id,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}
