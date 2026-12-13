//! Store tests for the holdout evaluation (#16): the stratified pool, its
//! stability, the queue exclusion, probe tagging and the comparison.
//!
//! They need a Postgres, like `owners.rs`; without `STATION_TEST_DATABASE_URL`
//! they skip, which is how `just ci` stays offline. `just test-db` runs them.
#![allow(clippy::expect_used)]

use std::collections::HashSet;

use chrono::{Duration, Utc};
use station_store::{
    HoldoutItem, ensure_holdout, holdout_report, is_holdout, probe_queue, record_probe, sign_in,
};
use uuid::Uuid;

async fn pool() -> Option<station_store::Pool> {
    let url = std::env::var("STATION_TEST_DATABASE_URL").ok()?;
    let pool = station_store::connect(&url, 4).await.ok()?;
    station_store::migrate(&pool).await.ok()?;
    Some(pool)
}

fn skipped(what: &str) {
    eprintln!("skipping {what}: set STATION_TEST_DATABASE_URL (just test-db)");
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", Uuid::new_v4().simple())
}

/// An account with its "Main" and `count` words, one occurrence each, HSK
/// levels cycling through 1..=6 so every stratum is populated.
async fn seeded_account(
    pool: &station_store::Pool,
    count: i32,
) -> (station_store::User, Uuid, Vec<Uuid>) {
    let user = sign_in(pool, &unique("holdout"), None, None)
        .await
        .expect("sign in");
    let project = station_store::list_projects(pool, user.id)
        .await
        .expect("the default project")
        .into_iter()
        .next()
        .expect("sign-in creates a Main");

    let dump = sqlx::query_scalar!(
        "INSERT INTO dumps (project_id, content) VALUES ($1, '') RETURNING id",
        project.id
    )
    .fetch_one(pool)
    .await
    .expect("a dump");
    let sentence = sqlx::query_scalar!(
        "INSERT INTO sentences (dump_id, position, text) VALUES ($1, 0, '') RETURNING id",
        dump
    )
    .fetch_one(pool)
    .await
    .expect("a sentence");

    let mut words = Vec::with_capacity(count as usize);
    for index in 0..count {
        let word_id = sqlx::query_scalar!(
            "INSERT INTO words (owner_id, hanzi, hsk_level)
             VALUES ($1, $2, $3) RETURNING id",
            user.id,
            unique(&format!("词{index}")),
            i16::try_from(index % 6 + 1).expect("an HSK level")
        )
        .fetch_one(pool)
        .await
        .expect("a word");
        sqlx::query!(
            "INSERT INTO word_occurrences
                 (sentence_id, dump_id, project_id, word_id, position)
             VALUES ($1, $2, $3, $4, $5)",
            sentence,
            dump,
            project.id,
            word_id,
            index + 1
        )
        .execute(pool)
        .await
        .expect("an occurrence");
        sqlx::query!(
            "INSERT INTO project_words (project_id, word_id, first_dump_id)
             VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
            project.id,
            word_id,
            dump
        )
        .execute(pool)
        .await
        .expect("a project membership");
        words.push(word_id);
    }
    (user, project.id, words)
}

fn ids(items: &[HoldoutItem]) -> HashSet<Uuid> {
    items.iter().map(|item| item.word_id).collect()
}

