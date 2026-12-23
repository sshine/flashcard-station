//! The Postgres schema, and every query the service makes against it.
//!
//! One place for the vocabulary archive's shape, so the phases that write it
//! (pipeline) and the screens that read it (server) agree by construction: a
//! user owns projects, dictionary entries and card memory, a project owns
//! dumps, a dump owns sentences, and a word's occurrences trace it back to the
//! sentence and dump it came from. `project_words` is the membership that says
//! which words a project actively holds; a card is the person's memory of a
//! word, shared by every project that holds it. Reviews log history and the
//! project that performed each one.
//!
//! Ownership is enforced here, not in the handlers: every query that reads or
//! writes an owned row filters on `projects.owner_id` or `words.owner_id`. An
//! id that belongs to somebody else is answered as missing, so the API cannot
//! be used to probe which ids exist.
//!
//! Every query here is compile-time checked against the committed `.sqlx/`
//! cache; `just sqlx-prepare` is the only thing that regenerates it.

mod cache;
mod dictionary;
mod error;
mod exercises;
mod helpers;
mod hints;
mod holdout;
mod ingest;
mod jobs;
mod logins;
mod model;
mod projects;
mod script;
mod statistics;
mod training;
mod tutor;
mod users;

pub use cache::{CachedWord, cache_word, cached_word};
pub use dictionary::{
    DictionaryWord, Load, LoadChange, load, restore_dump, unload_dump, words_of_dump,
    words_of_project,
};
pub use error::StoreError;
pub use exercises::{
    CharacterComponent, ComplexCandidate, ComplexWord, ExerciseBundle, ExerciseCharacter,
    ExerciseSentence, ExerciseSet, ExerciseSetView, ExerciseWord, ProjectRelatedWord,
    SentenceLayout, SentenceLevel, SentenceLevels, SentenceTile, SentenceWord, auxiliary_words,
    character_components_for, claim_exercise_set, complex_words, enqueue_exercise_set,
    ensure_auxiliary_word, exercise_set, exercise_set_phase, exercise_set_targets,
    exercise_set_view, exercise_set_word_done, exercise_sets, exercise_words, fail_exercise_set,
    finish_exercise_set, is_han_char, is_sentence_fixed_char, known_words_for_project,
    project_vocabulary_words, recover_exercise_sets, store_complex, store_exercise_character,
    store_exercise_sentence, word_entry,
};
pub use helpers::{HelperCard, HelperSet, HelperWord, word_helpers};
pub use hints::{
    HintTarget, WordHint, WordHintDraft, dump_hint_targets, insert_hints, project_hints,
};
pub use holdout::{
    ANALYSIS_MIN_N, DEFAULT_ALGORITHM, DEFAULT_SEED, HOLDOUT_MAX, HOLDOUT_MIN, HoldoutItem,
    HoldoutReport, IntervalComparison, PRIMARY_DAY, PROBE_DAYS, ProbeItem, ProbeOutcome, Recall,
    contaminate, ensure_holdout, holdout_items, holdout_report, is_holdout, probe_queue,
    record_probe,
};
pub use ingest::{
    IndexedDump, SlicedDump, SlicedSentence, index_dump, update_word_dictionary,
    words_without_dictionary,
};
pub use jobs::{
    Job, active_job, cancel, cancel_requested, cancelled, claim, enqueue, enriched, failed,
    finished, indexed, job, jobs_for_project, project_owner, recent_jobs, recover, sliced,
};
pub use logins::{
    AgentPhrase, DeviceLogin, DeviceState, PhraseLookup, active_agent_phrase, agent_phrase,
    allow_rate, approve_device_login, consume_device_login, create_agent_phrase,
    create_device_login, device_login_by_code, device_login_by_secret, pending_device_logins,
    revoke_agent_phrases, sweep_agent_phrases, sweep_device_logins, sweep_rate_limits,
};
pub use model::{Card, Dump, IngestCounts, Project, Review, Sentence, Word, WordWithCard};
pub use projects::{
    DEFAULT_PROJECT_NAME, ProjectSummary, create_project, delete_project, ensure_project,
    list_project_summaries, list_projects, project_by_id, project_by_name, rename_project,
};
pub use script::lookup_key;
pub use statistics::{Day, ProjectStats, Statistics, Streak, Totals, statistics};
pub use training::{
    HINT_DECAY_REVIEWS, ReviewOutcome, TrainingStats, due_cards, hint_weight, new_words,
    review_word, stats,
};
pub use tutor::{
    HskBucket, StruggledWord, hsk_histogram, project_sentences, project_words, sentence_count,
    struggled_words, word_count,
};
pub use users::LEGACY_SUBJECT;
pub use users::{User, resolve_user, sign_in, user_by_subject};

use sqlx::postgres::PgPoolOptions;

/// The connection pool. Eight connections: a one-instance Postgres allows a
/// hundred, and this leaves room for psql and a migration job.
pub type Pool = sqlx::PgPool;

/// Opens the pool the service will use.
pub async fn connect(url: &str, max_connections: u32) -> Result<Pool, StoreError> {
    PgPoolOptions::new()
        .max_connections(max_connections)
        .connect(url)
        .await
        .map_err(StoreError::from)
}

/// Applies any migrations the database is missing.
///
/// Called at startup by the server and by hand through `station-server
/// migrate`; one replica, so nothing races.
pub async fn migrate(pool: &Pool) -> Result<(), StoreError> {
    sqlx::migrate!("./migrations").run(pool).await?;
    Ok(())
}

/// Ensures one owner has the default project, so every screen that assumes a
/// project has one to open. Two logins do not make two "Main"s.
pub async fn seed_default_project(
    pool: &Pool,
    owner_id: uuid::Uuid,
) -> Result<Project, StoreError> {
    let project = sqlx::query_as!(
        Project,
        r#"INSERT INTO projects (owner_id, name) VALUES ($1, $2)
           ON CONFLICT (owner_id, name) DO UPDATE SET name = EXCLUDED.name
           RETURNING id, owner_id, name, created_at"#,
        owner_id,
        DEFAULT_PROJECT_NAME
    )
    .fetch_one(pool)
    .await?;
    Ok(project)
}

/// Answers whether the pool can reach the database: what readiness asks.
pub async fn ready(pool: &Pool) -> Result<(), StoreError> {
    sqlx::query_scalar!(r#"SELECT 1 AS "ready!""#)
        .fetch_one(pool)
        .await?;
    Ok(())
}
