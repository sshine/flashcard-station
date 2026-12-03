//! Dictionary pages: the words one load brought in, or a project's whole
//! vocabulary, each with how often the text uses it.

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

/// One word as a dictionary page shows it.
#[derive(Clone, Debug, serde::Serialize)]
pub struct DictionaryWord {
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
}

/// One dump and the project it went into.
pub async fn load(pool: &PgPool, dump_id: Uuid) -> Result<Option<Load>, StoreError> {
    let load = sqlx::query_as!(
        Load,
        r#"SELECT d.id AS dump_id, d.project_id, p.name AS "project_name!", d.created_at
           FROM dumps d JOIN projects p ON p.id = d.project_id
           WHERE d.id = $1"#,
        dump_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(load)
}

/// The words one load added, how often that load uses each.
pub async fn words_of_dump(
    pool: &PgPool,
    dump_id: Uuid,
) -> Result<Vec<DictionaryWord>, StoreError> {
    let words = sqlx::query_as!(
        DictionaryWord,
        r#"SELECT w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  count(*) AS "occurrences!"
           FROM word_occurrences o JOIN words w ON w.id = o.word_id
           WHERE o.dump_id = $1
           GROUP BY w.id
           ORDER BY count(*) DESC, w.hanzi ASC"#,
        dump_id
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// The words a project has harvested, how often the project uses each.
pub async fn words_of_project(
    pool: &PgPool,
    project_id: Uuid,
) -> Result<Vec<DictionaryWord>, StoreError> {
    let words = sqlx::query_as!(
        DictionaryWord,
        r#"SELECT w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  count(*) AS "occurrences!"
           FROM word_occurrences o JOIN words w ON w.id = o.word_id
           WHERE o.project_id = $1
           GROUP BY w.id
           ORDER BY w.hsk_level ASC NULLS LAST, w.hanzi ASC"#,
        project_id
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}
