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
    /// True when the paste was marked as a conversation the learner took part
    /// in, which is what opts it into dialogue analysis.
    pub dialogue: bool,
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
    /// When the load this job made was unloaded, if it was. The loads lists
    /// mark those rows and offer the restore.
    pub unloaded_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Queues a paste and hands back the job to watch. The project must belong to
/// the caller; another owner's id is answered as a missing project.
///
/// `dialogue` is the paste screen's opt-in: true stores `analysis_mode =
/// 'dialogue'`, and the worker then asks the gateway for difficulty hints.
/// `script` is the paste's conversion preference (`simplified`,
/// `traditional`, or `any`), carried to the worker that slices it.
pub async fn enqueue(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    text: &str,
    dialogue: bool,
    script: &str,
) -> Result<Job, StoreError> {
    let job = sqlx::query_as!(
        Job,
        r#"INSERT INTO ingest_jobs (project_id, text, analysis_mode, script)
           SELECT p.id, $3, CASE WHEN $4::boolean THEN 'dialogue' ELSE 'text' END, $5
           FROM projects p WHERE p.id = $1 AND p.owner_id = $2
           RETURNING id, project_id, (analysis_mode = 'dialogue') AS "dialogue!",
                     status, phase, sentences, words, new_words,
                     enriched, note, error, created_at,
                     started_at, sliced_at, indexed_at, enriched_at, finished_at, dump_id,
                     NULL::timestamptz AS unloaded_at"#,
        project_id,
        owner_id,
        text,
        dialogue,
        script
    )
    .fetch_optional(pool)
    .await?
    .ok_or(StoreError::NoProjectById(project_id))?;
    Ok(job)
}

/// The oldest queued job, claimed for this worker. SKIP LOCKED so a second
/// worker (a rolling deploy) never picks the same row.
///
/// The pair after the job is its text and its script preference: the worker
/// needs both to run the slice prompt.
pub async fn claim(pool: &PgPool) -> Result<Option<(Job, String, String)>, StoreError> {
    let claimed = sqlx::query!(
        r#"UPDATE ingest_jobs
           SET status = 'running', phase = 'slicing', started_at = now(), updated_at = now()
           WHERE id = (SELECT id FROM ingest_jobs
                       WHERE status = 'queued'
                       ORDER BY created_at
                       LIMIT 1 FOR UPDATE SKIP LOCKED)
           RETURNING id, project_id, (analysis_mode = 'dialogue') AS "dialogue!",
                     status, phase, sentences, words, new_words,
                     enriched, note, error, created_at,
                     started_at, sliced_at, indexed_at, enriched_at, finished_at, dump_id,
                     (SELECT unloaded_at FROM dumps WHERE id = ingest_jobs.dump_id) AS unloaded_at,
                     text, script"#
    )
    .fetch_optional(pool)
    .await?;
    Ok(claimed.map(|row| {
        (
            Job {
                id: row.id,
                project_id: row.project_id,
                dialogue: row.dialogue,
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
                unloaded_at: row.unloaded_at,
            },
            row.text,
            row.script,
        )
    }))
}

