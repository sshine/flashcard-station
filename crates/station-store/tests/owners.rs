//! Store tests for ownership, the shared dictionary cache and legacy
//! adoption. They need a Postgres; `just test-db` drops a throwaway one and
//! runs them single-threaded (the adoption test owns the legacy account for
//! its duration). Without `STATION_TEST_DATABASE_URL` they skip, so `just ci`
//! stays offline.
#![allow(clippy::expect_used)]

use station_srs::{Parameters, Scheduler};
use station_store::{
    SlicedDump, SlicedSentence, cache_word, cached_word, create_project, ensure_project,
    index_dump, list_projects, project_by_id, resolve_user, sign_in, user_by_subject, word_helpers,
    words_of_project, words_without_dictionary,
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

fn one_word_sentence(word: &str) -> SlicedDump {
    SlicedDump {
        sentences: vec![SlicedSentence {
            text: format!("我{word}中文。"),
            words: vec![word.to_owned()],
        }],
    }
}

/// Two accounts each own a "Main", and the same hanzi is two dictionary
/// rows. Every lookup, index and review from one account misses the other's
/// project, which is what the API turns into a 404.
#[tokio::test]
async fn two_owners_have_separate_mains_and_dictionaries() {
    let Some(pool) = pool().await else {
        skipped("two-owner isolation");
        return;
    };
    let alice = sign_in(&pool, &unique("alice"), None, None)
        .await
        .expect("sign alice in");
    let bob = sign_in(&pool, &unique("bob"), None, None)
        .await
        .expect("sign bob in");

    let alice_projects = list_projects(&pool, alice.id).await.expect("alice's");
    let bob_projects = list_projects(&pool, bob.id).await.expect("bob's");
    assert_eq!(alice_projects.len(), 1);
    assert_eq!(bob_projects.len(), 1);
    assert_eq!(alice_projects[0].name, station_store::DEFAULT_PROJECT_NAME);
    assert_eq!(bob_projects[0].name, station_store::DEFAULT_PROJECT_NAME);
    assert_ne!(
        alice_projects[0].id, bob_projects[0].id,
        "two owners each have their own Main"
    );

    // The same word in both owners' text is one row per owner, and each
    // index reports it as new to that owner's dictionary.
    let word = "学习";
    let sliced = one_word_sentence(word);
    let alice_index = index_dump(&pool, alice.id, alice_projects[0].id, word, &sliced, false)
        .await
        .expect("index alice's word");
    let bob_index = index_dump(&pool, bob.id, bob_projects[0].id, word, &sliced, false)
        .await
        .expect("index bob's word");
    assert_eq!(alice_index.counts.new_words, 1);
    assert_eq!(bob_index.counts.new_words, 1);

    let alice_words = words_without_dictionary(&pool, alice.id, 10)
        .await
        .expect("alice's missing words");
    let bob_words = words_without_dictionary(&pool, bob.id, 10)
        .await
        .expect("bob's missing words");
    assert_eq!(alice_words.len(), 1);
    assert_eq!(bob_words.len(), 1);
    assert_ne!(alice_words[0].id, bob_words[0].id);

    // Cross-owner ids are missing, not forbidden.
    assert!(
        project_by_id(&pool, bob.id, alice_projects[0].id)
            .await
            .expect("alice's id as bob")
            .is_none()
    );
    assert!(
        ensure_project(&pool, bob.id, alice_projects[0].id)
            .await
            .is_err()
    );
    assert!(
        words_of_project(&pool, bob.id, alice_projects[0].id)
            .await
            .is_err()
    );

    // A review in one account cannot touch the other's project or word.
    let scheduler = Scheduler::new(Parameters::fsrs6(), 0.9).expect("scheduler");
    let now = chrono::Utc::now();
    station_store::review_word(
        &pool,
        alice.id,
        alice_projects[0].id,
        alice_words[0].id,
        station_srs::Rating::Good,
        now,
        &scheduler,
    )
    .await
    .expect("alice reviews her word");
    assert!(
        station_store::review_word(
            &pool,
            bob.id,
            alice_projects[0].id,
            alice_words[0].id,
            station_srs::Rating::Good,
            now,
            &scheduler,
        )
        .await
        .is_err(),
        "bob cannot review in alice's project"
    );
    assert!(
        station_store::review_word(
            &pool,
            bob.id,
            bob_projects[0].id,
            alice_words[0].id,
            station_srs::Rating::Good,
            now,
            &scheduler,
        )
        .await
        .is_err(),
        "bob cannot attach alice's word to his project"
    );

    // Statistics count the caller's reviews, not everybody's.
    let alice_stats = station_store::statistics(&pool, alice.id, now)
        .await
        .expect("alice's statistics");
    let bob_stats = station_store::statistics(&pool, bob.id, now)
        .await
        .expect("bob's statistics");
    assert_eq!(alice_stats.totals.reviews, 1);
    assert_eq!(bob_stats.totals.reviews, 0);
    assert_eq!(alice_stats.totals.words, 1);
    assert_eq!(
        bob_stats.totals.words, 1,
        "bob's own word is his, even though the hanzi matches"
    );
}

/// The cache is shared and the dictionary is not: one owner's answer fills
/// the other owner's row, and the two dictionary rows stay distinct.
#[tokio::test]
async fn the_dictionary_cache_is_shared_but_words_are_not() {
    let Some(pool) = pool().await else {
        skipped("the shared dictionary cache");
        return;
    };
    // A word no other run has cached, so "this owner has never seen it" is
    // true on a database the recipe did not drop.
    let word = unique("学习");
    cache_word(&pool, &word, "xuéxí", "to study", "verb", Some(1))
        .await
        .expect("cache a word");

    let exact = cached_word(&pool, &word)
        .await
        .expect("read the cache")
        .expect("the exact word is cached");
    assert_eq!(exact.pinyin, "xuéxí");
    assert_eq!(exact.hsk_level, Some(1));

    // Two traditional forms folding to the same simplified key are
    // ambiguous, and the cache refuses to guess which one was asked for.
    let suffix = Uuid::new_v4().simple().to_string();
    cache_word(&pool, &format!("發{suffix}"), "fā", "to send", "verb", None)
        .await
        .expect("cache 發");
    cache_word(&pool, &format!("髮{suffix}"), "fà", "hair", "noun", None)
        .await
        .expect("cache 髮");
    let folded_key = station_store::lookup_key(&format!("发{suffix}")).into_owned();
    assert!(
        cached_word(&pool, &folded_key)
            .await
            .expect("read the cache")
            .is_none(),
        "an ambiguous folded form matches neither word"
    );
}

/// Helper cards are footholds from one owner's own dictionary: 牙膏 gets the
/// known 牙刷, the list is deterministic and capped, a word with no foothold
/// stands alone, and another owner (or another project) sees nothing.
#[tokio::test]
async fn helper_cards_are_footholds_from_one_owners_dictionary() {
    let Some(pool) = pool().await else {
        skipped("helper cards");
        return;
    };
    let alice = sign_in(&pool, &unique("alice-helpers"), None, None)
        .await
        .expect("sign alice in");
    let bob = sign_in(&pool, &unique("bob-helpers"), None, None)
        .await
        .expect("sign bob in");
    let alice_project = list_projects(&pool, alice.id).await.expect("alice's")[0].id;
    let bob_project = list_projects(&pool, bob.id).await.expect("bob's")[0].id;

    let sliced = SlicedDump {
        sentences: vec![SlicedSentence {
            text: "我买牙膏和牙刷。".to_owned(),
            words: vec!["牙膏".to_owned(), "牙刷".to_owned()],
        }],
    };
    index_dump(
        &pool,
        alice.id,
        alice_project,
        "我买牙膏和牙刷。",
        &sliced,
        false,
    )
    .await
    .expect("index alice's words");
    let words = words_of_project(&pool, alice.id, alice_project)
        .await
        .expect("alice's dictionary");
    let target = words
        .iter()
        .find(|word| word.hanzi == "牙膏")
        .expect("牙膏 is in the dictionary");
    let toothbrush = words
        .iter()
        .find(|word| word.hanzi == "牙刷")
        .expect("牙刷 is in the dictionary");

    let first = word_helpers(&pool, alice.id, alice_project, target.word_id)
        .await
        .expect("牙膏's helpers");
    assert_eq!(first.target.hanzi, "牙膏");
    assert!(first.helpers.len() <= 2, "helpers are capped");
    assert!(
        first
            .helpers
            .iter()
            .any(|helper| helper.word.hanzi == "牙刷" && helper.kind == "shared-character"),
        "牙刷 shares 牙 and is a foothold: {first:?}"
    );

    // The same inputs pick the same helpers.
    let again = word_helpers(&pool, alice.id, alice_project, target.word_id)
        .await
        .expect("牙膏's helpers again");
    assert_eq!(first, again);

    // Asking for helpers writes nothing: a helper is read-only and no card
    // exists until a training session shows the word.
    let before_cards = station_store::stats(&pool, alice.id, alice_project, chrono::Utc::now())
        .await
        .expect("the project's stats")
        .cards;
    assert_eq!(before_cards, 0, "reading helpers creates no cards");

    // A real review makes 牙刷 known, and a known foothold comes first.
    let scheduler = Scheduler::new(Parameters::fsrs6(), 0.9).expect("scheduler");
    station_store::review_word(
        &pool,
        alice.id,
        alice_project,
        toothbrush.word_id,
        station_srs::Rating::Good,
        chrono::Utc::now(),
        &scheduler,
    )
    .await
    .expect("alice reviews 牙刷");
    let after_review = word_helpers(&pool, alice.id, alice_project, target.word_id)
        .await
        .expect("牙膏's helpers after a review");
    assert_eq!(
        after_review
            .helpers
            .first()
            .map(|helper| helper.word.hanzi.as_str()),
        Some("牙刷"),
        "the known word is the first foothold"
    );

    // A word that no candidate can help stands alone.
    let lonely_project = create_project(&pool, alice.id, &unique("Lonely"))
        .await
        .expect("a project of its own")
        .id;
    let lonely = SlicedDump {
        sentences: vec![SlicedSentence {
            text: "龙。".to_owned(),
            words: vec!["龙".to_owned()],
        }],
    };
    index_dump(&pool, alice.id, lonely_project, "龙。", &lonely, false)
        .await
        .expect("index the lonely word");
    let lonely_words = words_of_project(&pool, alice.id, lonely_project)
        .await
        .expect("the lonely dictionary");
    let alone = word_helpers(&pool, alice.id, lonely_project, lonely_words[0].word_id)
        .await
        .expect("the lonely word's helpers");
    assert!(
        alone.helpers.is_empty(),
        "a target with no foothold is shown alone"
    );

    // Another owner's project is missing, and so is another owner's word in a
    // project of Bob's own.
    assert!(
        word_helpers(&pool, bob.id, alice_project, target.word_id)
            .await
            .is_err(),
        "bob cannot read alice's project"
    );
    assert!(
        word_helpers(&pool, bob.id, bob_project, target.word_id)
            .await
            .is_err(),
        "bob cannot read alice's word in his own project"
    );
    assert!(
        word_helpers(&pool, alice.id, lonely_project, target.word_id)
            .await
            .is_err(),
        "a word outside the project is not in its dictionary"
    );
}

/// A component helper comes from the shared decomposition table when the
/// component is also one of the learner's words: 好 -> 女 is a semantic
/// foothold, not an invented etymology.
#[tokio::test]
async fn a_component_helper_comes_from_the_decomposition_table() {
    let Some(pool) = pool().await else {
        skipped("the component helper");
        return;
    };
    let user = sign_in(&pool, &unique("components"), None, None)
        .await
        .expect("sign in");
    let project = list_projects(&pool, user.id).await.expect("projects")[0].id;
    let sliced = SlicedDump {
        sentences: vec![SlicedSentence {
            text: "我很好，女。".to_owned(),
            words: vec![
                "我".to_owned(),
                "很".to_owned(),
                "好".to_owned(),
                "女".to_owned(),
            ],
        }],
    };
    index_dump(&pool, user.id, project, "我很好，女。", &sliced, false)
        .await
        .expect("index the words");
    let words = words_of_project(&pool, user.id, project)
        .await
        .expect("the dictionary");
    let target = words
        .iter()
        .find(|word| word.hanzi == "好")
        .expect("好 is in the dictionary");
    let helpers = word_helpers(&pool, user.id, project, target.word_id)
        .await
        .expect("好's helpers");
    assert!(
        helpers
            .helpers
            .iter()
            .any(|helper| helper.word.hanzi == "女" && helper.kind == "component"),
        "女 is a semantic component of 好: {helpers:?}"
    );
}

/// A session-first account (a fixture or a signed cookie for a subject the
/// database has not seen) gets an empty workspace. It must not adopt the
/// pre-migration archive by arriving before the owner's real OIDC login.
#[tokio::test]
async fn a_session_first_account_does_not_adopt_the_legacy_archive() {
    let Some(pool) = pool().await else {
        skipped("session-first non-adoption");
        return;
    };
    let legacy = user_by_subject(&pool, station_store::LEGACY_SUBJECT)
        .await
        .expect("look up the legacy user")
        .expect("migration 0005 creates it");
    let legacy_project = create_project(&pool, legacy.id, &unique("Unclaimed project"))
        .await
        .expect("legacy project");

    let fixture = resolve_user(&pool, &unique("fixture"))
        .await
        .expect("a session-first account");
    assert!(
        project_by_id(&pool, fixture.id, legacy_project.id)
            .await
            .expect("read the legacy project")
            .is_none(),
        "a session-first account does not take the legacy archive"
    );
    assert!(
        project_by_id(&pool, legacy.id, legacy_project.id)
            .await
            .expect("read the legacy project as legacy")
            .is_some(),
        "the legacy archive stays with the legacy owner"
    );
    station_store::delete_project(&pool, legacy.id, legacy_project.id)
        .await
        .expect("clean up the unclaimed project");
}

/// The pre-migration archive moves to the first real account exactly once,
/// and a later login leaves it there.
#[tokio::test]
async fn the_first_real_login_adopts_the_legacy_archive_once() {
    let Some(pool) = pool().await else {
        skipped("legacy adoption");
        return;
    };
    let legacy = user_by_subject(&pool, station_store::LEGACY_SUBJECT)
        .await
        .expect("look up the legacy user")
        .expect("migration 0005 creates it");

    // Stand in for pre-migration data: a project and a dictionary row under
    // the legacy account.
    let legacy_project = create_project(&pool, legacy.id, &unique("Legacy project"))
        .await
        .expect("legacy project");
    let legacy_word = unique("旧词");
    sqlx::query("INSERT INTO words (owner_id, hanzi) VALUES ($1, $2)")
        .bind(legacy.id)
        .bind(&legacy_word)
        .execute(&pool)
        .await
        .expect("legacy word");

    let alice = sign_in(&pool, &unique("adopter"), None, None)
        .await
        .expect("first real login");
    assert!(
        project_by_id(&pool, alice.id, legacy_project.id)
            .await
            .expect("read the adopted project")
            .is_some(),
        "the legacy project moved to the first real account"
    );
    assert!(
        words_without_dictionary(&pool, alice.id, 100)
            .await
            .expect("the adopted dictionary")
            .iter()
            .any(|word| word.hanzi == legacy_word),
        "the legacy dictionary moved too"
    );
    assert!(
        list_projects(&pool, legacy.id)
            .await
            .expect("what is left")
            .is_empty(),
        "the legacy account owns nothing afterwards"
    );

    // A later login resolves the same account and adopts nothing twice.
    let before = list_projects(&pool, alice.id)
        .await
        .expect("alice's projects")
        .len();
    let again = resolve_user(&pool, &alice.subject)
        .await
        .expect("a second login");
    assert_eq!(again.id, alice.id);
    assert_eq!(
        list_projects(&pool, alice.id)
            .await
            .expect("alice's projects again")
            .len(),
        before,
        "a second login does not duplicate the workspace"
    );
}
