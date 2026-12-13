//! What the agent-tutor pages quote: a project's sentences, its words, and
//! the HSK levels its vocabulary lands at.
//!
//! These feed the dynamically generated conversational-partner prompt, which
//! is why they return plain rows rather than training state: an LLM visiting
//! the page wants material, not a spaced-repetition schedule. Every query is
//! scoped to the signed-in owner, because these pages are no longer public.

use uuid::Uuid;

use crate::StoreError;
use crate::model::{Sentence, Word};
use sqlx::PgPool;

/// How many distinct words a project actively holds.
pub async fn word_count(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<i64, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let count = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM project_words pw
           JOIN projects p ON p.id = pw.project_id
           WHERE pw.project_id = $1 AND p.owner_id = $2 AND pw.retired_at IS NULL"#,
        project_id,
        owner_id
    )
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// How many sentence lines a project's loaded dumps hold.
pub async fn sentence_count(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<i64, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let count = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM sentences s
           JOIN dumps d ON d.id = s.dump_id
           JOIN projects p ON p.id = d.project_id
           WHERE d.project_id = $1 AND p.owner_id = $2 AND d.unloaded_at IS NULL"#,
        project_id,
        owner_id
    )
    .fetch_one(pool)
    .await?;
    Ok(count)
}

/// A project's vocabulary, dictionary entries first, easiest level first.
///
/// This is the "base vocabulary extended by the project's material" that the
/// tutor prompt is built from, so unenriched words are skipped: a tutor told
/// to use a word should also be told what it means.
pub async fn project_words(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    limit: i64,
) -> Result<Vec<Word>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let words = sqlx::query_as!(
        Word,
        r#"SELECT w.id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level
           FROM project_words pw
           JOIN words w ON w.id = pw.word_id
           JOIN projects p ON p.id = pw.project_id
           WHERE pw.project_id = $1 AND p.owner_id = $2
             AND pw.retired_at IS NULL AND w.pinyin IS NOT NULL
           ORDER BY w.hsk_level ASC NULLS LAST, w.hanzi ASC LIMIT $3"#,
        project_id,
        owner_id,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// A project's sentences, the most recent loaded dump first, lines in order.
pub async fn project_sentences(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    limit: i64,
) -> Result<Vec<Sentence>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let sentences = sqlx::query_as!(
        Sentence,
        r#"SELECT s.id, s.dump_id, s.position, s.text
           FROM sentences s
           JOIN dumps d ON d.id = s.dump_id
           JOIN projects p ON p.id = d.project_id
           WHERE d.project_id = $1 AND p.owner_id = $2 AND d.unloaded_at IS NULL
           ORDER BY d.created_at DESC, s.position ASC LIMIT $3"#,
        project_id,
        owner_id,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(sentences)
}

/// One bar of the HSK histogram: how many of the project's words sit at a
/// level. NULL is the bucket for words the enrichment could not place.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct HskBucket {
    pub hsk_level: Option<i16>,
    pub words: i64,
}

/// The distribution of the project's vocabulary across HSK levels.
///
/// What the tutor prompt infers a level from, when the student has not said
/// one: teach at the level the material mostly lives.
pub async fn hsk_histogram(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<Vec<HskBucket>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let buckets = sqlx::query_as!(
        HskBucket,
        r#"SELECT w.hsk_level, COUNT(*) AS "words!"
           FROM project_words pw
           JOIN words w ON w.id = pw.word_id
           JOIN projects p ON p.id = pw.project_id
           WHERE pw.project_id = $1 AND p.owner_id = $2 AND pw.retired_at IS NULL
           GROUP BY w.hsk_level ORDER BY w.hsk_level ASC NULLS LAST"#,
        project_id,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(buckets)
}