/// A job by id, for a screen that is following or rejoining one. The job's
/// project must be the caller's.
pub async fn job(pool: &PgPool, owner_id: Uuid, id: Uuid) -> Result<Option<Job>, StoreError> {
    let job = sqlx::query_as!(
        Job,
        r#"SELECT j.id, j.project_id, (j.analysis_mode = 'dialogue') AS "dialogue!",
                  j.status, j.phase, j.sentences, j.words, j.new_words,
                  j.enriched, j.note, j.error, j.created_at,
                  j.started_at, j.sliced_at, j.indexed_at, j.enriched_at, j.finished_at, j.dump_id,
                  d.unloaded_at
           FROM ingest_jobs j JOIN projects p ON p.id = j.project_id
           LEFT JOIN dumps d ON d.id = j.dump_id
           WHERE j.id = $1 AND p.owner_id = $2"#,
        id,
        owner_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(job)
}

/// The owner of a job's project. The worker claimed the job and uses this to
/// file the dump's words into the right dictionary.
pub async fn project_owner(pool: &PgPool, project_id: Uuid) -> Result<Option<Uuid>, StoreError> {
    let owner = sqlx::query_scalar!("SELECT owner_id FROM projects WHERE id = $1", project_id)
        .fetch_optional(pool)
        .await?;
    Ok(owner)
}

/// The newest job of a project that is still in flight, so a reloaded screen
/// can rejoin the work instead of starting another paste.
pub async fn active_job(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<Option<Job>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let job = sqlx::query_as!(
        Job,
        r#"SELECT j.id, j.project_id, (j.analysis_mode = 'dialogue') AS "dialogue!",
                  j.status, j.phase, j.sentences, j.words, j.new_words,
                  j.enriched, j.note, j.error, j.created_at,
                  j.started_at, j.sliced_at, j.indexed_at, j.enriched_at, j.finished_at, j.dump_id,
                  d.unloaded_at
           FROM ingest_jobs j JOIN projects p ON p.id = j.project_id
           LEFT JOIN dumps d ON d.id = j.dump_id
           WHERE j.project_id = $1 AND p.owner_id = $2 AND j.status IN ('queued', 'running')
           ORDER BY j.created_at DESC LIMIT 1"#,
        project_id,
        owner_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(job)
}

/// The project's recent loads, newest first: the history the paste screen
/// lists so a finished job does not have to live in the active slot.
pub async fn jobs_for_project(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
    limit: i64,
) -> Result<Vec<Job>, StoreError> {
    crate::ensure_project(pool, owner_id, project_id).await?;
    let jobs = sqlx::query_as!(
        Job,
        r#"SELECT j.id, j.project_id, (j.analysis_mode = 'dialogue') AS "dialogue!",
                  j.status, j.phase, j.sentences, j.words, j.new_words,
                  j.enriched, j.note, j.error, j.created_at,
                  j.started_at, j.sliced_at, j.indexed_at, j.enriched_at, j.finished_at, j.dump_id,
                  d.unloaded_at
           FROM ingest_jobs j JOIN projects p ON p.id = j.project_id
           LEFT JOIN dumps d ON d.id = j.dump_id
           WHERE j.project_id = $1 AND p.owner_id = $2
           ORDER BY j.created_at DESC LIMIT $3"#,
        project_id,
        owner_id,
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

/// Asked to stop, as the screen's cancel button does. Only the project's
/// owner can cancel it.
pub async fn cancel(pool: &PgPool, owner_id: Uuid, id: Uuid) -> Result<(), StoreError> {
    let cancelled = sqlx::query!(
        r#"UPDATE ingest_jobs
           SET cancel_requested = true, updated_at = now(),
               status = CASE WHEN status = 'queued' THEN 'cancelled' ELSE status END
           WHERE id = $1
             AND project_id IN (SELECT id FROM projects WHERE owner_id = $2)"#,
        id,
        owner_id
    )
    .execute(pool)
    .await?
    .rows_affected();
    if cancelled == 0 {
        return Err(StoreError::NoJob(id));
    }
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

/// The newest jobs across the caller's projects, each with the name of the
/// project it went into: the paste screen's widget and the global loads list.
pub async fn recent_jobs(
    pool: &PgPool,
    owner_id: Uuid,
    limit: i64,
) -> Result<Vec<(Job, String)>, StoreError> {
    let jobs = sqlx::query_as!(
        Job,
        r#"SELECT j.id, j.project_id, (j.analysis_mode = 'dialogue') AS "dialogue!",
                  j.status, j.phase, j.sentences, j.words, j.new_words,
                  j.enriched, j.note, j.error, j.created_at,
                  j.started_at, j.sliced_at, j.indexed_at, j.enriched_at, j.finished_at, j.dump_id,
                  d.unloaded_at
           FROM ingest_jobs j JOIN projects p ON p.id = j.project_id
           LEFT JOIN dumps d ON d.id = j.dump_id
           WHERE p.owner_id = $2
           ORDER BY j.created_at DESC LIMIT $1"#,
        limit,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    let projects = sqlx::query!(
        "SELECT id, name FROM projects WHERE owner_id = $1",
        owner_id
    )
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