/// The pool is 50–100, stratified on HSK, drawn once, and stable when the
/// algorithm or the seed changes. The queue never shows one of its words.
#[tokio::test]
async fn the_pool_is_stratified_frozen_and_never_queued() {
    let Some(pool) = pool().await else {
        skipped("the holdout pool");
        return;
    };
    let (user, project, words) = seeded_account(&pool, 300).await;

    let first = ensure_holdout(&pool, user.id, "fsrs6", "test-version", 42)
        .await
        .expect("draw the pool");
    // 300 untrained words: a fifth is 60, inside the 50–100 band.
    assert_eq!(first.len(), 60, "the target size is one fifth, 50..=100");
    let strata: HashSet<&str> = first.iter().map(|item| item.stratum.as_str()).collect();
    for level in 1..=6 {
        assert!(
            strata.contains(format!("hsk-{level}").as_str()),
            "stratum hsk-{level} was sampled"
        );
    }
    for item in &first {
        assert_eq!(item.algorithm, "fsrs6");
        assert_eq!(item.frequency, 1, "every seeded word occurs once");
        assert!(item.contaminated_at.is_none());
    }
    let pool_ids = ids(&first);
    assert!(pool_ids.iter().all(|word| words.contains(word)));

    // Another algorithm, another seed: the pool is untouched. This is the
    // "switching algorithms changes the queue, not the holdout" rule.
    let second = ensure_holdout(&pool, user.id, "components", "test-version", 99)
        .await
        .expect("the same pool");
    assert_eq!(ids(&second), pool_ids);
    assert!(
        second.iter().all(|item| item.algorithm == "fsrs6"),
        "the assignment's algorithm is provenance, not the active one"
    );

    // The new pile excludes every held-out word.
    let new = station_store::new_words(&pool, user.id, project, 1000)
        .await
        .expect("the new pile");
    assert_eq!(new.len(), 300 - 60);
    assert!(
        new.iter().all(|word| !pool_ids.contains(&word.word_id)),
        "no held-out word is offered as new"
    );

    // A card that somehow predates the assignment is filtered from the due
    // queue as well. The database does not know it is a mistake; the queue
    // still refuses to show it.
    let held_out = *pool_ids.iter().next().expect("a held-out word");
    let ordinary = *words
        .iter()
        .find(|word| !pool_ids.contains(word))
        .expect("a word outside the pool");
    let due = Utc::now() - Duration::days(1);
    for word_id in [held_out, ordinary] {
        sqlx::query!(
            "INSERT INTO cards (user_id, project_id, word_id, stability, difficulty, due)
             VALUES ($1, $2, $3, 1, 5, $4)",
            user.id,
            project,
            word_id,
            due
        )
        .execute(&pool)
        .await
        .expect("a stale card");
    }
    let due_cards = station_store::due_cards(&pool, user.id, project, Utc::now(), 100)
        .await
        .expect("the due queue");
    assert_eq!(due_cards.len(), 1, "the stale held-out card is invisible");
    assert_eq!(due_cards[0].word_id, ordinary);

    assert!(is_holdout(&pool, user.id, held_out).await.expect("held"));
    assert!(
        !is_holdout(&pool, user.id, ordinary)
            .await
            .expect("not held")
    );
}

/// A second learner gets their own pool from the same seed; word ids are
/// per-owner, so the samples do not meet.
#[tokio::test]
async fn a_new_learner_gets_a_new_stratified_pool() {
    let Some(pool) = pool().await else {
        skipped("a new learner's pool");
        return;
    };
    let (alice, _, alice_words) = seeded_account(&pool, 120).await;
    let (bob, _, bob_words) = seeded_account(&pool, 120).await;

    let alice_pool = ensure_holdout(&pool, alice.id, "fsrs6", "test", 7)
        .await
        .expect("alice's pool");
    let bob_pool = ensure_holdout(&pool, bob.id, "fsrs6", "test", 7)
        .await
        .expect("bob's pool");
    // 120 / 5 = 24, so the floor of 50 applies.
    assert_eq!(alice_pool.len(), 50);
    assert_eq!(bob_pool.len(), 50);
    assert!(ids(&alice_pool).is_disjoint(&ids(&bob_pool)));
    let alice_set: HashSet<Uuid> = alice_words.iter().copied().collect();
    let bob_set: HashSet<Uuid> = bob_words.iter().copied().collect();
    assert!(ids(&alice_pool).is_subset(&alice_set));
    assert!(ids(&bob_pool).is_subset(&bob_set));
}

