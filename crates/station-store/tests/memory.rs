//! Store tests for per-user word memory, project membership, and unloading a
//! load. They need a Postgres; `just test-db` drops a throwaway one and runs
//! them single-threaded. Without `STATION_TEST_DATABASE_URL` they skip, so
//! `just ci` stays offline.
//!
//! Every test signs in its own account, so one database serves all of them
//! without the projects colliding.
#![allow(clippy::expect_used)]

use station_srs::{Parameters, Rating, Scheduler};
use station_store::{
    SlicedDump, SlicedSentence, create_project, due_cards, index_dump, list_projects, new_words,
    review_word, sign_in, stats, unload_dump, word_count, words_of_project,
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

/// One dump with one sentence holding the given words, in order.
fn sentence(words: &[&str]) -> SlicedDump {
    SlicedDump {
        sentences: vec![SlicedSentence {
            text: format!("我{}。", words.join("")),
            words: words.iter().map(|word| (*word).to_owned()).collect(),
        }],
    }
}

fn scheduler() -> Scheduler {
    Scheduler::new(Parameters::fsrs6(), 0.9).expect("scheduler")
}

/// The word id of one hanzi in a project's new pile, or a panic naming what
/// was there.
async fn word_id(pool: &station_store::Pool, owner: Uuid, project: Uuid, hanzi: &str) -> Uuid {
    let words = new_words(pool, owner, project, 100)
        .await
        .expect("the project's new words");
    words
        .iter()
        .find(|word| word.hanzi == hanzi)
        .unwrap_or_else(|| panic!("{hanzi} is not in the project's new pile: {words:?}"))
        .word_id
}

/// Two projects of one owner neither share a card nor leak a word: A's paste
/// is absent from B's queue and dictionary until B holds it too.
#[tokio::test]
async fn a_paste_into_one_project_is_invisible_in_another() {
    let Some(pool) = pool().await else {
        skipped("cross-project isolation");
        return;
    };
    let alice = sign_in(&pool, &unique("alice"), None, None)
        .await
        .expect("sign alice in");
    let main = list_projects(&pool, alice.id)
        .await
        .expect("alice's projects")
        .into_iter()
        .next()
        .expect("the seeded Main");
    let second = create_project(&pool, alice.id, &unique("Second"))
        .await
        .expect("a second project");

    let word = unique("学习");
    index_dump(
        &pool,
        alice.id,
        main.id,
        &word,
        &sentence(&[word.as_str()]),
        false,
    )
    .await
    .expect("index into Main");

    // A holds the word; B holds nothing, in any view.
    assert_eq!(
        word_count(&pool, alice.id, main.id)
            .await
            .expect("Main's words"),
        1
    );
    assert_eq!(
        word_count(&pool, alice.id, second.id)
            .await
            .expect("Second's words"),
        0
    );
    assert!(
        words_of_project(&pool, alice.id, second.id)
            .await
            .expect("Second's dictionary")
            .is_empty(),
        "Main's paste is not in Second's dictionary"
    );
    assert!(
        new_words(&pool, alice.id, second.id, 10)
            .await
            .expect("Second's new pile")
            .is_empty(),
        "Main's paste is not in Second's new pile"
    );
    assert!(
        due_cards(&pool, alice.id, second.id, chrono::Utc::now(), 10)
            .await
            .expect("Second's due pile")
            .is_empty()
    );
    let second_stats = stats(&pool, alice.id, second.id, chrono::Utc::now())
        .await
        .expect("Second's stats");
    assert_eq!(second_stats.words, 0);
    assert_eq!(second_stats.cards, 0);

    // The same hanzi in B is the same dictionary entry, with independent
    // membership: training in A makes it known in B, but B did not get it
    // from A's paste.
    index_dump(
        &pool,
        alice.id,
        second.id,
        &word,
        &sentence(&[word.as_str()]),
        false,
    )
    .await
    .expect("index into Second");
    assert_eq!(
        word_count(&pool, alice.id, second.id)
            .await
            .expect("Second's words"),
        1
    );
    assert_eq!(
        words_of_project(&pool, alice.id, second.id)
            .await
            .expect("Second's dictionary")
            .len(),
        1,
        "the dictionary entry is shared, but Second lists it only because it holds it"
    );
}

/// A word's card is the person's memory: training it in one project makes it
/// due, not new, in another project that holds it, while each project keeps
/// its own review attribution.
#[tokio::test]
async fn a_word_trained_in_one_project_is_known_in_another() {
    let Some(pool) = pool().await else {
        skipped("shared word memory");
        return;
    };
    let alice = sign_in(&pool, &unique("alice"), None, None)
        .await
        .expect("sign alice in");
    let main = list_projects(&pool, alice.id)
        .await
        .expect("alice's projects")
        .into_iter()
        .next()
        .expect("the seeded Main");
    let second = create_project(&pool, alice.id, &unique("Second"))
        .await
        .expect("a second project");

    let word = unique("练习");
    index_dump(
        &pool,
        alice.id,
        main.id,
        &word,
        &sentence(&[word.as_str()]),
        false,
    )
    .await
    .expect("index into Main");
    index_dump(
        &pool,
        alice.id,
        second.id,
        &word,
        &sentence(&[word.as_str()]),
        false,
    )
    .await
    .expect("index into Second");

    let id = word_id(&pool, alice.id, main.id, &word).await;
    let now = chrono::Utc::now();
    review_word(
        &pool,
        alice.id,
        main.id,
        id,
        Rating::Good,
        now,
        &scheduler(),
    )
    .await
    .expect("review in Main");

    // Second knows the word now: it is not new, and its memory is due.
    assert!(
        new_words(&pool, alice.id, second.id, 10)
            .await
            .expect("Second's new pile")
            .is_empty(),
        "a word trained in Main is not new in Second"
    );
    // A first Good rating schedules the word days out, not within the same
    // instant; ask the queue again after enough time has passed.
    let later = now + chrono::Duration::days(30);
    let due = due_cards(&pool, alice.id, second.id, later, 10)
        .await
        .expect("Second's due pile");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].word_id, id);

    // Both projects count the trained word; only Main performed the review.
    let main_stats = stats(&pool, alice.id, main.id, now).await.expect("Main");
    let second_stats = stats(&pool, alice.id, second.id, now)
        .await
        .expect("Second");
    assert_eq!(
        (main_stats.words, main_stats.cards, main_stats.reviews),
        (1, 1, 1)
    );
    assert_eq!(
        (second_stats.words, second_stats.cards, second_stats.reviews),
        (1, 1, 0)
    );
}

