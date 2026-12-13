//! The training queue: what is due, what is new, and what one self-assessment
//! does to a card.
//!
//! A project's queue is its active memberships (`project_words`) joined to the
//! owner's cards: the card is the person's memory of the word, so a word
//! trained in one project is due, or known, in every other project that holds
//! it. Retiring a membership — an unload — takes the word out of this queue
//! without touching the memory.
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
///
/// The holdout hook: `holdout_items` excludes the owner's frozen pool from
/// every queue, for every algorithm. `#12` moves the owner from
/// `projects.owner_id` to the card; this predicate stays the same.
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
                  c.id AS card_id, c.stability, c.difficulty,
                  0.0::float8 AS "hint_confidence!",
                  (SELECT COUNT(*) FROM reviews r WHERE r.card_id = c.id) AS "real_reviews!"
           FROM project_words pw
           JOIN projects p ON p.id = pw.project_id
           JOIN words w ON w.id = pw.word_id
           JOIN cards c ON c.user_id = p.owner_id AND c.word_id = pw.word_id
           WHERE pw.project_id = $1 AND p.owner_id = $2 AND pw.retired_at IS NULL
             AND c.due <= $3
             AND NOT EXISTS (
                 SELECT 1 FROM holdout_items h
                 WHERE h.owner_id = p.owner_id AND h.word_id = c.word_id)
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

/// How many real reviews it takes for a dialogue hint's pull to reach zero.
///
/// Three is enough for the first ratings to say more than a guess from a
/// conversation, and few enough that a hint cannot outlive its welcome.
pub const HINT_DECAY_REVIEWS: f64 = 3.0;

/// A dialogue hint's weight in the new-word ordering.
///
/// The prior is the model's confidence, decayed linearly by the word's real
/// reviews: `confidence · max(0, 1 − reviews / N)`, with
/// [`HINT_DECAY_REVIEWS`] as N. At zero reviews the hint counts at full
/// confidence; after N reviews it is zero and real data owns the ordering.
/// A non-finite or out-of-range confidence contributes nothing.
///
/// Pure on purpose: the ordering can then be tested without a database, and
/// the same rule is the only thing the queue consults.
pub fn hint_weight(confidence: f64, real_reviews: i64) -> f64 {
    if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
        return 0.0;
    }
    let reviews = real_reviews.max(0) as f64;
    confidence * (1.0 - reviews / HINT_DECAY_REVIEWS).max(0.0)
}

/// Words this project holds that the owner has no card for yet: the new pile.
///
/// A word only becomes a card when a training session first shows it, which
/// is what "queueing" means here — indexing a movie does not immediately
/// flood the deck with its whole vocabulary. A word trained in another project
/// already has its card, so it is never new here.
///
/// Dialogue hints reorder the pile: a word the learner's own conversation
/// showed difficulty around comes first, weighted by the model's confidence
/// and decayed by how many real reviews the word already has
/// ([`hint_weight`]). Every word here has no card yet, so its real reviews are
/// zero and the hint is at full strength; once the word is trained it leaves
/// this pile, and after [`HINT_DECAY_REVIEWS`] reviews the weight is zero
/// either way. The limit is applied after the hint ordering, because a hint
/// may promote a word past the old SQL `LIMIT`.
pub async fn new_words(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    limit: i64,
) -> Result<Vec<WordWithCard>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let mut words = sqlx::query_as!(
        WordWithCard,
        r#"SELECT w.id AS word_id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  NULL::uuid AS card_id, NULL::float8 AS stability, NULL::float8 AS difficulty,
                  COALESCE((SELECT MAX(h.confidence) FROM word_hints h
                            WHERE h.project_id = p.id AND h.word_id = w.id),
                           0.0)::float8 AS "hint_confidence!",
                  0::bigint AS "real_reviews!"
           FROM project_words pw
           JOIN projects p ON p.id = pw.project_id
           JOIN words w ON w.id = pw.word_id
           WHERE pw.project_id = $1 AND p.owner_id = $2 AND pw.retired_at IS NULL
             AND NOT EXISTS (SELECT 1 FROM cards c
                             WHERE c.user_id = p.owner_id AND c.word_id = pw.word_id)
             AND NOT EXISTS (SELECT 1 FROM holdout_items h
                              WHERE h.owner_id = p.owner_id AND h.word_id = w.id)
           ORDER BY w.created_at ASC"#,
        project_id,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    // Stable: equal weights keep the harvested order the query produced.
    order_new_words(&mut words);
    words.truncate(limit.max(0) as usize);
    Ok(words)
}

/// Orders new words by their hint prior, strongest first. Stable, so words
/// without a hint keep the harvested order among themselves. The rule is
/// [`hint_weight`] and nothing else, which keeps the queue independent of the
/// database once the candidates are read.
fn order_new_words(words: &mut [WordWithCard]) {
    words.sort_by(|left, right| {
        hint_weight(right.hint_confidence, right.real_reviews)
            .total_cmp(&hint_weight(left.hint_confidence, left.real_reviews))
    });
}