/// A probe is a review with `is_probe`, no card and no memory; ordinary
/// retention, daily counts, streaks and the scheduler's stats cannot see it.
#[tokio::test]
async fn probes_are_tagged_and_excluded_from_ordinary_statistics() {
    let Some(pool) = pool().await else {
        skipped("probe tagging");
        return;
    };
    let (user, project, _words) = seeded_account(&pool, 60).await;
    let items = ensure_holdout(&pool, user.id, "fsrs6", "test", 16)
        .await
        .expect("a pool");
    assert_eq!(items.len(), 50);
    let held_out = items[0].word_id;

    let now = Utc::now();
    // Pretend the pool was drawn two days ago, so the day-1 probe is due.
    sqlx::query!(
        "UPDATE holdout_items SET assigned_at = $3
         WHERE owner_id = $1 AND word_id = $2",
        user.id,
        held_out,
        now - Duration::days(2)
    )
    .execute(&pool)
    .await
    .expect("backdate the assignment");

    let queue = probe_queue(&pool, user.id, now, 100).await.expect("probes");
    let due = queue
        .iter()
        .find(|probe| probe.word_id == held_out)
        .expect("the backdated item is due");
    assert_eq!(due.probe_day, 1);

    let before = station_store::statistics(&pool, user.id, now)
        .await
        .expect("statistics");
    assert_eq!(before.totals.reviews, 0);

    let outcome = record_probe(
        &pool,
        user.id,
        held_out,
        station_srs::Rating::Good,
        now,
        "fsrs6",
        "test-version",
    )
    .await
    .expect("record the probe");
    assert_eq!(outcome.probe_day, 1);
    assert!((outcome.elapsed_days - 2.0).abs() < 0.01);
    assert_eq!(outcome.next_day, Some(3));

    let review = sqlx::query!(
        r#"SELECT is_probe, card_id, stability, difficulty, probe_day,
                  elapsed_days, rating, algorithm, algorithm_version
           FROM reviews WHERE owner_id = $1 AND word_id = $2"#,
        user.id,
        held_out
    )
    .fetch_one(&pool)
    .await
    .expect("the probe row");
    assert!(review.is_probe);
    assert_eq!(review.card_id, None);
    assert_eq!(review.stability, None);
    assert_eq!(review.difficulty, None);
    assert_eq!(review.probe_day, Some(1));
    assert_eq!(review.rating, 3, "Good is FSRS grade 3");
    assert_eq!(review.algorithm.as_deref(), Some("fsrs6"));
    assert_eq!(review.algorithm_version.as_deref(), Some("test-version"));

    // The day-3 probe is not due yet, and a duplicate cannot be recorded.
    assert!(
        !probe_queue(&pool, user.id, now, 100)
            .await
            .expect("probes again")
            .iter()
            .any(|probe| probe.word_id == held_out),
        "the item waits for its next fixed interval"
    );
    assert!(matches!(
        record_probe(
            &pool,
            user.id,
            held_out,
            station_srs::Rating::Good,
            now,
            "fsrs6",
            "test-version",
        )
        .await,
        Err(station_store::StoreError::NoDueProbe(_))
    ));

    // Ordinary statistics do not move: no review count, no day, no streak.
    let after = station_store::statistics(&pool, user.id, now)
        .await
        .expect("statistics after");
    assert_eq!(after.totals.reviews, 0);
    assert!(after.daily.iter().all(|day| day.reviews == 0));
    assert_eq!(after.streak.current, 0);
    assert_eq!(after.streak.longest, 0);
    let training = station_store::stats(&pool, user.id, project, now)
        .await
        .expect("project stats");
    assert_eq!(training.reviews, 0);

    // No card was created, so the scheduler has no memory to step.
    let cards = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "cards!" FROM cards c
           JOIN projects p ON p.id = c.project_id
           WHERE p.owner_id = $1"#,
        user.id
    )
    .fetch_one(&pool)
    .await
    .expect("card count");
    assert_eq!(cards, 0);

    // Contamination stops the probe and leaves the item out of the analysis.
    assert!(
        station_store::contaminate(&pool, user.id, held_out)
            .await
            .expect("contaminate")
    );
    assert!(
        !station_store::contaminate(&pool, user.id, held_out)
            .await
            .expect("contaminate once")
    );
    assert!(
        !probe_queue(&pool, user.id, now, 100)
            .await
            .expect("probes after contamination")
            .iter()
            .any(|probe| probe.word_id == held_out)
    );
}

