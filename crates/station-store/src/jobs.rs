//! The ingest queue: a paste becomes a row, the worker picks it up, and the
//! screens watch the row. Nothing about a job depends on the request that
//! created it still being open.

use sqlx::PgPool;
use uuid::Uuid;

use crate::StoreError;

/// One paste in the queue, as the screens read it.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Job {
    pub id: Uuid,
    pub project_id: Uuid,
    pub status: String,
    pub phase: String,
    pub sentences: Option<i32>,
    pub words: Option<i32>,
    pub new_words: Option<i32>,
    pub enriched: i64,
    pub note: Option<String>,
    pub error: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub started_at: Option<chrono::DateTime<chrono::Utc>>,
    pub sliced_at: Option<chrono::DateTime<chrono::Utc>>,
    pub indexed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub enriched_at: Option<chrono::DateTime<chrono::Utc>>,
    pub finished_at: Option<chrono::DateTime<chrono::Utc>>,
    pub dump_id: Option<Uuid>,
}

/// Queues a paste and hands back the job to watch.
pub async fn enqueue(pool: &PgPool, project_id: Uuid, text: &str) -> Result<Job, StoreError> {
    let job = sqlx::query_as!(
        Job,
        r#"INSERT INTO ingest_jobs (project_id, text)
           VALUES ($1, $2)
           RETURNING id, project_id, status, phase, sentences, words, new_words,
                     enriched, note, error, created_at,
                     started_at, sliced_at, indexed_at, enriched_at, finished_at, dump_id"#,
        project_id,
        text
    )
    .fetch_one(pool)
    .await?;
    Ok(job)
}

/// The oldest queued job, claimed for this worker. SKIP LOCKED so a second
/// worker (a rolling deploy) never picks the same row.
pub async fn claim(pool: &PgPool) -> Result<Option<(Job, String)>, StoreError> {
    let claimed = sqlx::query!(
        r#"UPDATE ingest_jobs
           SET status = 'running', phase = 'slicing', started_at = now(), updated_at = now()
           WHERE id = (SELECT id FROM ingest_jobs
                       WHERE status = 'queued'
                       ORDER BY created_at
                       LIMIT 1 FOR UPDATE SKIP LOCKED)
           RETURNING id, project_id, status, phase, sentences, words, new_words,
                     enriched, note, error, created_at,
                     started_at, sliced_at, indexed_at, enriched_at, finished_at, dump_id,
                     text"#
    )
    .fetch_optional(pool)
    .await?;
    Ok(claimed.map(|row| {
        (
            Job {
                id: row.id,
                project_id: row.project_id,
                status: row.status,
                phase: row.phase,
                sentences: row.sentences,
                words: row.words,
                new_words: row.new_words,
                enriched: row.enriched,
                note: row.note,
                error: row.error,
                created_at: row.created_at,
                started_at: row.started_at,
                sliced_at: row.sliced_at,
                indexed_at: row.indexed_at,
                enriched_at: row.enriched_at,
                finished_at: row.finished_at,
                dump_id: row.dump_id,
            },
            row.text,
        )
    }))
}

/// A job by id, for a screen that is following or rejoining one.
pub async fn job(pool: &PgPool, id: Uuid) -> Result<Option<Job>, StoreError> {
    let job = sqlx::query_as!(
        Job,
        r#"SELECT id, project_id, status, phase, sentences, words, new_words,
                  enriched, note, error, created_at,
                  started_at, sliced_at, indexed_at, enriched_at, finished_at, dump_id
           FROM ingest_jobs WHERE id = $1"#,
        id
    )
    .fetch_optional(pool)
    .await?;
    Ok(job)
}

