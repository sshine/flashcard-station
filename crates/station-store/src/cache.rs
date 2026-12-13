//! The shared dictionary cache: what the model said a word means, kept for
//! every user.
//!
//! This table is deliberately not owned. It holds only synthetic dictionary
//! data — pinyin, a gloss, a character class, an HSK level — and no user,
//! project, sentence or occurrence, so two people harvesting the same word
//! pay the gateway once. The per-user dictionary stays the record of what a
//! user actually harvested; this is a lookup that seeds it.
//!
//! Traditional and simplified words are the same word written two ways, so
//! `lookup_key` folds both sides. An exact match wins; a folded one is used
//! only when it names exactly one row, because 發 and 髮 both fold to 发 and
//! giving one the other's gloss is worse than asking again.

use sqlx::PgPool;

use crate::{StoreError, lookup_key};

/// One cached dictionary entry.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CachedWord {
    pub hanzi: String,
    pub pinyin: String,
    pub gloss: String,
    pub char_class: String,
    pub hsk_level: Option<i16>,
}

/// The cache's entry for a word, exact form first and an unambiguous folded
/// form second.
pub async fn cached_word(pool: &PgPool, hanzi: &str) -> Result<Option<CachedWord>, StoreError> {
    let exact = sqlx::query_as!(
        CachedWord,
        r#"SELECT hanzi, pinyin, gloss, char_class, hsk_level
           FROM dictionary_cache WHERE hanzi = $1"#,
        hanzi
    )
    .fetch_optional(pool)
    .await?;
    if exact.is_some() {
        return Ok(exact);
    }

    let folded = lookup_key(hanzi);
    let candidates = sqlx::query_as!(
        CachedWord,
        r#"SELECT hanzi, pinyin, gloss, char_class, hsk_level
           FROM dictionary_cache WHERE folded = $1 LIMIT 2"#,
        folded.as_ref()
    )
    .fetch_all(pool)
    .await?;
    Ok(match candidates.len() {
        1 => candidates.into_iter().next(),
        // Two rows that fold together cannot say which word was asked for.
        _ => None,
    })
}

/// Stores what the model answered, under the exact hanzi the user's word is
/// written with: the next user who harvests that word hits it exactly.
///
/// An existing row is refreshed rather than duplicated. The same lookup may
/// legitimately produce a slightly different gloss, and the newest answer is
/// the one a later reader asked for.
pub async fn cache_word(
    pool: &PgPool,
    hanzi: &str,
    pinyin: &str,
    gloss: &str,
    char_class: &str,
    hsk_level: Option<i16>,
) -> Result<(), StoreError> {
    let folded = lookup_key(hanzi);
    sqlx::query!(
        r#"INSERT INTO dictionary_cache (hanzi, folded, pinyin, gloss, char_class, hsk_level)
           VALUES ($1, $2, $3, $4, $5, $6)
           ON CONFLICT (hanzi) DO UPDATE
           SET folded = EXCLUDED.folded, pinyin = EXCLUDED.pinyin,
               gloss = EXCLUDED.gloss, char_class = EXCLUDED.char_class,
               hsk_level = EXCLUDED.hsk_level"#,
        hanzi,
        folded.as_ref(),
        pinyin,
        gloss,
        char_class,
        hsk_level
    )
    .execute(pool)
    .await?;
    Ok(())
}