/// The report with a fixed, hand-inserted history: exact counts, a Wilson
/// interval, a positive difference, and the minimum-n guard on both sides.
#[tokio::test]
async fn the_report_counts_a_fixed_history_and_refuses_a_thin_sample() {
    let Some(pool) = pool().await else {
        skipped("the holdout report");
        return;
    };
    let (user, _project, words) = seeded_account(&pool, 200).await;
    let items = ensure_holdout(&pool, user.id, "fsrs6", "test-version", 42)
        .await
        .expect("a pool");
    assert_eq!(items.len(), 50);
    let now = Utc::now();
    let version = "test-version";

    // Five day-30 probes: enough to have a rate, not enough for a claim.
    for item in items.iter().take(5) {
        insert_probe(&pool, user.id, item.word_id, 3, 30, now, version).await;
    }
    let thin = holdout_report(&pool, user.id, now)
        .await
        .expect("a thin report");
    let day_30 = interval(&thin, 30);
    assert_eq!(day_30.holdout.n, 5);
    assert_eq!(day_30.holdout.recalled, 5);
    assert!(!day_30.enough);
    assert_eq!(day_30.difference_pp, None);
    assert!(!thin.enough);
    assert!(
        thin.note.contains("not enough data"),
        "note was {:?}",
        thin.note
    );

    // Complete the history: day 30 has 20 of 40 recalled in each arm. The
    // trained arm is 40 cards with a 31-day gap and one review each.
    for (index, item) in items.iter().take(40).enumerate() {
        let rating = if index < 20 { 3 } else { 1 };
        sqlx::query!(
            "DELETE FROM reviews WHERE owner_id = $1 AND word_id = $2",
            user.id,
            item.word_id
        )
        .execute(&pool)
        .await
        .expect("clear the thin history");
        insert_probe(&pool, user.id, item.word_id, rating, 30, now, version).await;
    }
    let trained_words: Vec<Uuid> = words
        .iter()
        .copied()
        .filter(|word| !items.iter().any(|item| item.word_id == *word))
        .take(40)
        .collect();
    for (index, word_id) in trained_words.iter().enumerate() {
        let recall = if index < 10 { 3 } else { 1 };
        insert_trained_pair(&pool, user.id, *word_id, recall, now).await;
    }

    let report = holdout_report(&pool, user.id, now)
        .await
        .expect("the full report");
    assert_eq!(report.pool_size, 50);
    assert_eq!(report.contaminated, 0);
    assert_eq!(report.seed, Some(42));
    assert_eq!(report.algorithm.as_deref(), Some("fsrs6"));
    assert_eq!(
        report.probe_algorithms,
        vec!["fsrs6 test-version".to_owned()],
        "the probe records are segmentable by algorithm and version"
    );

    let day_30 = interval(&report, 30);
    assert_eq!(day_30.holdout.n, 40);
    assert_eq!(day_30.holdout.recalled, 20);
    assert!((day_30.holdout.rate.expect("a rate") - 0.5).abs() < 1e-9);
    assert_eq!(day_30.trained.n, 40);
    assert_eq!(day_30.trained.recalled, 10);
    assert!((day_30.trained.rate.expect("a rate") - 0.25).abs() < 1e-9);
    assert!(day_30.enough);
    let difference = day_30.difference_pp.expect("a difference");
    assert!(
        (difference - 25.0).abs() < 1e-9,
        "difference was {difference}"
    );
    assert!(
        day_30.difference_ci_low_pp.expect("a lower bound") > 0.0,
        "a 25-point gap over 40 per arm excludes zero"
    );
    assert!(day_30.difference_ci_high_pp.expect("an upper bound") < 100.0);
    let expected_h = 2.0 * ((0.5f64).sqrt().asin() - (0.25f64).sqrt().asin());
    assert!((day_30.cohens_h.expect("an effect size") - expected_h).abs() < 1e-9);
    assert!(report.enough);
    assert!(
        report.note.starts_with("association only"),
        "note was {:?}",
        report.note
    );

    // The thin day-1 arm is still descriptive only, and the empty account is
    // a pool-less "not enough data", not a zero rate.
    let day_1 = interval(&report, 1);
    assert!(!day_1.enough);
    assert_eq!(day_1.difference_pp, None);

    let empty_user = sign_in(&pool, &unique("empty"), None, None)
        .await
        .expect("an empty account");
    let empty = holdout_report(&pool, empty_user.id, now)
        .await
        .expect("an empty report");
    assert_eq!(empty.pool_size, 0);
    assert!(!empty.enough);
    assert!(empty.note.contains("not enough data"));
    assert!(
        empty
            .intervals
            .iter()
            .all(|interval| interval.holdout.n == 0)
    );
}