/// Applies one self-assessment to a word's card, attributed to a project.
///
/// The review is only accepted for a word the project actively holds: a
/// retired membership is not trainable, and another owner's word is not this
/// project's word. The card itself is the owner's memory, keyed by owner and
/// word, so the first review in any project creates it and every later one
/// steps the same memory — from whichever project asks. Both branches write
/// the card and log the review, with the project, in one commit.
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
    // A word the project does not actively hold — retired by an unload, or
    // another owner's word behind a stale id — is not trainable here: refuse
    // before the card write.
    let member = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM project_words pw
               JOIN projects p ON p.id = pw.project_id
               WHERE pw.project_id = $1 AND p.owner_id = $2
                 AND pw.word_id = $3 AND pw.retired_at IS NULL
           ) AS "exists!""#,
        project_id,
        owner_id,
        word_id
    )
    .fetch_one(pool)
    .await?;
    if !member {
        return Err(StoreError::NoWord(word_id));
    }
    let mut tx = pool.begin().await?;
    let card = sqlx::query_as!(
        Card,
        "SELECT id, user_id, project_id, word_id, stability, difficulty, due, last_review
         FROM cards WHERE user_id = $1 AND word_id = $2 FOR UPDATE",
        owner_id,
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
                 WHERE user_id = $1 AND word_id = $2",
                owner_id,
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
                r#"INSERT INTO cards
                       (user_id, project_id, word_id, stability, difficulty, due, last_review)
                   VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING id"#,
                owner_id,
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
        "INSERT INTO reviews
             (card_id, project_id, owner_id, word_id, rating, reviewed_at,
              stability, difficulty)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        card_id,
        project_id,
        owner_id,
        word_id,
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
             (SELECT COUNT(*) FROM project_words pw
              JOIN projects p ON p.id = pw.project_id
              WHERE pw.project_id = $1 AND p.owner_id = $2
                AND pw.retired_at IS NULL) AS "words!",
             (SELECT COUNT(*) FROM project_words pw
              JOIN projects p ON p.id = pw.project_id
              JOIN cards c ON c.user_id = p.owner_id AND c.word_id = pw.word_id
              WHERE pw.project_id = $1 AND p.owner_id = $2
                AND pw.retired_at IS NULL) AS "cards!",
             (SELECT COUNT(*) FROM project_words pw
              JOIN projects p ON p.id = pw.project_id
              JOIN cards c ON c.user_id = p.owner_id AND c.word_id = pw.word_id
              WHERE pw.project_id = $1 AND p.owner_id = $2
                AND pw.retired_at IS NULL AND c.due <= $3
                AND NOT EXISTS (SELECT 1 FROM holdout_items h
                                WHERE h.owner_id = p.owner_id
                                  AND h.word_id = c.word_id)) AS "due!",
             (SELECT COUNT(*) FROM reviews r
              JOIN projects p ON p.id = r.project_id
              WHERE r.project_id = $1 AND p.owner_id = $2
                AND NOT r.is_probe) AS "reviews!""#,
        project_id,
        owner_id,
        now
    )
    .fetch_one(pool)
    .await?;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::float_cmp)]

    use super::{HINT_DECAY_REVIEWS, hint_weight, order_new_words};
    use crate::model::WordWithCard;

    fn word(hanzi: &str, hint_confidence: f64, real_reviews: i64) -> WordWithCard {
        WordWithCard {
            word_id: uuid::Uuid::new_v4(),
            hanzi: hanzi.to_owned(),
            pinyin: None,
            gloss: None,
            char_class: None,
            hsk_level: None,
            card_id: None,
            stability: None,
            difficulty: None,
            hint_confidence,
            real_reviews,
        }
    }

    /// The shape of the rule: full confidence at cold start, linear decay,
    /// and exactly zero once the declared number of reviews has arrived.
    #[test]
    fn a_hint_decays_to_zero_after_n_real_reviews() {
        let confidence = 0.8;
        assert_eq!(hint_weight(confidence, 0), confidence);
        assert!(hint_weight(confidence, 1) < confidence);
        assert!(hint_weight(confidence, 1) > hint_weight(confidence, 2));
        assert!((hint_weight(confidence, 2) - confidence / 3.0).abs() < 1e-12);
        assert_eq!(hint_weight(confidence, HINT_DECAY_REVIEWS as i64), 0.0);
        assert_eq!(hint_weight(confidence, 99), 0.0);
        assert_eq!(hint_weight(1.0, 0), 1.0);
        assert_eq!(hint_weight(0.0, 0), 0.0);
    }

    #[test]
    fn an_invalid_confidence_weighs_nothing() {
        assert_eq!(hint_weight(f64::NAN, 0), 0.0);
        assert_eq!(hint_weight(f64::INFINITY, 0), 0.0);
        assert_eq!(hint_weight(-0.5, 0), 0.0);
        assert_eq!(hint_weight(1.5, 0), 0.0);
        assert_eq!(hint_weight(0.5, -4), 0.5);
    }

    /// Cold start: a hinted word jumps words harvested earlier, strongest
    /// confidence first; the unhinted remainder keeps its original order.
    #[test]
    fn a_hint_promotes_a_new_word_and_ties_keep_the_harvested_order() {
        let mut words = vec![
            word("early", 0.0, 0),
            word("hinted低", 0.4, 0),
            word("middle", 0.0, 0),
            word("hinted高", 0.9, 0),
        ];
        order_new_words(&mut words);
        let order: Vec<&str> = words.iter().map(|word| word.hanzi.as_str()).collect();
        assert_eq!(order, ["hinted高", "hinted低", "early", "middle"]);
    }

    /// Once the word has enough real reviews its hint weighs nothing, so it
    /// keeps the position the real data leaves it in.
    #[test]
    fn a_decayed_hint_no_longer_reorders_anything() {
        let mut words = vec![word("early", 0.0, 0), word("was_hinted", 0.9, 3)];
        order_new_words(&mut words);
        assert_eq!(words[0].hanzi, "early");
    }
}
