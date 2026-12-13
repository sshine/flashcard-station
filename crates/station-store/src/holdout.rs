//! The holdout: a frozen sample of a learner's words that no queue may teach,
//! the probe schedule that tests it, and the comparison between trained and
//! held-out recall.
//!
//! The pool is drawn once, stratified by HSK level (or by a frequency band
//! where the lookup had no level), and keyed by `(owner, word)` so switching
//! an algorithm cannot reshuffle it. Probes are real reviews tagged
//! `is_probe`: they carry no card and no FSRS memory, and every ordinary
//! retention, lapse and streak query ignores them.
//!
//! The arithmetic is deliberately small and explicit — Wilson intervals for
//! each arm and a Newcombe difference interval — so the numbers on the
//! statistics screen can be checked by hand and no chart or statistics crate
//! is a dependency.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;
use station_srs::Rating;

/// The fixed probe intervals, in days. Day 30 is the pre-registered primary
/// endpoint; day 60 is the durability check; the rest are descriptive.
pub const PROBE_DAYS: [i32; 6] = [1, 3, 7, 14, 30, 60];

/// The interval the recommendation turns on. `docs/srs-comparison.md` fixes it
/// before the first probe.
pub const PRIMARY_DAY: i32 = 30;

/// A pool is at least this big, so the primary endpoint can reach the
/// minimum sample of [`ANALYSIS_MIN_N`] without every item being probed.
pub const HOLDOUT_MIN: i64 = 50;

/// And never larger than this: a large holdout would take too much of the
/// deck away from the thing being evaluated.
pub const HOLDOUT_MAX: i64 = 100;

/// Below this many observations in either arm, an interval says "not enough
/// data" instead of quoting a rate. Thirty is the protocol's fixed floor.
pub const ANALYSIS_MIN_N: i64 = 30;

/// The algorithm id the pool and probes are labelled with until a scheduler
/// switch is wired through. The label is a parameter on every store call, so
/// switching it later never changes the pool.
pub const DEFAULT_ALGORITHM: &str = "fsrs6";

/// The service's seed. It is recorded on every pool item, so a pool can be
/// reproduced from the database alone, and tests pass their own.
pub const DEFAULT_SEED: i64 = 16;

/// The 95% normal deviate, for Wilson intervals.
const Z_95: f64 = 1.959_963_984_540_054;

/// One held-out word: the sample membership and the stratum it came from.
#[derive(Clone, Debug, serde::Serialize)]
pub struct HoldoutItem {
    pub word_id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub hsk_level: Option<i16>,
    pub stratum: String,
    pub frequency: i32,
    pub algorithm: String,
    pub assigned_at: DateTime<Utc>,
    pub contaminated_at: Option<DateTime<Utc>>,
}

/// One probe the queue owes: the word, and the fixed interval it is due at.
#[derive(Clone, Debug, serde::Serialize)]
pub struct ProbeItem {
    pub word_id: Uuid,
    pub hanzi: String,
    pub pinyin: Option<String>,
    pub gloss: Option<String>,
    pub char_class: Option<String>,
    pub hsk_level: Option<i16>,
    /// The nominal interval this probe belongs to: 1, 3, 7, 14, 30 or 60.
    pub probe_day: i16,
    /// When the interval became due (assignment plus `probe_day`).
    pub due_at: DateTime<Utc>,
}

/// What recording one probe did.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct ProbeOutcome {
    pub probe_day: i16,
    /// Days since the previous probe (or assignment for the first one). The
    /// nominal interval and the observed one are both kept: a late probe is
    /// data, not something to round away.
    pub elapsed_days: f64,
    pub next_day: Option<i16>,
    pub next_due: Option<DateTime<Utc>>,
}

/// One arm's recall at one interval: the count, the rate and its Wilson 95%
/// interval. `rate` is `None` when the arm has no observation, so a caller
/// cannot mistake an empty cell for 0%.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct Recall {
    pub n: i64,
    pub recalled: i64,
    pub rate: Option<f64>,
    pub ci_low: Option<f64>,
    pub ci_high: Option<f64>,
}

impl Recall {
    fn from_counts(n: i64, recalled: i64) -> Self {
        if n <= 0 {
            return Recall::default();
        }
        let rate = recalled as f64 / n as f64;
        let (ci_low, ci_high) = wilson(recalled, n);
        Recall {
            n,
            recalled,
            rate: Some(rate),
            ci_low: Some(ci_low),
            ci_high: Some(ci_high),
        }
    }
}

