//! Dictionary pages: the words one load brought in, or a project's whole
//! vocabulary, each with how often the text uses it. Both are the caller's
//! own material: a dump or project id from another account is simply absent.
//!
//! A load can be unloaded and restored. Unloading retires the memberships only
//! that load keeps alive and hides its sentences; the words, the dictionary
//! entries and every card and review survive, which is what makes the restore
//! exact.

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

/// One word as a dictionary page shows it.
#[derive(Clone, Debug, serde::Serialize)]
pub struct DictionaryWord {
    pub word_id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    pub occurrences: i64,
}

/// What a load page says about its dump.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Load {
    pub dump_id: Uuid,
    pub project_id: Uuid,
    pub project_name: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// When the load was unloaded, if it is. Its page stays readable and its
    /// words stay in the history either way.
    pub unloaded_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// What an unload or a restore did.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct LoadChange {
    pub dump_id: Uuid,
    pub project_id: Uuid,
    /// The load's state afterwards: unloaded, or loaded again.
    pub unloaded: bool,
    /// The lines the load holds, hidden or shown again by the change.
    pub sentences: i64,
    /// Memberships retired or brought back by this call. A second identical
    /// call changes nothing and reports zero.
    pub words: i64,
    /// The owner's cards that left or rejoined the project's queue: the
    /// words with a card that the change made non-trainable, or trainable
    /// again.
    pub cards: i64,
}

/// One dump and the project it went into, when the owner of the project is
/// the caller.
pub async fn load(
    pool: &PgPool,
    owner_id: Uuid,
    dump_id: Uuid,
) -> Result<Option<Load>, StoreError> {
    let load = sqlx::query_as!(
        Load,
        r#"SELECT d.id AS dump_id, d.project_id, p.name AS "project_name!", d.created_at,
                  d.unloaded_at
           FROM dumps d JOIN projects p ON p.id = d.project_id
           WHERE d.id = $1 AND p.owner_id = $2"#,
        dump_id,
        owner_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(load)
}

/// Takes a load out of its project without deleting anything: its sentences
/// and words stay readable, and the memberships it alone keeps alive retire.
///
/// A word another loaded dump in the project also holds keeps its membership;
/// the person's cards and reviews are never touched, so a restore brings back
/// exactly what was there. Idempotent: a second call changes nothing and
/// reports zeros. The load must belong to the caller's project, or it looks
/// missing.
pub async fn unload_dump(
    pool: &PgPool,
    owner_id: Uuid,
    dump_id: Uuid,
) -> Result<LoadChange, StoreError> {
    let mut tx = pool.begin().await?;
    let dump = sqlx::query!(
        r#"SELECT d.id, d.project_id, d.unloaded_at
           FROM dumps d JOIN projects p ON p.id = d.project_id
           WHERE d.id = $1 AND p.owner_id = $2
           FOR UPDATE OF d"#,
        dump_id,
        owner_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(StoreError::NoDump(dump_id))?;

    if dump.unloaded_at.is_none() {
        sqlx::query!(
            "UPDATE dumps SET unloaded_at = now() WHERE id = $1",
            dump_id
        )
        .execute(&mut *tx)
        .await?;
    }

    // A membership retires only when no *other* loaded dump in the project
    // still holds the word, and only when this dump is one of the loads that
    // put it there. Retiring an already retired row would inflate the count
    // on a repeated unload.
    let changed = sqlx::query!(
        r#"WITH retired AS (
               UPDATE project_words pw
               SET retired_at = now()
               WHERE pw.project_id = $1 AND pw.retired_at IS NULL
                 AND EXISTS (SELECT 1 FROM word_occurrences o
                             WHERE o.dump_id = $2 AND o.word_id = pw.word_id)
                 AND NOT EXISTS (
                     SELECT 1 FROM word_occurrences o
                     JOIN dumps d ON d.id = o.dump_id
                     WHERE o.project_id = pw.project_id
                       AND o.word_id = pw.word_id
                       AND o.dump_id <> $2
                       AND d.unloaded_at IS NULL)
               RETURNING pw.word_id
           )
           SELECT (SELECT COUNT(*) FROM retired) AS "words!",
                  (SELECT COUNT(*) FROM cards c
                   JOIN retired r ON r.word_id = c.word_id
                   WHERE c.user_id = $3) AS "cards!""#,
        dump.project_id,
        dump_id,
        owner_id
    )
    .fetch_one(&mut *tx)
    .await?;

    let sentences = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM sentences WHERE dump_id = $1"#,
        dump_id
    )
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(LoadChange {
        dump_id,
        project_id: dump.project_id,
        unloaded: true,
        sentences,
        words: changed.words,
        cards: changed.cards,
    })
}

