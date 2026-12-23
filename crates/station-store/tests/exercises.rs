//! Store tests for exercise generation progress, phase boundaries and the
//! interrupted-set recovery. They need a Postgres; `just test-db` drops a
//! throwaway one and runs them single-threaded. Without
//! `STATION_TEST_DATABASE_URL` they skip, so `just ci` stays offline.
#![allow(clippy::expect_used)]

use station_store::{
    SlicedDump, SlicedSentence, claim_exercise_set, enqueue_exercise_set, exercise_set,
    exercise_set_phase, exercise_set_word_done, exercise_sets, finish_exercise_set, index_dump,
    list_projects, recover_exercise_sets, sign_in, words_of_project,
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

#[tokio::test]
async fn exercise_generation_records_phase_boundaries_and_recovers_cleanly() {
    let Some(pool) = pool().await else {
        skipped("exercise progress");
        return;
    };
    let alice = sign_in(&pool, &unique("alice"), None, None)
        .await
        .expect("sign alice in");
    let bob = sign_in(&pool, &unique("bob"), None, None)
        .await
        .expect("sign bob in");
    let main = list_projects(&pool, alice.id)
        .await
        .expect("alice's projects")
        .into_iter()
        .next()
        .expect("the seeded Main");

    let text = "我买牙膏和牙刷。";
    let sliced = SlicedDump {
        sentences: vec![SlicedSentence {
            text: text.to_owned(),
            words: vec!["牙膏".to_owned(), "牙刷".to_owned()],
        }],
    };
    index_dump(&pool, alice.id, main.id, text, &sliced, false)
        .await
        .expect("index two exercise words");
    let ids: Vec<Uuid> = words_of_project(&pool, alice.id, main.id)
        .await
        .expect("the project's dictionary")
        .into_iter()
        .map(|word| word.word_id)
        .collect();
    assert_eq!(ids.len(), 2, "the fixture holds two words");

    let set = enqueue_exercise_set(&pool, alice.id, main.id, &ids)
        .await
        .expect("queue an exercise set");
    assert_eq!(set.status, "queued");
    assert_eq!(set.phase, "queued");
    assert_eq!(set.phase_done, 0);
    assert_eq!(set.word_count, 2);
    assert!(set.started_at.is_none());
    assert!(set.complex_at.is_none());
    assert!(set.breakdown_at.is_none());
    assert!(set.sentences_at.is_none());
    assert!(set.finished_at.is_none());

    // Another owner cannot see or queue against Alice's set or project.
    assert!(
        exercise_set(&pool, bob.id, set.id)
            .await
            .expect("bob looks up alice's set")
            .is_none()
    );
    assert!(
        exercise_sets(&pool, bob.id, main.id).await.is_err(),
        "bob cannot list alice's project sets"
    );
    assert!(
        enqueue_exercise_set(&pool, bob.id, main.id, &ids)
            .await
            .is_err(),
        "bob cannot queue into alice's project"
    );

    let (claimed, owner) = claim_exercise_set(&pool)
        .await
        .expect("claim an exercise set")
        .expect("the queued set is claimable");
    assert_eq!(claimed.id, set.id);
    assert_eq!(owner, alice.id);
    assert_eq!(claimed.status, "running");
    assert_eq!(claimed.phase, "complex");
    assert_eq!(claimed.phase_done, 0);
    assert_eq!(claimed.word_count, 2);
    assert!(claimed.started_at.is_some());
    assert!(claimed.complex_at.is_none());
    assert!(claimed.breakdown_at.is_none());
    assert!(claimed.sentences_at.is_none());

    exercise_set_word_done(&pool, set.id)
        .await
        .expect("first complex word");
    exercise_set_word_done(&pool, set.id)
        .await
        .expect("second complex word");
    let complex = exercise_set(&pool, alice.id, set.id)
        .await
        .expect("read the set")
        .expect("the set is still there");
    assert_eq!(complex.phase_done, 2);
    assert!(complex.complex_at.is_none(), "complex is still running");

    // Re-entering the same phase must not erase progress.
    exercise_set_phase(&pool, set.id, "complex")
        .await
        .expect("repeat complex");
    let still_complex = exercise_set(&pool, alice.id, set.id)
        .await
        .expect("read the set")
        .expect("the set is still there");
    assert_eq!(still_complex.phase_done, 2);
    assert!(still_complex.complex_at.is_none());

    exercise_set_phase(&pool, set.id, "breakdown")
        .await
        .expect("enter breakdown");
    let breakdown = exercise_set(&pool, alice.id, set.id)
        .await
        .expect("read the set")
        .expect("the set is still there");
    assert_eq!(breakdown.phase, "breakdown");
    assert_eq!(breakdown.phase_done, 0);
    assert!(breakdown.complex_at.is_some());
    assert!(breakdown.breakdown_at.is_none());
    exercise_set_word_done(&pool, set.id)
        .await
        .expect("first breakdown word");
    let first_breakdown_at = breakdown.complex_at;
    exercise_set_phase(&pool, set.id, "breakdown")
        .await
        .expect("repeat breakdown");
    let still_breakdown = exercise_set(&pool, alice.id, set.id)
        .await
        .expect("read the set")
        .expect("the set is still there");
    assert_eq!(still_breakdown.phase_done, 1);
    assert_eq!(still_breakdown.complex_at, first_breakdown_at);

    exercise_set_word_done(&pool, set.id)
        .await
        .expect("second breakdown word");
    exercise_set_phase(&pool, set.id, "sentences")
        .await
        .expect("enter sentences");
    let sentences = exercise_set(&pool, alice.id, set.id)
        .await
        .expect("read the set")
        .expect("the set is still there");
    assert_eq!(sentences.phase, "sentences");
    assert_eq!(sentences.phase_done, 0);
    assert!(sentences.breakdown_at.is_some());
    assert!(sentences.sentences_at.is_none());
    exercise_set_word_done(&pool, set.id)
        .await
        .expect("first sentence word");
    exercise_set_word_done(&pool, set.id)
        .await
        .expect("second sentence word");
    finish_exercise_set(&pool, set.id, "Exercises for 2 words.")
        .await
        .expect("finish the set");
    let done = exercise_set(&pool, alice.id, set.id)
        .await
        .expect("read the set")
        .expect("the set is still there");
    assert_eq!(done.status, "done");
    assert_eq!(done.phase, "done");
    assert_eq!(done.phase_done, 2);
    assert_eq!(done.note.as_deref(), Some("Exercises for 2 words."));
    assert!(done.sentences_at.is_some());
    assert!(done.finished_at.is_some());
    let listed = exercise_sets(&pool, alice.id, main.id)
        .await
        .expect("list the project's sets");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, set.id);
    assert_eq!(listed[0].sentences_at, done.sentences_at);

    // An interrupted second run goes back on the queue with stale timing and
    // progress cleared, while the finished set stays done.
    let second = enqueue_exercise_set(&pool, alice.id, main.id, &ids)
        .await
        .expect("queue a second set");
    let (claimed, _) = claim_exercise_set(&pool)
        .await
        .expect("claim the second set")
        .expect("the second set is claimable");
    assert_eq!(claimed.id, second.id);
    exercise_set_word_done(&pool, second.id)
        .await
        .expect("partial progress");
    exercise_set_phase(&pool, second.id, "breakdown")
        .await
        .expect("reach breakdown");
    exercise_set_word_done(&pool, second.id)
        .await
        .expect("partial breakdown progress");
    let recovered = recover_exercise_sets(&pool)
        .await
        .expect("recover interrupted sets");
    assert!(recovered >= 1, "the running set was recovered");
    let recovered = exercise_set(&pool, alice.id, second.id)
        .await
        .expect("read the recovered set")
        .expect("the recovered set is still there");
    assert_eq!(recovered.status, "queued");
    assert_eq!(recovered.phase, "queued");
    assert_eq!(recovered.phase_done, 0);
    assert!(recovered.started_at.is_none());
    assert!(recovered.complex_at.is_none());
    assert!(recovered.breakdown_at.is_none());
    assert!(recovered.sentences_at.is_none());
    assert!(recovered.finished_at.is_none());
    let done_again = exercise_set(&pool, alice.id, set.id)
        .await
        .expect("read the finished set")
        .expect("the finished set is still there");
    assert_eq!(done_again.status, "done");
    assert_eq!(done_again.phase_done, 2);
}