/// Trained against held-out recall at one fixed interval.
///
/// `difference_pp = holdout - trained`, in percentage points. It is `None`
/// unless both arms reach [`ANALYSIS_MIN_N`]; so are the interval and the
/// effect size. The effect size is Cohen's *h*, which is comparable across
/// proportions near 0 and 1 where a raw difference is not.
#[derive(Clone, Debug, Serialize)]
pub struct IntervalComparison {
    pub day: i32,
    pub holdout: Recall,
    pub trained: Recall,
    pub difference_pp: Option<f64>,
    pub difference_ci_low_pp: Option<f64>,
    pub difference_ci_high_pp: Option<f64>,
    pub cohens_h: Option<f64>,
    pub enough: bool,
}

/// The whole comparison, as `/api/holdout` answers it and the statistics
/// screen prints it.
#[derive(Clone, Debug, Serialize)]
pub struct HoldoutReport {
    pub pool_size: i64,
    pub contaminated: i64,
    pub seed: Option<i64>,
    pub algorithm: Option<String>,
    /// Distinct `algorithm version` pairs seen in probes. More than one means
    /// the run crossed a version boundary and the segments must not be
    /// pooled.
    pub probe_algorithms: Vec<String>,
    pub intervals: Vec<IntervalComparison>,
    pub primary_day: i32,
    /// Whether the primary endpoint has enough observations in both arms.
    pub enough: bool,
    pub note: String,
}

/// Draws the pool if the owner has none, then returns it.
///
/// Selection happens once. The advisory lock serialises two simultaneous
/// requests for the same owner, the `ON CONFLICT` makes a repeated draw a
/// no-op, and a pool that already exists is never touched — which is what
/// keeps it stable when the algorithm switches.
pub async fn ensure_holdout(
    pool: &PgPool,
    owner_id: Uuid,
    algorithm: &str,
    algorithm_version: &str,
    seed: i64,
) -> Result<Vec<HoldoutItem>, StoreError> {
    let mut tx = pool.begin().await?;
    // A per-owner lock, released with the transaction. `hashtextextended` is
    // the same function the selection orders by, so this needs no table.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(owner_id.to_string())
        .execute(&mut *tx)
        .await?;

    let existing = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "count!" FROM holdout_items WHERE owner_id = $1"#,
        owner_id
    )
    .fetch_one(&mut *tx)
    .await?;

    if existing == 0 {
        // Stratify on HSK. Words the lookup could not place fall back to
        // bands of their occurrence count, so an unranked dictionary still
        // yields a spread rather than an alphabetical slice. `rn / stratum_n`
        // is the word's quantile inside its stratum; taking the smallest
        // quantiles across strata is a proportional, deterministic sample.
        sqlx::query!(
            r#"WITH candidates AS (
                   SELECT w.id AS word_id,
                          COALESCE(o.n, 0)::integer AS frequency,
                          CASE
                            WHEN w.hsk_level IS NOT NULL
                              THEN 'hsk-' || w.hsk_level::text
                            WHEN COALESCE(o.n, 0) <= 1 THEN 'rare'
                            WHEN COALESCE(o.n, 0) <= 3 THEN 'uncommon'
                            WHEN COALESCE(o.n, 0) <= 10 THEN 'common'
                            ELSE 'frequent'
                          END AS stratum
                   FROM words w
                   LEFT JOIN (
                       SELECT word_id, COUNT(*) AS n
                       FROM word_occurrences
                       GROUP BY word_id
                   ) o ON o.word_id = w.id
                   WHERE w.owner_id = $1
                     AND NOT EXISTS (
                         SELECT 1 FROM cards c
                         JOIN projects p ON p.id = c.project_id
                         WHERE p.owner_id = $1 AND c.word_id = w.id)
                     AND NOT EXISTS (
                         SELECT 1 FROM holdout_items h
                         WHERE h.owner_id = $1 AND h.word_id = w.id)
               ),
               ranked AS (
                   SELECT word_id, frequency, stratum,
                          COUNT(*) OVER (PARTITION BY stratum) AS stratum_n,
                          ROW_NUMBER() OVER (
                              PARTITION BY stratum
                              ORDER BY hashtextextended(word_id::text, $3),
                                       word_id) AS rn
                   FROM candidates
               ),
               ordered AS (
                   SELECT r.word_id, r.frequency, r.stratum,
                          ROW_NUMBER() OVER (
                              ORDER BY r.rn::double precision / r.stratum_n,
                                       hashtextextended(r.word_id::text, $3)) AS overall_rn
                   FROM ranked r
               ),
               total AS (SELECT COUNT(*) AS n FROM candidates)
               INSERT INTO holdout_items
                   (owner_id, word_id, algorithm, algorithm_version,
                    stratum, frequency, seed)
               SELECT $1, r.word_id, $2, $4, r.stratum, r.frequency, $3
               FROM ordered r CROSS JOIN total t
               WHERE t.n >= $5
                 AND r.overall_rn <= LEAST($6, GREATEST($7, t.n / 5))
               ON CONFLICT (owner_id, word_id) DO NOTHING"#,
            owner_id,
            algorithm,
            seed,
            algorithm_version,
            HOLDOUT_MIN,
            HOLDOUT_MAX,
            HOLDOUT_MIN
        )
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    holdout_items(pool, owner_id).await
}

