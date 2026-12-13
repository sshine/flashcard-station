//! Store tests for the agent page's "Words to emphasise" list: the ranking
//! rule, the cap, the empty case and the owner boundary.
//!
//! They need a Postgres, like `owners.rs`; without `STATION_TEST_DATABASE_URL`
//! they skip, which is how `just ci` stays offline. `just test-db` runs them.
#![allow(clippy::expect_used)]

use std::collections::HashMap;

use chrono::{Duration, Utc};
use station_srs::{Parameters, Rating, Scheduler};
use station_store::{
    SlicedDump, SlicedSentence, create_project, index_dump, list_projects, sign_in,
    struggled_words, update_word_dictionary, words_of_project,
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

/// Indexes the words as one sentence, gives each a dictionary entry, and
/// answers hanzi to word id.
async fn seed_words(
    pool: &station_store::Pool,
    owner_id: Uuid,
    project_id: Uuid,
    hanzi: &[&str],
) -> HashMap<String, Uuid> {
    let text = format!("{}。", hanzi.join("，"));
    let sliced = SlicedDump {
        sentences: vec![SlicedSentence {
            text: text.clone(),
            words: hanzi.iter().map(|word| (*word).to_owned()).collect(),
        }],
    };
    index_dump(pool, owner_id, project_id, &text, &sliced, false)
        .await
        .expect("index the words");
    let mut ids = HashMap::new();
    for word in words_of_project(pool, owner_id, project_id)
        .await
        .expect("the project's dictionary")
    {
        update_word_dictionary(
            pool,
            owner_id,
            word.word_id,
            &format!("pin-{}", word.hanzi),
            &format!("gloss-{}", word.hanzi),
            "noun",
            Some(3),
        )
        .await
        .expect("the word's dictionary entry");
        ids.insert(word.hanzi, word.word_id);
    }
    ids
}

async fn review(
    pool: &station_store::Pool,
    owner_id: Uuid,
    project_id: Uuid,
    word_id: Uuid,
    rating: Rating,
    at: chrono::DateTime<Utc>,
    scheduler: &Scheduler,
) {
    station_store::review_word(pool, owner_id, project_id, word_id, rating, at, scheduler)
        .await
        .expect("review the word");
}

async fn set_card(
    pool: &station_store::Pool,
    owner_id: Uuid,
    word_id: Uuid,
    difficulty: f64,
    due: chrono::DateTime<Utc>,
) {
    sqlx::query("UPDATE cards SET difficulty = $3, due = $4 WHERE user_id = $1 AND word_id = $2")
        .bind(owner_id)
        .bind(word_id)
        .bind(difficulty)
        .bind(due)
        .execute(pool)
        .await
        .expect("set the card's tie-break fields");
}

/// Again outranks Hard at the same age, a recent review outranks an old one,
/// and ties fall to difficulty, then due, then hanzi. The cap cuts the tail.
#[tokio::test]
async fn struggled_words_rank_by_signal_recency_and_stable_ties() {
    let Some(pool) = pool().await else {
        skipped("the struggled-word ranking");
        return;
    };
    let user = sign_in(&pool, &unique("struggled"), None, None)
        .await
        .expect("sign in");
    let project = list_projects(&pool, user.id)
        .await
        .expect("the default project")[0]
        .id;
    let words = seed_words(
        &pool,
        user.id,
        project,
        &["重", "近", "同", "难", "旧", "并一", "并二", "并三", "并四"],
    )
    .await;
    let scheduler = Scheduler::new(Parameters::fsrs6(), 0.9).expect("scheduler");
    let now = Utc::now();
    let days = |n: i64| now - Duration::days(n);

    // Two Again reviews, and a single Again that is newer.
    review(
        &pool,
        user.id,
        project,
        words["重"],
        Rating::Again,
        days(2),
        &scheduler,
    )
    .await;
    review(
        &pool,
        user.id,
        project,
        words["重"],
        Rating::Again,
        days(1),
        &scheduler,
    )
    .await;
    review(
        &pool,
        user.id,
        project,
        words["近"],
        Rating::Again,
        days(1),
        &scheduler,
    )
    .await;
    // The same age as 难's Hard, so the rating alone decides.
    review(
        &pool,
        user.id,
        project,
        words["同"],
        Rating::Again,
        days(2),
        &scheduler,
    )
    .await;
    review(
        &pool,
        user.id,
        project,
        words["难"],
        Rating::Hard,
        days(2),
        &scheduler,
    )
    .await;
    // Inside the window but much older than the rest.
    review(
        &pool,
        user.id,
        project,
        words["旧"],
        Rating::Again,
        days(25),
        &scheduler,
    )
    .await;

    // Four one-Hard words whose scores tie exactly; the tie-breaks order them.
    for word in ["并一", "并二", "并三", "并四"] {
        review(
            &pool,
            user.id,
            project,
            words[word],
            Rating::Hard,
            days(1),
            &scheduler,
        )
        .await;
    }
    set_card(&pool, user.id, words["并一"], 5.0, now + Duration::days(5)).await;
    set_card(&pool, user.id, words["并二"], 8.0, now + Duration::days(3)).await;
    set_card(&pool, user.id, words["并三"], 8.0, now + Duration::days(2)).await;
    set_card(&pool, user.id, words["并四"], 8.0, now + Duration::days(2)).await;

    let since = now - Duration::days(30);
    let ranked = struggled_words(&pool, user.id, project, since, 20)
        .await
        .expect("the struggled words");
    let order: Vec<&str> = ranked.iter().map(|word| word.hanzi.as_str()).collect();
    assert_eq!(
        order,
        ["重", "近", "同", "并三", "并四", "并二", "并一", "难", "旧"],
        "recency weights the score, rating breaks its ties, then difficulty, due and hanzi"
    );

    let heavy = &ranked[0];
    assert_eq!(heavy.again, 2);
    assert_eq!(heavy.hard, 0);
    assert_eq!(heavy.reviews, 2);
    assert_eq!(heavy.last_rating, 1);
    assert_eq!(heavy.hsk_level, Some(3));
    assert_eq!(heavy.pinyin.as_deref(), Some("pin-重"));
    assert_eq!(heavy.gloss.as_deref(), Some("gloss-重"));
    assert!(heavy.stability > 0.0);
    assert!(heavy.difficulty > 0.0);
    assert!(
        (heavy.last_reviewed_at - days(1)).num_seconds().abs() < 60,
        "the latest review is the one that happened yesterday"
    );

    let capped = struggled_words(&pool, user.id, project, since, 3)
        .await
        .expect("the capped list");
    assert_eq!(
        capped
            .iter()
            .map(|word| word.hanzi.as_str())
            .collect::<Vec<_>>(),
        ["重", "近", "同"],
        "the cap keeps the strongest signal"
    );

    // A window that contains no review leaves the section empty, not an error.
    assert!(
        struggled_words(&pool, user.id, project, now - Duration::hours(12), 20)
            .await
            .expect("a window with no reviews")
            .is_empty(),
        "every seeded review is older than twelve hours"
    );
}

/// A word rated Good is not a struggle, and a project with no reviews at all
/// answers with an empty list.
#[tokio::test]
async fn a_good_review_or_an_untrained_project_yields_nothing() {
    let Some(pool) = pool().await else {
        skipped("the empty struggled-word cases");
        return;
    };
    let user = sign_in(&pool, &unique("calm"), None, None)
        .await
        .expect("sign in");
    let project = list_projects(&pool, user.id)
        .await
        .expect("the default project")[0]
        .id;
    let words = seed_words(&pool, user.id, project, &["好词"]).await;
    let scheduler = Scheduler::new(Parameters::fsrs6(), 0.9).expect("scheduler");
    let now = Utc::now();
    review(
        &pool,
        user.id,
        project,
        words["好词"],
        Rating::Good,
        now,
        &scheduler,
    )
    .await;

    assert!(
        struggled_words(&pool, user.id, project, now - Duration::days(30), 12)
            .await
            .expect("the project's struggled words")
            .is_empty(),
        "a Good review is not a struggle"
    );

    let fresh = create_project(&pool, user.id, &unique("Fresh"))
        .await
        .expect("a project with no material");
    assert!(
        struggled_words(&pool, user.id, fresh.id, now - Duration::days(30), 12)
            .await
            .expect("the empty project")
            .is_empty()
    );
}

/// Another owner's project id is missing, and their reviews never leak into
/// the caller's empty project.
#[tokio::test]
async fn struggled_words_are_owner_scoped() {
    let Some(pool) = pool().await else {
        skipped("the struggled-word owner boundary");
        return;
    };
    let alice = sign_in(&pool, &unique("alice-struggle"), None, None)
        .await
        .expect("sign alice in");
    let bob = sign_in(&pool, &unique("bob-struggle"), None, None)
        .await
        .expect("sign bob in");
    let alice_project = list_projects(&pool, alice.id)
        .await
        .expect("alice's projects")[0]
        .id;
    let bob_project = list_projects(&pool, bob.id).await.expect("bob's projects")[0].id;
    let words = seed_words(&pool, alice.id, alice_project, &["难词"]).await;
    let scheduler = Scheduler::new(Parameters::fsrs6(), 0.9).expect("scheduler");
    let now = Utc::now();
    review(
        &pool,
        alice.id,
        alice_project,
        words["难词"],
        Rating::Again,
        now,
        &scheduler,
    )
    .await;

    assert!(
        struggled_words(&pool, bob.id, alice_project, now - Duration::days(30), 12)
            .await
            .is_err(),
        "alice's project is missing to bob"
    );
    assert!(
        struggled_words(&pool, bob.id, bob_project, now - Duration::days(30), 12)
            .await
            .expect("bob's own empty project")
            .is_empty(),
        "bob's page never quotes alice's review"
    );
}