/// The newest job of a project that is still in flight, so a reloaded screen
/// can rejoin the work instead of starting another paste.
pub async fn active_job(pool: &PgPool, project_id: Uuid) -> Result<Option<Job>, StoreError> {
    let job = sqlx::query_as!(
        Job,
        r#"SELECT id, project_id, status, phase, sentences, words, new_words,
                  enriched, note, error, created_at,
                  started_at, sliced_at, indexed_at, enriched_at, finished_at, dump_id
           FROM ingest_jobs
           WHERE project_id = $1 AND status IN ('queued', 'running')
           ORDER BY created_at DESC LIMIT 1"#,
        project_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(job)
}

/// The project's recent loads, newest first: the history the paste screen
/// lists so a finished job does not have to live in the active slot.
pub async fn jobs_for_project(
    pool: &PgPool,
    project_id: Uuid,
    limit: i64,
) -> Result<Vec<Job>, StoreError> {
    let jobs = sqlx::query_as!(
        Job,
        r#"SELECT id, project_id, status, phase, sentences, words, new_words,
                  enriched, note, error, created_at,
                  started_at, sliced_at, indexed_at, enriched_at, finished_at, dump_id
           FROM ingest_jobs
           WHERE project_id = $1
           ORDER BY created_at DESC LIMIT $2"#,
        project_id,
        limit
    )
    .fetch_all(pool)
    .await?;
    Ok(jobs)
}

/// The slice finished; indexing starts now. The two are the first two steps
/// the paste screen times.
pub async fn sliced(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query!(
        "UPDATE ingest_jobs SET sliced_at = now(), updated_at = now() WHERE id = $1",
        id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The indexed counts, once the archive phase is done.
pub async fn indexed(
    pool: &PgPool,
    id: Uuid,
    dump_id: Uuid,
    sentences: i32,
    words: i32,
    new_words: i32,
) -> Result<(), StoreError> {
    sqlx::query!(
        r#"UPDATE ingest_jobs
           SET phase = 'enriching', dump_id = $2, sentences = $3, words = $4, new_words = $5,
               indexed_at = now(), updated_at = now()
           WHERE id = $1"#,
        id,
        dump_id,
        sentences,
        words,
        new_words
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The dictionary lookups that ran, as the wait ends.
pub async fn enriched(pool: &PgPool, id: Uuid, enriched: i64) -> Result<(), StoreError> {
    sqlx::query!(
        "UPDATE ingest_jobs SET enriched = $2, enriched_at = now(), updated_at = now() WHERE id = $1",
        id,
        enriched
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Done, with the summary the report line quotes.
pub async fn finished(pool: &PgPool, id: Uuid, note: &str) -> Result<(), StoreError> {
    sqlx::query!(
        r#"UPDATE ingest_jobs
           SET status = 'done', phase = 'done', note = $2, finished_at = now(), updated_at = now()
           WHERE id = $1"#,
        id,
        note
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Failed, with the message the paste screen shows.
pub async fn failed(pool: &PgPool, id: Uuid, error: &str) -> Result<(), StoreError> {
    sqlx::query!(
        r#"UPDATE ingest_jobs
           SET status = 'failed', error = $2, finished_at = now(), updated_at = now()
           WHERE id = $1"#,
        id,
        error
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Asked to stop, as the screen's cancel button does.
pub async fn cancel(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query!(
        r#"UPDATE ingest_jobs
           SET cancel_requested = true, updated_at = now(),
               status = CASE WHEN status = 'queued' THEN 'cancelled' ELSE status END
           WHERE id = $1"#,
        id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Whether the worker should stop; the queued case is already terminal.
pub async fn cancel_requested(pool: &PgPool, id: Uuid) -> Result<bool, StoreError> {
    let requested = sqlx::query_scalar!(
        r#"SELECT cancel_requested AS "requested!" FROM ingest_jobs WHERE id = $1"#,
        id
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or(false);
    Ok(requested)
}

/// The terminal state a cancelled job lands in.
pub async fn cancelled(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query!(
        "UPDATE ingest_jobs SET status = 'cancelled', finished_at = now(), updated_at = now() WHERE id = $1",
        id
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Jobs the previous process was running when it stopped go back on the
/// queue: a restart delays a paste, it does not lose one.
pub async fn recover(pool: &PgPool) -> Result<u64, StoreError> {
    let recovered = sqlx::query!(
        r#"UPDATE ingest_jobs SET status = 'queued', phase = 'queued', updated_at = now()
           WHERE status = 'running'"#
    )
    .execute(pool)
    .await?;
    Ok(recovered.rows_affected())
}

/// The newest jobs across every project, each with the name of the project
/// it went into: the paste screen's widget and the global loads list.
pub async fn recent_jobs(pool: &PgPool, limit: i64) -> Result<Vec<(Job, String)>, StoreError> {
    let jobs = sqlx::query_as!(
        Job,
        r#"SELECT id, project_id, status, phase, sentences, words, new_words,
                  enriched, note, error, created_at,
                  started_at, sliced_at, indexed_at, enriched_at, finished_at, dump_id
           FROM ingest_jobs ORDER BY created_at DESC LIMIT $1"#,
        limit
    )
    .fetch_all(pool)
    .await?;
    let projects = sqlx::query!("SELECT id, name FROM projects")
        .fetch_all(pool)
        .await?;
    Ok(jobs
        .into_iter()
        .map(|job| {
            let name = projects
                .iter()
                .find(|project| project.id == job.project_id)
                .map(|project| project.name.clone())
                .unwrap_or_default();
            (job, name)
        })
        .collect())
}
