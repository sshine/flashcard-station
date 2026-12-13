//! The training queue: what is due, what is new, and what one self-assessment
//! does to a card.
//!
//! The FSRS math itself lives in station-srs; this is only the transaction
//! that reads a card's state, steps the scheduler, and writes it back with the
//! review logged — so a review either lands whole or not at all.

use chrono::{DateTime, TimeZone, Utc};
use uuid::Uuid;

use crate::StoreError;
use crate::model::{Card, WordWithCard};
use sqlx::PgPool;
use station_srs::{Elapsed, MemoryState, Rating, Scheduler};

/// What a review did: the card's new memory, and when it comes back.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct ReviewOutcome {
    pub stability: f64,
    pub difficulty: f64,
    /// Days until recall falls to the scheduler's requested retention. Sub-day
    /// means later today.
    pub interval_days: f64,
    pub next_due: DateTime<Utc>,
    /// True when this was the word's first review: the scheduler started a
    /// new memory rather than stepping an old one.
    pub was_new: bool,
}

/// The cards whose time has come, oldest due first.
///
/// The join carries the dictionary entry, because the back of the card is
/// pinyin and gloss, not just the hanzi the front shows.
pub async fn due_cards(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<WordWithCard>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let cards = sqlx::query_as!(
        WordWithCard,
        r#"SELECT w.id AS word_id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  c.id AS card_id, c.stability, c.difficulty
           FROM cards c
           JOIN words w ON w.id = c.word_id
           JOIN projects p ON p.id = c.project_id
           WHERE c.project_id = $1 AND p.owner_id = $2 AND c.due <= $3
           ORDER BY c.due ASC LIMIT $4"#,
        project_id,
        owner_id,
        now,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(cards)
}

/// Words this project has harvested that have no card yet: the new pile.
///
/// A word only becomes a card when a training session first shows it, which
/// is what "queueing" means here — indexing a movie does not immediately
/// flood the deck with its whole vocabulary.
pub async fn new_words(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    limit: i64,
) -> Result<Vec<WordWithCard>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let words = sqlx::query_as!(
        WordWithCard,
        r#"SELECT w.id AS word_id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  NULL::uuid AS card_id, NULL::float8 AS stability, NULL::float8 AS difficulty
           FROM words w
           JOIN projects p ON p.id = $1 AND p.owner_id = $2
           WHERE w.owner_id = p.owner_id
             AND EXISTS (SELECT 1 FROM word_occurrences o
                         WHERE o.project_id = p.id AND o.word_id = w.id)
             AND NOT EXISTS (SELECT 1 FROM cards c
                              WHERE c.project_id = p.id AND c.word_id = w.id)
           ORDER BY w.created_at ASC LIMIT $3"#,
        project_id,
        owner_id,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(words)
}

/// Applies one self-assessment to a word's card in a project.
///
/// The first review a word gets creates its card, from the scheduler's
/// first-rating state; every later one steps the memory by the days actually
/// elapsed. Both branches write the card and log the review in one commit.
pub async fn review_word(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    word_id: Uuid,
    rating: Rating,
    now: DateTime<Utc>,
    scheduler: &Scheduler,
) -> Result<ReviewOutcome, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    // A word from another owner's dictionary is not a word of this project,
    // even if a stale card somehow named it: refuse before the card write.
    let word_owned = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM words WHERE id = $1 AND owner_id = $2)
           AS "exists!""#,
        word_id,
        owner_id
    )
    .fetch_one(pool)
    .await?;
    if !word_owned {
        return Err(StoreError::NoWord(word_id));
    }
    let mut tx = pool.begin().await?;
    let card = sqlx::query_as!(
        Card,
        "SELECT id, project_id, word_id, stability, difficulty, due, last_review
         FROM cards WHERE project_id = $1 AND word_id = $2 FOR UPDATE",
        project_id,
        word_id
    )
    .fetch_optional(&mut *tx)
    .await?;

    let (outcome, card_id) = match card {
        Some(card) => {
            let elapsed = match card.last_review {
                Some(last) => {
                    let days = (now - last).num_minutes() as f64 / 1440.0;
                    // Whole days is what the model assumes; a fraction of a
                    // day rounds inside the scheduler, same day included.
                    Elapsed::Days(days.max(0.0))
                }
                None => Elapsed::SameDay,
            };
            let scheduling = scheduler.review(
                MemoryState {
                    stability: card.stability,
                    difficulty: card.difficulty,
                },
                rating,
                elapsed,
            );
            let outcome = ReviewOutcome {
                stability: scheduling.memory.stability,
                difficulty: scheduling.memory.difficulty,
                interval_days: scheduling.interval_days,
                next_due: due_at(now, scheduling.interval_days),
                was_new: false,
            };
            sqlx::query!(
                "UPDATE cards SET stability = $3, difficulty = $4, due = $5, last_review = $6
                 WHERE project_id = $1 AND word_id = $2",
                project_id,
                word_id,
                outcome.stability,
                outcome.difficulty,
                outcome.next_due,
                now
            )
            .execute(&mut *tx)
            .await?;
            (outcome, card.id)
        }
        None => {
            let scheduling = scheduler.first(rating);
            let outcome = ReviewOutcome {
                stability: scheduling.memory.stability,
                difficulty: scheduling.memory.difficulty,
                interval_days: scheduling.interval_days,
                next_due: due_at(now, scheduling.interval_days),
                was_new: true,
            };
            let card_id = sqlx::query_scalar!(
                "INSERT INTO cards (project_id, word_id, stability, difficulty, due, last_review)
                 VALUES ($1, $2, $3, $4, $5, $6) RETURNING id",
                project_id,
                word_id,
                outcome.stability,
                outcome.difficulty,
                outcome.next_due,
                now
            )
            .fetch_one(&mut *tx)
            .await?;
            (outcome, card_id)
        }
    };

    sqlx::query!(
        "INSERT INTO reviews (card_id, project_id, rating, reviewed_at, stability, difficulty)
         VALUES ($1, $2, $3, $4, $5, $6)",
        card_id,
        project_id,
        i16::from(rating.grade()),
        now,
        outcome.stability,
        outcome.difficulty
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(outcome)
}