/// The owner's frozen pool, joined to the dictionary entry the probe screen
/// shows.
pub async fn holdout_items(pool: &PgPool, owner_id: Uuid) -> Result<Vec<HoldoutItem>, StoreError> {
    let items = sqlx::query_as!(
        HoldoutItem,
        r#"SELECT h.word_id, w.hanzi, w.pinyin, w.gloss, w.hsk_level,
                  h.stratum, h.frequency, h.algorithm, h.assigned_at,
                  h.contaminated_at
           FROM holdout_items h
           JOIN words w ON w.id = h.word_id
           WHERE h.owner_id = $1
           ORDER BY h.stratum, h.assigned_at, w.hanzi"#,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(items)
}

/// Whether one word is held out for its owner. The normal queue excludes
/// these rows; `#12` changes where the queue's owner comes from, not this
/// predicate.
pub async fn is_holdout(pool: &PgPool, owner_id: Uuid, word_id: Uuid) -> Result<bool, StoreError> {
    let held = sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM holdout_items
               WHERE owner_id = $1 AND word_id = $2
           ) AS "exists!""#,
        owner_id,
        word_id
    )
    .fetch_one(pool)
    .await?;
    Ok(held)
}

/// The probes whose fixed interval has arrived and that have not been
/// answered yet.
///
/// Each item is presented at the earliest unprobed interval it has reached;
/// if the learner missed day 1 and comes back on day 5, day 1 is still the
/// next probe, and its actual elapsed time is recorded when it is rated.
pub async fn probe_queue(
    pool: &PgPool,
    owner_id: Uuid,
    now: DateTime<Utc>,
    limit: i64,
) -> Result<Vec<ProbeItem>, StoreError> {
    let probes = sqlx::query_as!(
        ProbeItem,
        r#"SELECT h.word_id, w.hanzi, w.pinyin, w.gloss, w.char_class, w.hsk_level,
                  due.probe_day AS "probe_day!: i16",
                  h.assigned_at + make_interval(days => due.probe_day) AS "due_at!"
           FROM holdout_items h
           JOIN words w ON w.id = h.word_id
           JOIN LATERAL (
               SELECT d AS probe_day
               FROM unnest($2::integer[]) AS d
               WHERE h.assigned_at + make_interval(days => d) <= $3
                 AND NOT EXISTS (
                     SELECT 1 FROM reviews r
                     WHERE r.owner_id = h.owner_id AND r.word_id = h.word_id
                       AND r.is_probe AND r.probe_day = d)
               ORDER BY d
               LIMIT 1
           ) due ON TRUE
           WHERE h.owner_id = $1 AND h.contaminated_at IS NULL
           ORDER BY due.probe_day, hashtextextended(h.word_id::text, h.seed)
           LIMIT $4"#,
        owner_id,
        &PROBE_DAYS[..],
        now,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(probes)
}

/// Records one probe at the earliest interval that is due.
///
/// This is the only write path that touches `reviews` without a card. The
/// row carries `is_probe`, no FSRS memory and no project, and the database
/// check constraint refuses any other shape — so no ordinary query can count
/// it and no scheduler can read it back.
pub async fn record_probe(
    pool: &PgPool,
    owner_id: Uuid,
    word_id: Uuid,
    rating: Rating,
    now: DateTime<Utc>,
    algorithm: &str,
    algorithm_version: &str,
) -> Result<ProbeOutcome, StoreError> {
    let mut tx = pool.begin().await?;
    let item = sqlx::query!(
        r#"SELECT assigned_at FROM holdout_items
           WHERE owner_id = $1 AND word_id = $2 AND contaminated_at IS NULL"#,
        owner_id,
        word_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(item) = item else {
        return Err(StoreError::NotInHoldout(word_id));
    };

    let probe_day = sqlx::query_scalar!(
        r#"SELECT d AS "probe_day!"
           FROM unnest($3::integer[]) AS d
           WHERE $1::timestamptz + make_interval(days => d) <= $2
             AND NOT EXISTS (
                 SELECT 1 FROM reviews r
                 WHERE r.owner_id = $4 AND r.word_id = $5
                   AND r.is_probe AND r.probe_day = d)
           ORDER BY d
           LIMIT 1"#,
        item.assigned_at,
        now,
        &PROBE_DAYS[..],
        owner_id,
        word_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(probe_day) = probe_day else {
        return Err(StoreError::NoDueProbe(word_id));
    };

    let previous = sqlx::query_scalar!(
        r#"SELECT MAX(reviewed_at) AS "previous"
           FROM reviews
           WHERE owner_id = $1 AND word_id = $2 AND is_probe"#,
        owner_id,
        word_id
    )
    .fetch_one(&mut *tx)
    .await?;
    let since = previous.unwrap_or(item.assigned_at);
    let elapsed_days = ((now - since).num_minutes() as f64 / 1440.0).max(0.0);

    sqlx::query!(
        r#"INSERT INTO reviews
               (owner_id, word_id, card_id, project_id, rating, reviewed_at,
                stability, difficulty, is_probe, probe_day, elapsed_days,
                algorithm, algorithm_version)
           VALUES ($1, $2, NULL, NULL, $3, $4, NULL, NULL, TRUE, $5, $6,
                   $7, $8)"#,
        owner_id,
        word_id,
        i16::from(rating.grade()),
        now,
        i16::try_from(probe_day).unwrap_or_default(),
        elapsed_days,
        algorithm,
        algorithm_version
    )
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    let next_day = PROBE_DAYS
        .iter()
        .copied()
        .find(|day| *day > probe_day)
        .map(|day| i16::try_from(day).unwrap_or_default());
    let next_due = next_day.map(|day| item.assigned_at + chrono::Duration::days(i64::from(day)));
    Ok(ProbeOutcome {
        probe_day: i16::try_from(probe_day).unwrap_or_default(),
        elapsed_days,
        next_day,
        next_due,
    })
}

/// Marks a held-out word contaminated: it was scheduled, reviewed normally,
/// or the learner met it in a new paste. The analysis excludes it and reports
/// the count.
pub async fn contaminate(pool: &PgPool, owner_id: Uuid, word_id: Uuid) -> Result<bool, StoreError> {
    let result = sqlx::query!(
        r#"UPDATE holdout_items SET contaminated_at = now()
           WHERE owner_id = $1 AND word_id = $2 AND contaminated_at IS NULL"#,
        owner_id,
        word_id
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Trained against held-out recall at every fixed interval.
///
/// The trained arm is ordinary reviews binned by the days since that card's
/// previous review, into the probe intervals' bounds. It is descriptive: the
/// scheduler chose those items and those intervals, which is exactly why it
/// is not evidence for an algorithm (`docs/srs-comparison.md`, section 2).
/// The held-out arm is the only unconfounded measure.
pub async fn holdout_report(
    pool: &PgPool,
    owner_id: Uuid,
    _now: DateTime<Utc>,
) -> Result<HoldoutReport, StoreError> {
    let summary = sqlx::query!(
        r#"SELECT COUNT(*) AS "pool_size!",
                  COUNT(*) FILTER (WHERE contaminated_at IS NOT NULL)
                      AS "contaminated!",
                  MIN(seed) AS seed,
                  MIN(algorithm) AS algorithm
           FROM holdout_items
           WHERE owner_id = $1"#,
        owner_id
    )
    .fetch_one(pool)
    .await?;

    let probes = sqlx::query!(
        r#"SELECT r.probe_day AS "day!", COUNT(*) AS "n!",
                  COUNT(*) FILTER (WHERE r.rating > 1) AS "recalled!"
           FROM reviews r
           JOIN holdout_items h
             ON h.owner_id = r.owner_id AND h.word_id = r.word_id
           WHERE r.owner_id = $1 AND r.is_probe AND h.contaminated_at IS NULL
           GROUP BY r.probe_day"#,
        owner_id
    )
    .fetch_all(pool)
    .await?;

    // Only a repeat review has an elapsed interval; the first exposure is
    // not a retrieval and would inflate the trained arm.
    let trained = sqlx::query!(
        r#"WITH ordered AS (
               SELECT r.rating, r.card_id, r.reviewed_at,
                      r.reviewed_at - LAG(r.reviewed_at) OVER (
                          PARTITION BY r.card_id
                          ORDER BY r.reviewed_at) AS since
               FROM reviews r
               WHERE r.owner_id = $1 AND NOT r.is_probe
           ),
           binned AS (
               SELECT rating,
                      CASE
                        WHEN since <= interval '2 days' THEN 1
                        WHEN since <= interval '5 days' THEN 3
                        WHEN since <= interval '10 days' THEN 7
                        WHEN since <= interval '21 days' THEN 14
                        WHEN since <= interval '45 days' THEN 30
                        ELSE 60
                      END AS day
               FROM ordered
               WHERE since IS NOT NULL
           )
           SELECT day AS "day!", COUNT(*) AS "n!",
                  COUNT(*) FILTER (WHERE rating > 1) AS "recalled!"
           FROM binned
           GROUP BY day"#,
        owner_id
    )
    .fetch_all(pool)
    .await?;

    let probe_algorithms = sqlx::query_scalar!(
        r#"SELECT DISTINCT algorithm || ' ' || algorithm_version AS "segment!"
           FROM reviews
           WHERE owner_id = $1 AND is_probe
           ORDER BY 1"#,
        owner_id
    )
    .fetch_all(pool)
    .await?;

    let mut probe_counts: HashMap<i16, (i64, i64)> = HashMap::new();
    for row in probes {
        probe_counts.insert(row.day, (row.n, row.recalled));
    }
    let mut trained_counts: HashMap<i32, (i64, i64)> = HashMap::new();
    for row in trained {
        trained_counts.insert(row.day, (row.n, row.recalled));
    }

    let intervals: Vec<IntervalComparison> = PROBE_DAYS
        .iter()
        .map(|day| {
            let (holdout_n, holdout_k) = probe_counts
                .get(&i16::try_from(*day).unwrap_or_default())
                .copied()
                .unwrap_or((0, 0));
            let (trained_n, trained_k) = trained_counts.get(day).copied().unwrap_or((0, 0));
            let holdout = Recall::from_counts(holdout_n, holdout_k);
            let trained = Recall::from_counts(trained_n, trained_k);
            let enough = holdout_n >= ANALYSIS_MIN_N && trained_n >= ANALYSIS_MIN_N;
            let (difference_pp, difference_ci_low_pp, difference_ci_high_pp, cohens_h) =
                match (enough, holdout.rate, trained.rate) {
                    (true, Some(h), Some(t)) => {
                        let (holdout_low, holdout_high) = wilson(holdout_k, holdout_n);
                        let (trained_low, trained_high) = wilson(trained_k, trained_n);
                        let (low, high) = newcombe_difference(
                            h,
                            holdout_low,
                            holdout_high,
                            t,
                            trained_low,
                            trained_high,
                        );
                        (
                            Some((h - t) * 100.0),
                            Some(low * 100.0),
                            Some(high * 100.0),
                            Some(cohens_h(h, t)),
                        )
                    }
                    _ => (None, None, None, None),
                };
            IntervalComparison {
                day: *day,
                holdout,
                trained,
                difference_pp,
                difference_ci_low_pp,
                difference_ci_high_pp,
                cohens_h,
                enough,
            }
        })
        .collect();

    let primary = intervals
        .iter()
        .find(|interval| interval.day == PRIMARY_DAY)
        .cloned()
        .unwrap_or_else(|| IntervalComparison {
            day: PRIMARY_DAY,
            holdout: Recall::default(),
            trained: Recall::default(),
            difference_pp: None,
            difference_ci_low_pp: None,
            difference_ci_high_pp: None,
            cohens_h: None,
            enough: false,
        });

    let note = if summary.pool_size == 0 {
        format!(
            "not enough data: the holdout needs {HOLDOUT_MIN} untrained words before a pool can be drawn"
        )
    } else if !primary.enough {
        format!(
            "not enough data at day {PRIMARY_DAY}: {} held-out probes and {} trained reviews; {ANALYSIS_MIN_N} of each are required",
            primary.holdout.n, primary.trained.n
        )
    } else {
        "association only: the held-out items were probed at fixed intervals, but a single learner's before-and-after is not a causal estimate".to_owned()
    };

    Ok(HoldoutReport {
        pool_size: summary.pool_size,
        contaminated: summary.contaminated,
        seed: summary.seed,
        algorithm: summary.algorithm,
        probe_algorithms,
        intervals,
        primary_day: PRIMARY_DAY,
        enough: primary.enough,
        note,
    })
}

/// The Wilson score interval for a binomial proportion, at 95%.
///
/// It behaves at small n and at rates near 0 or 1, where the normal
/// approximation produces impossible bounds. `n` must be positive.
fn wilson(recalled: i64, n: i64) -> (f64, f64) {
    let n = n as f64;
    let p = recalled as f64 / n;
    let z2 = Z_95 * Z_95;
    let denominator = 1.0 + z2 / n;
    let center = (p + z2 / (2.0 * n)) / denominator;
    let half_width = Z_95 * ((p * (1.0 - p) / n + z2 / (4.0 * n * n)).sqrt()) / denominator;
    (
        (center - half_width).clamp(0.0, 1.0),
        (center + half_width).clamp(0.0, 1.0),
    )
}

/// Newcombe's hybrid score interval for the difference of two independent
/// proportions, at 95%.
///
/// The two arms share the interval schedule but not the items, so this is the
/// independent-proportions interval rather than a paired bootstrap. Its
/// bounds are the arms' own Wilson bounds plus the observed difference.
fn newcombe_difference(p1: f64, l1: f64, u1: f64, p2: f64, l2: f64, u2: f64) -> (f64, f64) {
    let difference = p1 - p2;
    let low = difference - ((p1 - l1).powi(2) + (u2 - p2).powi(2)).sqrt();
    let high = difference + ((u1 - p1).powi(2) + (p2 - l2).powi(2)).sqrt();
    (low, high)
}

/// Cohen's *h*: the arcsine-transformed difference of two proportions.
fn cohens_h(p1: f64, p2: f64) -> f64 {
    2.0 * (p1.sqrt().asin() - p2.sqrt().asin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wilson_brackets_the_rate_and_stays_inside_zero_and_one() {
        let (low, high) = wilson(20, 40);
        assert!(low < 0.5 && high > 0.5);
        assert!((low - 0.352).abs() < 0.002, "low was {low}");
        assert!((high - 0.648).abs() < 0.002, "high was {high}");

        // A perfect arm still has a lower bound below 1, and an empty arm is
        // never asked for an interval at all.
        let (low, high) = wilson(10, 10);
        assert!(low > 0.6 && low < 1.0);
        assert!((high - 1.0).abs() < 1e-9);
        assert_eq!(Recall::from_counts(0, 0), Recall::default());
    }

    #[test]
    fn a_clear_gap_has_an_interval_that_excludes_zero() {
        let (low, high) = newcombe_difference(0.5, 0.352, 0.648, 0.25, 0.141, 0.399);
        assert!(low > 0.0, "low was {low}");
        assert!(high < 1.0, "high was {high}");

        let interval = newcombe_difference(0.5, 0.4, 0.6, 0.5, 0.4, 0.6);
        assert!(interval.0 < 0.0 && interval.1 > 0.0, "a tie includes zero");
    }

    #[test]
    fn cohens_h_is_zero_for_equal_arms_and_signed_by_direction() {
        assert!(cohens_h(0.5, 0.5).abs() < 1e-12);
        assert!(cohens_h(0.6, 0.4) > 0.0);
        assert!(cohens_h(0.4, 0.6) < 0.0);
    }
}
