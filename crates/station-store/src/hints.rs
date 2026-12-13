//! Dialogue difficulty hints: what an opt-in analysis of the learner's own
//! conversation suspected they struggled with.
//!
//! A hint is not an assessment. It never becomes a `reviews` row, never
//! changes a card's FSRS state, and never counts as an error, a lapse or a
//! retention failure. It is a prior for the order new words are introduced in,
//! and it fades as real reviews arrive.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

/// One word the dialogue analysis may attach a hint to: the words this
/// dialogue actually used.
#[derive(Clone, Debug, PartialEq)]
pub struct HintTarget {
    pub word_id: Uuid,
    pub hanzi: String,
}

/// One hint the pipeline validated and wants stored.
#[derive(Clone, Debug, PartialEq)]
pub struct WordHintDraft {
    pub word_id: Uuid,
    pub signal: String,
    pub confidence: f64,
    pub evidence: String,
}

/// A hint as the agent page reads it, joined onto the dictionary entry.
#[derive(Clone, Debug, serde::Serialize)]
pub struct WordHint {
    pub word_id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub signal: String,
    pub confidence: f64,
    pub evidence: String,
    pub created_at: DateTime<Utc>,
}

/// The words one dialogue used, which are the only words a hint may name.
///
/// Validating against the dump rather than the whole project is deliberate:
/// a word the model invents but that another loading happened to harvest is
/// still an invention about this conversation.
pub async fn dump_hint_targets(
    pool: &PgPool,
    owner_id: Uuid,
    dump_id: Uuid,
) -> Result<Vec<HintTarget>, StoreError> {
    let targets = sqlx::query_as!(
        HintTarget,
        r#"SELECT DISTINCT w.id AS word_id, w.hanzi
           FROM word_occurrences o
           JOIN words w ON w.id = o.word_id
           JOIN projects p ON p.id = o.project_id
           WHERE o.dump_id = $1 AND p.owner_id = $2
           ORDER BY w.hanzi"#,
        dump_id,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(targets)
}

/// Stores validated hints for one dialogue. Returns how many rows landed.
///
/// The insert re-checks ownership, the dump's project and the word's presence
/// in the dump, so a caller cannot attach a hint to somebody else's word. A
/// repeated analysis of the same dump leaves the existing hint alone
/// (`ON CONFLICT DO NOTHING`).
pub async fn insert_hints(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    dump_id: Uuid,
    drafts: &[WordHintDraft],
) -> Result<u64, StoreError> {
    let mut inserted = 0u64;
    for draft in drafts {
        if !draft.confidence.is_finite() || !(0.0..=1.0).contains(&draft.confidence) {
            continue;
        }
        let affected = sqlx::query!(
            r#"INSERT INTO word_hints
                   (owner_id, project_id, word_id, dump_id, signal, confidence, evidence)
               SELECT p.owner_id, p.id, w.id, d.id, $4, $5, $6
               FROM projects p
               JOIN dumps d ON d.id = $3 AND d.project_id = p.id
               JOIN words w ON w.id = $2 AND w.owner_id = p.owner_id
               WHERE p.id = $1 AND p.owner_id = $7
                 AND EXISTS (SELECT 1 FROM word_occurrences o
                             WHERE o.dump_id = d.id AND o.word_id = w.id)
               ON CONFLICT (project_id, word_id, dump_id) DO NOTHING"#,
            project_id,
            draft.word_id,
            dump_id,
            draft.signal,
            draft.confidence,
            draft.evidence,
            owner_id
        )
        .execute(pool)
        .await?
        .rows_affected();
        inserted += affected;
    }
    Ok(inserted)
}

/// A project's hints, strongest first, for the agent page's separate
/// "suspected difficult" list. None of these counts as a review anywhere.
pub async fn project_hints(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    limit: i64,
) -> Result<Vec<WordHint>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let hints = sqlx::query_as!(
        WordHint,
        r#"SELECT h.word_id, w.hanzi, w.pinyin, w.gloss, h.signal, h.confidence,
                  h.evidence, h.created_at
           FROM word_hints h
           JOIN words w ON w.id = h.word_id
           JOIN projects p ON p.id = h.project_id
           WHERE h.project_id = $1 AND p.owner_id = $2 AND h.owner_id = $2
           ORDER BY h.confidence DESC, h.created_at DESC, w.hanzi ASC
           LIMIT $3"#,
        project_id,
        owner_id,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(hints)
}
