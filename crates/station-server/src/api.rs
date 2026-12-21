//! The JSON API: projects, the training queue, a review, and the paste that
//! queues a pipeline run.
//!
//! Everything here sits behind the session guard; the front page is what the
//! public sees. Each handler takes the guard's [`CurrentUser`] and passes its
//! id to the store as the owner — the client never names an owner, and an id
//! that belongs to somebody else is answered as missing.

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use chrono::Utc;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    error::ApiError,
    state::{AppState, CurrentUser},
};
use station_srs::Rating;

/// Every route under `/api`.
pub fn router() -> Router<AppState> {
    Router::new()
        .route("/projects", get(list_projects).post(create_project))
        .route(
            "/projects/{id}",
            axum::routing::patch(rename_project).delete(delete_project),
        )
        .route("/projects/{id}/queue", get(queue))
        .route("/projects/{id}/ingest", axum::routing::post(ingest))
        .route("/projects/{id}/jobs/active", get(active_job))
        .route("/projects/{id}/jobs", get(list_jobs))
        .route("/projects/{id}/review", axum::routing::post(review))
        .route("/jobs/{id}", get(get_job))
        .route("/jobs", get(recent_jobs))
        .route("/jobs/{id}/cancel", axum::routing::post(cancel_job))
        .route("/loads/{dump_id}", get(get_load))
        .route("/loads/{dump_id}/unload", axum::routing::post(unload_load))
        .route(
            "/loads/{dump_id}/restore",
            axum::routing::post(restore_load),
        )
        .route("/projects/{id}/dictionary", get(project_dictionary))
        .route("/projects/{id}/words/{word_id}/helpers", get(word_helpers))
        .route("/projects/{id}/exercise-words", get(exercise_words))
        .route(
            "/projects/{id}/exercise-sets",
            get(list_exercise_sets).post(create_exercise_set),
        )
        .route("/exercise-sets/{id}", get(get_exercise_set))
        .route("/stats", get(statistics))
        .route("/holdout", get(holdout))
        .route("/holdout/probes", get(probes).post(probe))
}