fn interval(report: &station_store::HoldoutReport, day: i32) -> &station_store::IntervalComparison {
    report
        .intervals
        .iter()
        .find(|interval| interval.day == day)
        .expect("every configured interval is present")
}

async fn insert_probe(
    pool: &station_store::Pool,
    owner_id: Uuid,
    word_id: Uuid,
    rating: i16,
    day: i16,
    now: chrono::DateTime<Utc>,
    version: &str,
) {
    sqlx::query!(
        r#"INSERT INTO reviews
               (owner_id, word_id, card_id, project_id, rating, reviewed_at,
                stability, difficulty, is_probe, probe_day, elapsed_days,
                algorithm, algorithm_version)
           VALUES ($1, $2, NULL, NULL, $3, $4, NULL, NULL, TRUE, $5, $6,
                   'fsrs6', $7)"#,
        owner_id,
        word_id,
        rating,
        now,
        day,
        f64::from(day),
        version
    )
    .execute(pool)
    .await
    .expect("a probe row");
}

/// A card with one review 31 days ago and one now: the second falls in the
/// day-30 bin, and the first has no elapsed interval and is excluded.
async fn insert_trained_pair(
    pool: &station_store::Pool,
    owner_id: Uuid,
    word_id: Uuid,
    rating: i16,
    now: chrono::DateTime<Utc>,
) {
    let project = sqlx::query_scalar!(
        r#"SELECT p.id FROM projects p
           WHERE p.owner_id = $1 ORDER BY p.created_at LIMIT 1"#,
        owner_id
    )
    .fetch_one(pool)
    .await
    .expect("the owner's project");
    let card = sqlx::query_scalar!(
        "INSERT INTO cards (user_id, project_id, word_id, stability, difficulty, due)
         VALUES ($1, $2, $3, 1, 5, $4) RETURNING id",
        owner_id,
        project,
        word_id,
        now
    )
    .fetch_one(pool)
    .await
    .expect("a card");
    for (reviewed_at, rating) in [(now - Duration::days(31), 3i16), (now, rating)] {
        sqlx::query!(
            "INSERT INTO reviews
                 (card_id, project_id, owner_id, word_id, rating, reviewed_at,
                  stability, difficulty)
             VALUES ($1, $2, $3, $4, $5, $6, 1, 5)",
            card,
            project,
            owner_id,
            word_id,
            rating,
            reviewed_at
        )
        .execute(pool)
        .await
        .expect("a trained review");
    }
}