/// A review's due date: `interval_days` from now. Whole days round, and
/// anything under a day stays fractional, so a word first rated Again — five
/// hours of stability — comes back later the same evening, not tomorrow.
fn due_at(now: DateTime<Utc>, interval_days: f64) -> DateTime<Utc> {
    let days = if interval_days < 1.0 {
        interval_days
    } else {
        interval_days.round()
    };
    Utc.timestamp_opt(now.timestamp() + (days * 86_400.0) as i64, 0)
        .single()
        .unwrap_or(now)
}

/// One number for every screen that wants to know how training is going.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct TrainingStats {
    pub words: i64,
    pub cards: i64,
    pub due: i64,
    pub reviews: i64,
}

/// Project-level counts, as the front page and the ingest report quote them.
pub async fn stats(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    now: DateTime<Utc>,
) -> Result<TrainingStats, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let stats = sqlx::query_as!(
        TrainingStats,
        r#"SELECT
             (SELECT COUNT(DISTINCT o.word_id) FROM word_occurrences o
              JOIN projects p ON p.id = o.project_id
              WHERE o.project_id = $1 AND p.owner_id = $2) AS "words!",
             (SELECT COUNT(*) FROM cards c JOIN projects p ON p.id = c.project_id
              WHERE c.project_id = $1 AND p.owner_id = $2) AS "cards!",
             (SELECT COUNT(*) FROM cards c JOIN projects p ON p.id = c.project_id
              WHERE c.project_id = $1 AND p.owner_id = $2 AND c.due <= $3) AS "due!",
             (SELECT COUNT(*) FROM reviews r JOIN cards c ON c.id = r.card_id
              JOIN projects p ON p.id = c.project_id
              WHERE c.project_id = $1 AND p.owner_id = $2) AS "reviews!""#,
        project_id,
        owner_id,
        now
    )
    .fetch_one(pool)
    .await?;
    Ok(stats)
}