/// `GET /api/projects`: the picker's list, each project with its active word
/// count. A paste names one of these; nothing here picks for the person.
async fn list_projects(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Vec<station_store::ProjectSummary>>, ApiError> {
    Ok(Json(
        station_store::list_project_summaries(&state.pool, user.id).await?,
    ))
}

#[derive(Debug, Deserialize)]
struct CreateProject {
    name: String,
}

async fn create_project(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(request): Json<CreateProject>,
) -> Result<(axum::http::StatusCode, Json<station_store::Project>), ApiError> {
    let name = request.name.trim().to_owned();
    if name.is_empty() {
        return Err(ApiError::bad_request("a project needs a name"));
    }
    let project = station_store::create_project(&state.pool, user.id, &name).await?;
    Ok((axum::http::StatusCode::CREATED, Json(project)))
}

#[derive(Debug, Deserialize)]
struct RenameProject {
    name: String,
}

async fn rename_project(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
    Json(request): Json<RenameProject>,
) -> Result<Json<station_store::Project>, ApiError> {
    let name = request.name.trim().to_owned();
    if name.is_empty() {
        return Err(ApiError::bad_request("a project needs a name"));
    }
    Ok(Json(
        station_store::rename_project(&state.pool, user.id, id, &name).await?,
    ))
}

async fn delete_project(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    station_store::delete_project(&state.pool, user.id, id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// What a training session holds: the cards whose time has come, the new
/// words being introduced, and where the project stands.
#[derive(Debug, serde::Serialize)]
pub struct Queue {
    pub due: Vec<station_store::WordWithCard>,
    pub new: Vec<station_store::WordWithCard>,
    pub stats: station_store::TrainingStats,
}

/// One set's size, as the training screen asks for it.
#[derive(Debug, Deserialize)]
struct QueueRequest {
    size: Option<i64>,
}

async fn queue(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(project_id): Path<Uuid>,
    Query(request): Query<QueueRequest>,
) -> Result<Json<Queue>, ApiError> {
    let now = Utc::now();
    // One number: the set is due cards first, then new words fill the rest —
    // a session settles its debts before it introduces anything.
    let size = request
        .size
        .unwrap_or(state.config.max_due_cards + state.config.max_new_cards)
        .clamp(1, 100);
    let due = station_store::due_cards(&state.pool, user.id, project_id, now, size).await?;
    let room = (size - due.len() as i64).max(0);
    let mut new = station_store::new_words(&state.pool, user.id, project_id, room).await?;
    crate::order::reorder(&mut new, state.config.srs_algorithm);
    let stats = station_store::stats(&state.pool, user.id, project_id, now).await?;
    Ok(Json(Queue { due, new, stats }))
}

/// What the paste screen submits.
#[derive(Debug, Deserialize)]
struct IngestRequest {
    text: String,
    /// The paste screen's opt-in: "This is a conversation I took part in".
    /// Absent means an ordinary paste, and no dialogue analysis.
    #[serde(default)]
    dialogue: bool,
    /// Which script to normalize the paste's words into. Absent or `any`
    /// keeps the input's script.
    #[serde(default)]
    conversion: station_pipeline::Script,
}

/// `POST /api/projects/{id}/ingest`: the paste, queued and answered at once.
///
/// The job outlives this request: the worker picks it up, the row carries the
/// progress, and a screen that leaves and comes back rejoins the same row
/// instead of pasting again.
async fn ingest(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(project_id): Path<Uuid>,
    Json(request): Json<IngestRequest>,
) -> Result<(axum::http::StatusCode, Json<station_store::Job>), ApiError> {
    if request.text.chars().count() > station_pipeline::MAX_PASTE_CHARS {
        return Err(ApiError::bad_request(format!(
            "the paste is longer than {} characters; feed it in parts",
            station_pipeline::MAX_PASTE_CHARS
        )));
    }
    let job = station_store::enqueue(
        &state.pool,
        user.id,
        project_id,
        &request.text,
        request.dialogue,
        request.conversion.as_str(),
    )
    .await?;
    Ok((axum::http::StatusCode::ACCEPTED, Json(job)))
}

/// `GET /api/jobs/{id}`: what the paste screen polls.
async fn get_job(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<Json<station_store::Job>, ApiError> {
    station_store::job(&state.pool, user.id, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("no such job"))
}

/// `POST /api/jobs/{id}/cancel`: the screen's cancel button. Idempotent; the
/// worker notices within half a second and drops the work in flight.
async fn cancel_job(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    station_store::cancel(&state.pool, user.id, id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// `GET /api/projects/{id}/jobs/active`: the job a reloaded screen rejoins,
/// when the project still has one in flight.
async fn active_job(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(project_id): Path<Uuid>,
) -> Result<Json<Option<station_store::Job>>, ApiError> {
    Ok(Json(
        station_store::active_job(&state.pool, user.id, project_id).await?,
    ))
}

/// `GET /api/projects/{id}/jobs`: the project's recent loads, newest first.
async fn list_jobs(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(project_id): Path<Uuid>,
) -> Result<Json<Vec<station_store::Job>>, ApiError> {
    Ok(Json(
        station_store::jobs_for_project(&state.pool, user.id, project_id, 20).await?,
    ))
}

/// `GET /api/jobs`: the newest loads across the caller's projects, each with
/// the project it went into.
#[derive(serde::Serialize)]
struct JobView {
    #[serde(flatten)]
    job: station_store::Job,
    project_name: String,
}

async fn recent_jobs(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Vec<JobView>>, ApiError> {
    let jobs = station_store::recent_jobs(&state.pool, user.id, 50).await?;
    Ok(Json(
        jobs.into_iter()
            .map(|(job, project_name)| JobView { job, project_name })
            .collect(),
    ))
}

/// `GET /api/loads/{dump_id}`: one load and the words it added.
#[derive(serde::Serialize)]
struct LoadView {
    #[serde(flatten)]
    load: station_store::Load,
    words: Vec<station_store::DictionaryWord>,
}

async fn get_load(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(dump_id): Path<Uuid>,
) -> Result<Json<LoadView>, ApiError> {
    let load = station_store::load(&state.pool, user.id, dump_id)
        .await?
        .ok_or_else(|| ApiError::not_found("no such load"))?;
    let words = station_store::words_of_dump(&state.pool, user.id, dump_id).await?;
    Ok(Json(LoadView { load, words }))
}

/// `POST /api/loads/{dump_id}/unload`: take a load out of its project. The
/// words, cards and reviews stay; only the project's membership changes. A
/// load that is not the caller's looks missing.
async fn unload_load(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(dump_id): Path<Uuid>,
) -> Result<Json<station_store::LoadChange>, ApiError> {
    Ok(Json(
        station_store::unload_dump(&state.pool, user.id, dump_id).await?,
    ))
}

/// `POST /api/loads/{dump_id}/restore`: put it back, with exactly the
/// memberships it can justify. Idempotent, like the unload.
async fn restore_load(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(dump_id): Path<Uuid>,
) -> Result<Json<station_store::LoadChange>, ApiError> {
    Ok(Json(
        station_store::restore_dump(&state.pool, user.id, dump_id).await?,
    ))
}

/// `GET /api/stats`: the statistics page's snapshot, the caller's own.
async fn statistics(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<station_store::Statistics>, ApiError> {
    Ok(Json(
        station_store::statistics(&state.pool, user.id, Utc::now()).await?,
    ))
}

/// The algorithm label a pool and its probes carry until a scheduler switch
/// is wired through. The pool's identity never depends on it.
const ALGORITHM: &str = station_store::DEFAULT_ALGORITHM;

/// Draws the pool if the dictionary has enough untrained words, then answers
/// with the whole comparison.
///
/// Selection is lazy and one-way: the first call after 50 untrained words
/// exist assigns the pool, and no later call — under any algorithm — changes
/// it.
async fn holdout(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<station_store::HoldoutReport>, ApiError> {
    station_store::ensure_holdout(
        &state.pool,
        user.id,
        ALGORITHM,
        station_srs::VERSION,
        station_store::DEFAULT_SEED,
    )
    .await?;
    Ok(Json(
        station_store::holdout_report(&state.pool, user.id, Utc::now()).await?,
    ))
}

/// `GET /api/holdout/probes`: the held-out words whose fixed interval is due.
async fn probes(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Json<Vec<station_store::ProbeItem>>, ApiError> {
    station_store::ensure_holdout(
        &state.pool,
        user.id,
        ALGORITHM,
        station_srs::VERSION,
        station_store::DEFAULT_SEED,
    )
    .await?;
    Ok(Json(
        station_store::probe_queue(&state.pool, user.id, Utc::now(), 20).await?,
    ))
}

#[derive(Debug, Deserialize)]
struct ProbeRequest {
    word_id: Uuid,
    /// "again", "hard", "good" or "easy" — the same four buttons.
    rating: String,
}

/// `POST /api/holdout/probes`: one probe rating.
///
/// The interval is inferred from the pool's assignment and the probes already
/// recorded, so a client cannot choose a flattering interval. The review is
/// tagged `is_probe`, carries no card and never touches FSRS memory or the
/// ordinary statistics.
async fn probe(
    State(state): State<AppState>,
    user: CurrentUser,
    Json(request): Json<ProbeRequest>,
) -> Result<Json<station_store::ProbeOutcome>, ApiError> {
    station_store::ensure_holdout(
        &state.pool,
        user.id,
        ALGORITHM,
        station_srs::VERSION,
        station_store::DEFAULT_SEED,
    )
    .await?;
    let rating = parse_rating(&request.rating)?;
    let outcome = station_store::record_probe(
        &state.pool,
        user.id,
        request.word_id,
        rating,
        Utc::now(),
        ALGORITHM,
        station_srs::VERSION,
    )
    .await?;
    Ok(Json(outcome))
}

/// The four buttons' names, shared by ordinary reviews and probes.
fn parse_rating(rating: &str) -> Result<Rating, ApiError> {
    match rating {
        "again" => Ok(Rating::Again),
        "hard" => Ok(Rating::Hard),
        "good" => Ok(Rating::Good),
        "easy" => Ok(Rating::Easy),
        other => Err(ApiError::bad_request(format!(
            "a rating is again, hard, good or easy, not {other:?}"
        ))),
    }
}

/// `GET /api/projects/{id}/dictionary`: a project's whole vocabulary.
#[derive(serde::Serialize)]
struct DictionaryView {
    project: station_store::Project,
    words: Vec<station_store::DictionaryWord>,
}

async fn project_dictionary(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(project_id): Path<Uuid>,
) -> Result<Json<DictionaryView>, ApiError> {
    let project = station_store::project_by_id(&state.pool, user.id, project_id)
        .await?
        .ok_or_else(|| ApiError::not_found("no such project"))?;
    let words = station_store::words_of_project(&state.pool, user.id, project_id).await?;
    Ok(Json(DictionaryView { project, words }))
}

/// `GET /api/projects/{id}/words/{word_id}/helpers`: a word's footholds in the
/// caller's own dictionary.
///
/// The target is returned with its helpers; an empty helper list means the
/// word stands alone. Helpers are never cards: nothing here writes a row.
async fn word_helpers(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((project_id, word_id)): Path<(Uuid, Uuid)>,
) -> Result<Json<station_store::HelperSet>, ApiError> {
    Ok(Json(
        station_store::word_helpers(&state.pool, user.id, project_id, word_id).await?,
    ))
}

/// `GET /api/projects/{id}/exercise-words`: the project's reviewed words,
/// hardest first, with the latest ratings the picker draws as squares.
async fn exercise_words(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(project_id): Path<Uuid>,
) -> Result<Json<Vec<station_store::ExerciseWord>>, ApiError> {
    Ok(Json(
        station_store::exercise_words(
            &state.pool,
            user.id,
            project_id,
            state.config.exercise_rating_window,
        )
        .await?,
    ))
}

/// `GET /api/projects/{id}/exercise-sets`: the project's sets, newest first.
async fn list_exercise_sets(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(project_id): Path<Uuid>,
) -> Result<Json<Vec<station_store::ExerciseSet>>, ApiError> {
    Ok(Json(
        station_store::exercise_sets(&state.pool, user.id, project_id).await?,
    ))
}

#[derive(Debug, Deserialize)]
struct CreateExerciseSet {
    word_ids: Vec<Uuid>,
}

/// `POST /api/projects/{id}/exercise-sets`: queue a generation run for the
/// chosen words. The worker does the gateway work; the screen follows the set.
async fn create_exercise_set(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(project_id): Path<Uuid>,
    Json(request): Json<CreateExerciseSet>,
) -> Result<(axum::http::StatusCode, Json<station_store::ExerciseSet>), ApiError> {
    let word_ids = exercise_word_ids(request.word_ids)?;
    let set =
        station_store::enqueue_exercise_set(&state.pool, user.id, project_id, &word_ids).await?;
    Ok((axum::http::StatusCode::CREATED, Json(set)))
}

/// Deduplicates the picker's word ids and refuses an empty selection. There
/// is no upper bound: the screen deliberately selects whole rating tiers, and
/// a project's reviewed vocabulary can be larger than any fixed batch.
fn exercise_word_ids(raw: Vec<Uuid>) -> Result<Vec<Uuid>, ApiError> {
    let mut word_ids = Vec::new();
    for id in raw {
        if !word_ids.contains(&id) {
            word_ids.push(id);
        }
    }
    if word_ids.is_empty() {
        return Err(ApiError::bad_request(
            "pick at least one word to generate exercises for",
        ));
    }
    Ok(word_ids)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn an_exercise_set_accepts_more_than_twenty_words() {
        let ids: Vec<Uuid> = (0..25).map(|_| Uuid::new_v4()).collect();
        let accepted = exercise_word_ids(ids.clone()).expect("twenty-five words are accepted");
        assert_eq!(accepted, ids);

        let duplicate = exercise_word_ids(vec![ids[0], ids[0], ids[1]])
            .expect("duplicates collapse rather than fail");
        assert_eq!(duplicate, vec![ids[0], ids[1]]);

        let error = exercise_word_ids(Vec::new()).expect_err("an empty set is refused");
        assert_eq!(error.status, axum::http::StatusCode::BAD_REQUEST);
        assert_eq!(
            error.message,
            "pick at least one word to generate exercises for"
        );
    }
}

/// `GET /api/exercise-sets/{id}`: one set with its exercise pages.
async fn get_exercise_set(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<Uuid>,
) -> Result<Json<station_store::ExerciseSetView>, ApiError> {
    station_store::exercise_set_view(&state.pool, user.id, id)
        .await?
        .map(Json)
        .ok_or_else(|| ApiError::not_found("no such exercise set"))
}

#[derive(Debug, Deserialize)]
struct ReviewRequest {
    word_id: Uuid,
    /// "again", "hard", "good" or "easy" — the four buttons.
    rating: String,
}

/// `POST /api/projects/{id}/review`: one self-assessment, answered with the
/// card's new memory and when it comes back.
async fn review(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(project_id): Path<Uuid>,
    Json(request): Json<ReviewRequest>,
) -> Result<Json<station_store::ReviewOutcome>, ApiError> {
    let rating = parse_rating(&request.rating)?;
    let outcome = station_store::review_word(
        &state.pool,
        user.id,
        project_id,
        request.word_id,
        rating,
        Utc::now(),
        &state.scheduler,
    )
    .await?;
    Ok(Json(outcome))
}