/// Unloading the load that alone holds a word retires that word's membership
/// and takes its card out of the queue; a word another loaded dump shares
/// stays. Nothing is deleted, so the restore is exact and the reviews and
/// memory survive, and a second unload or restore changes nothing.
#[tokio::test]
async fn unloading_a_load_retires_only_the_words_it_alone_holds() {
    let Some(pool) = pool().await else {
        skipped("unload and restore");
        return;
    };
    let alice = sign_in(&pool, &unique("alice"), None, None)
        .await
        .expect("sign alice in");
    let main = list_projects(&pool, alice.id)
        .await
        .expect("alice's projects")
        .into_iter()
        .next()
        .expect("the seeded Main");

    let shared = unique("学习");
    let alone = unique("彩虹");
    // Two loads: the first holds both words, the second shares one of them.
    let first = index_dump(
        &pool,
        alice.id,
        main.id,
        "both",
        &sentence(&[shared.as_str(), alone.as_str()]),
        false,
    )
    .await
    .expect("the first load");
    index_dump(
        &pool,
        alice.id,
        main.id,
        "shared",
        &sentence(&[shared.as_str()]),
        false,
    )
    .await
    .expect("the second load");

    let now = chrono::Utc::now();
    let scheduler = scheduler();
    for hanzi in [&shared, &alone] {
        let id = word_id(&pool, alice.id, main.id, hanzi).await;
        review_word(&pool, alice.id, main.id, id, Rating::Good, now, &scheduler)
            .await
            .expect("train the word");
    }

    let unload = unload_dump(&pool, alice.id, first.dump_id)
        .await
        .expect("unload the first load");
    assert!(unload.unloaded);
    assert_eq!(unload.sentences, 1);
    assert_eq!(unload.words, 1, "only the word no other load holds retires");
    assert_eq!(unload.cards, 1, "that word's card leaves the queue");

    // The project now holds the shared word only; both cards still exist and
    // both reviews are still there.
    assert_eq!(
        word_count(&pool, alice.id, main.id)
            .await
            .expect("Main's words"),
        1
    );
    let dictionary = words_of_project(&pool, alice.id, main.id)
        .await
        .expect("Main's dictionary");
    assert_eq!(dictionary.len(), 1);
    assert_eq!(dictionary[0].hanzi, shared);
    let new = new_words(&pool, alice.id, main.id, 10)
        .await
        .expect("Main's new pile");
    assert!(new.is_empty(), "both words already have cards");

    let cards: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cards WHERE user_id = $1")
        .bind(alice.id)
        .fetch_one(&pool)
        .await
        .expect("count the cards");
    assert_eq!(cards, 2, "an unload never deletes a card");
    let reviews: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM reviews r JOIN cards c ON c.id = r.card_id WHERE c.user_id = $1",
    )
    .bind(alice.id)
    .fetch_one(&pool)
    .await
    .expect("count the reviews");
    assert_eq!(reviews, 2, "an unload never deletes a review");

    // The one word whose membership retired cannot be reviewed while retired.
    let alone_id = sqlx::query_scalar("SELECT id FROM words WHERE owner_id = $1 AND hanzi = $2")
        .bind(alice.id)
        .bind(&alone)
        .fetch_one(&pool)
        .await
        .expect("the retired word's id");
    assert!(
        review_word(
            &pool,
            alice.id,
            main.id,
            alone_id,
            Rating::Good,
            now,
            &scheduler,
        )
        .await
        .is_err(),
        "a retired membership is not trainable"
    );

    // Idempotent: a second unload reports no change and stays unloaded.
    let again = unload_dump(&pool, alice.id, first.dump_id)
        .await
        .expect("unload again");
    assert!(again.unloaded);
    assert_eq!((again.words, again.cards), (0, 0));
    assert!(
        station_store::load(&pool, alice.id, first.dump_id)
            .await
            .expect("read the load")
            .expect("the load exists")
            .unloaded_at
            .is_some()
    );

    // The restore brings the word and its card back, with the memory it had.
    let before: f64 =
        sqlx::query_scalar("SELECT stability FROM cards WHERE user_id = $1 AND word_id = $2")
            .bind(alice.id)
            .bind(alone_id)
            .fetch_one(&pool)
            .await
            .expect("the memory before the restore");
    let restore = station_store::restore_dump(&pool, alice.id, first.dump_id)
        .await
        .expect("restore the first load");
    assert!(!restore.unloaded);
    assert_eq!((restore.words, restore.cards), (1, 1));
    assert_eq!(
        word_count(&pool, alice.id, main.id)
            .await
            .expect("Main's words"),
        2
    );
    let due = due_cards(
        &pool,
        alice.id,
        main.id,
        now + chrono::Duration::days(30),
        10,
    )
    .await
    .expect("Main's due pile");
    assert!(due.iter().any(|card| card.word_id == alone_id));
    let after: f64 =
        sqlx::query_scalar("SELECT stability FROM cards WHERE user_id = $1 AND word_id = $2")
            .bind(alice.id)
            .bind(alone_id)
            .fetch_one(&pool)
            .await
            .expect("the memory after the restore");
    assert_eq!(before, after, "the restore keeps the FSRS memory");

    // Idempotent the other way, and another owner's load is simply absent.
    let again = station_store::restore_dump(&pool, alice.id, first.dump_id)
        .await
        .expect("restore again");
    assert_eq!((again.words, again.cards), (0, 0));

    let bob = sign_in(&pool, &unique("bob"), None, None)
        .await
        .expect("sign bob in");
    assert!(
        unload_dump(&pool, bob.id, first.dump_id).await.is_err(),
        "another owner's load unloads as missing"
    );
    assert!(
        station_store::restore_dump(&pool, bob.id, first.dump_id)
            .await
            .is_err()
    );
    assert!(
        station_store::load(&pool, bob.id, first.dump_id)
            .await
            .expect("read the load as bob")
            .is_none()
    );

    // Bob's own dictionary never sees Alice's words.
    let bob_main = list_projects(&pool, bob.id)
        .await
        .expect("bob's projects")
        .into_iter()
        .next()
        .expect("bob's Main");
    let bob_words = new_words(&pool, bob.id, bob_main.id, 100)
        .await
        .expect("bob's new pile");
    assert!(
        bob_words.is_empty(),
        "bob's own project holds none of alice's words: {bob_words:?}"
    );
}
