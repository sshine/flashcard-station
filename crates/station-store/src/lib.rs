//! The Postgres schema, and every query the service makes against it.
//!
//! One place for the vocabulary archive's shape, so the phases that write it
//! (pipeline) and the screens that read it (server) agree by construction: a
//! project owns dumps, a dump owns sentences, words are a dictionary shared
//! across projects, and a word's occurrences trace it back to the sentence and
//! dump it came from. Cards carry the FSRS memory state, reviews log history.
//!
//! Every query here is compile-time checked against the committed `.sqlx/`
//! cache; `just sqlx-prepare` is the only thing that regenerates it.

mod dictionary;
mod error;
mod ingest;
mod jobs;
mod model;
mod projects;
mod script;
mod statistics;
mod training;
mod tutor;

pub use dictionary::{DictionaryWord, Load, load, words_of_dump, words_of_project};
pub use error::StoreError;
pub use ingest::{
    IndexedDump, SlicedDump, SlicedSentence, index_dump, update_word_dictionary,
    words_without_dictionary,
};
pub use jobs::{
    Job, active_job, cancel, cancel_requested, cancelled, claim, enqueue, enriched, failed,
    finished, indexed, job, jobs_for_project, recent_jobs, recover, sliced,
};
pub use model::{Card, Dump, IngestCounts, Project, Review, Sentence, Word, WordWithCard};
pub use projects::{
    DEFAULT_PROJECT_NAME, create_project, delete_project, list_projects, project_by_id,
    project_by_name, rename_project,
};
pub use script::lookup_key;
pub use training::{ReviewOutcome, TrainingStats, due_cards, new_words, review_word, stats};
pub use tutor::{
    HskBucket, hsk_histogram, project_sentences, project_words, sentence_count, word_count,
};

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

/// Ensures the default project exists, so a fresh database still offers the
/// one project every screen assumes.
pub async fn seed_default_project(pool: &Pool) -> Result<Project, StoreError> {
    let project = sqlx::query_as!(
        Project,
        r#"INSERT INTO projects (name) VALUES ($1)
           ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name
           RETURNING id, name, created_at"#,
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
pub use statistics::{Day, ProjectStats, Statistics, Streak, Totals, statistics};