/// Puts an unloaded load back: the dump is loaded again and every membership
/// it can now justify is active.
///
/// Reviews, cards and words were never removed, so the restore is the
/// inverse of the unload by construction. Idempotent: restoring a loaded
/// load changes nothing and reports zeros.
pub async fn restore_dump(
    pool: &PgPool,
    owner_id: Uuid,
    dump_id: Uuid,
) -> Result<LoadChange, StoreError> {
    let mut tx = pool.begin().await?;
    let dump = sqlx::query!(
        r#"SELECT d.id, d.project_id, d.unloaded_at
           FROM dumps d JOIN projects p ON p.id = d.project_id
           WHERE d.id = $1 AND p.owner_id = $2
           FOR UPDATE OF d"#,
        dump_id,
        owner_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(StoreError::NoDump(dump_id))?;

    if dump.unloaded_at.is_some() {
        sqlx::query!("UPDATE dumps SET unloaded_at = NULL WHERE id = $1", dump_id)
            .execute(&mut *tx)
            .await?;
    }

    // Only the memberships this dump can justify come back: a word in a
    // still-unloaded load stays retired until that one is restored too.
    let changed = sqlx::query!(
        r#"WITH restored AS (
               UPDATE project_words pw
               SET retired_at = NULL
               WHERE pw.project_id = $1 AND pw.retired_at IS NOT NULL
                 AND EXISTS (
                     SELECT 1 FROM word_occurrences o
                     JOIN dumps d ON d.id = o.dump_id
                     WHERE o.project_id = pw.project_id
                       AND o.word_id = pw.word_id
                       AND o.dump_id = $2
                       AND d.unloaded_at IS NULL)
               RETURNING pw.word_id
           )
           SELECT (SELECT COUNT(*) FROM restored) AS "words!",
                  (SELECT COUNT(*) FROM cards c
                   JOIN restored r ON r.word_id = c.word_id
                   WHERE c.user_id = $3) AS "cards!""#,
        dump.project_id,
        dump_id,
        owner_id
    )
    .fetch_one(&mut *tx)
    .await?;

    let sentences = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM sentences WHERE dump_id = $1"#,
        dump_id
    )
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(LoadChange {
        dump_id,
        project_id: dump.project_id,
        unloaded: false,
        sentences,
        words: changed.words,
        cards: changed.cards,
    })
}

/// The words one load added, how often that load uses each.
pub async fn words_of_dump(
    pool: &PgPool,
    owner_id: Uuid,
    dump_id: Uuid,
) -> Result<Vec<DictionaryWord>, StoreError> {
    let words = sqlx::query_as!(
        DictionaryWord,
        r#"SELECT w.id AS word_id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  count(*) AS "occurrences!"
           FROM word_occurrences o
           JOIN words w ON w.id = o.word_id
           JOIN projects p ON p.id = o.project_id
           WHERE o.dump_id = $1 AND p.owner_id = $2
           GROUP BY w.id
           ORDER BY count(*) DESC, w.hanzi ASC"#,
        dump_id,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// The words a project actively holds, how often its loaded text uses each.
///
/// The dictionary is the membership: a word an unload retired is not in it,
/// and a word that came in only from a load that is now unloaded counts zero
/// occurrences. A word two loads share is listed once.
pub async fn words_of_project(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<Vec<DictionaryWord>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let words = sqlx::query_as!(
        DictionaryWord,
        r#"SELECT w.id AS word_id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  count(o.sentence_id) AS "occurrences!"
           FROM project_words pw
           JOIN words w ON w.id = pw.word_id
           JOIN projects p ON p.id = pw.project_id
           LEFT JOIN word_occurrences o
                  ON o.project_id = pw.project_id AND o.word_id = pw.word_id
                 AND o.dump_id IN (SELECT id FROM dumps WHERE unloaded_at IS NULL)
           WHERE pw.project_id = $1 AND p.owner_id = $2 AND pw.retired_at IS NULL
           GROUP BY w.id
           ORDER BY w.hsk_level ASC NULLS LAST, w.hanzi ASC"#,
        project_id,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}
