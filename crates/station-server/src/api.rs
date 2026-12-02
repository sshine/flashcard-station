//! The JSON API: projects, the training queue, a review, and the paste that
//! runs the pipeline.
//!
//! Everything here sits behind the session guard; the agent pages and the
//! front page are what the public sees.

use std::convert::Infallible;

use axum::{
    Json, Router,
    extract::{Path, State},
    response::sse::{Event, KeepAlive, Sse},
    routing::get,
};
use chrono::Utc;
use futures_core::stream::Stream;
use serde::Deserialize;
use tokio::sync::mpsc;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::ReceiverStream;
use uuid::Uuid;

use crate::{error::ApiError, state::AppState};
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
        .route("/projects/{id}/review", axum::routing::post(review))
}

async fn list_projects(
    State(state): State<AppState>,
) -> Result<Json<Vec<station_store::Project>>, ApiError> {
    Ok(Json(station_store::list_projects(&state.pool).await?))
}

#[derive(Debug, Deserialize)]
struct CreateProject {
    name: String,
}

async fn create_project(
    State(state): State<AppState>,
    Json(request): Json<CreateProject>,
) -> Result<(axum::http::StatusCode, Json<station_store::Project>), ApiError> {
    let name = request.name.trim().to_owned();
    if name.is_empty() {
        return Err(ApiError::bad_request("a project needs a name"));
    }
    let project = station_store::create_project(&state.pool, &name).await?;
    Ok((axum::http::StatusCode::CREATED, Json(project)))
}

#[derive(Debug, Deserialize)]
struct RenameProject {
    name: String,
}

async fn rename_project(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(request): Json<RenameProject>,
) -> Result<Json<station_store::Project>, ApiError> {
    let name = request.name.trim().to_owned();
    if name.is_empty() {
        return Err(ApiError::bad_request("a project needs a name"));
    }
    Ok(Json(
        station_store::rename_project(&state.pool, id, &name).await?,
    ))
}

async fn delete_project(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    station_store::delete_project(&state.pool, id).await?;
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

async fn queue(
    State(state): State<AppState>,
    Path(project_id): Path<Uuid>,
) -> Result<Json<Queue>, ApiError> {
    let now = Utc::now();
    let due =
        station_store::due_cards(&state.pool, project_id, now, state.config.max_due_cards).await?;
    let new = station_store::new_words(&state.pool, project_id, state.config.max_new_cards).await?;
    let stats = station_store::stats(&state.pool, project_id, now).await?;
    Ok(Json(Queue { due, new, stats }))
}

/// What the paste screen submits.
#[derive(Debug, Deserialize)]
struct IngestRequest {
    text: String,
}

/// What the stream sends: the pipeline's phases, or the failure that stopped
/// it. `untagged`, so a phase serializes exactly as the pipeline defines it
/// and a failure reads the same way.
#[derive(Debug, serde::Serialize)]
#[serde(untagged)]
enum StreamItem {
    Phase(station_pipeline::PhaseEvent),
    Failed { message: String },
}

/// `POST /api/projects/{id}/ingest`: the paste, answered as the pipeline's
/// progress, one server-sent event per phase.
///
/// The pipeline runs on whatever this connection leaves behind — a closed
/// tab does not un-index a dump.
async fn ingest(
    State(state): State<AppState>,
    Path(project_id): Path<Uuid>,
    Json(request): Json<IngestRequest>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    if request.text.chars().count() > station_pipeline::MAX_PASTE_CHARS {
        return Err(ApiError::bad_request(format!(
            "the paste is longer than {} characters; feed it in parts",
            station_pipeline::MAX_PASTE_CHARS
        )));
    }

    let (items, item_rx) = mpsc::channel::<StreamItem>(16);

    let pool = state.pool.clone();
    let llm = state.llm.clone();
    let text = request.text;
    tokio::spawn(async move {
        let (phases, mut phase_rx) = mpsc::channel::<station_pipeline::PhaseEvent>(16);

        // The phases drain while the pipeline runs; both see this block's
        // own copies, so nothing borrows across a spawn.
        let items_for_error = items.clone();
        let forward = tokio::spawn(async move {
            while let Some(phase) = phase_rx.recv().await {
                if items.send(StreamItem::Phase(phase)).await.is_err() {
                    // The listener is gone; the pipeline still finishes, and
                    // the archive still fills.
                    break;
                }
            }
        });

        let outcome = station_pipeline::ingest(&llm, &pool, project_id, &text, phases).await;
        if let Err(err) = outcome {
            let _ = items_for_error
                .send(StreamItem::Failed {
                    message: err.to_string(),
                })
                .await;
        }
        // The pipeline has dropped its sender, so the forwarder ends now.
        let _ = forward.await;
    });

    let stream = ReceiverStream::new(item_rx).map(|item| {
        Ok(Event::default()
            .json_data(item)
            // StreamItem is always Serialize; the map closure cannot fail.
            .unwrap_or_else(|_| Event::default().data("{\"phase\":\"failed\"}")))
    });

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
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
    Path(project_id): Path<Uuid>,
    Json(request): Json<ReviewRequest>,
) -> Result<Json<station_store::ReviewOutcome>, ApiError> {
    let rating = match request.rating.as_str() {
        "again" => Rating::Again,
        "hard" => Rating::Hard,
        "good" => Rating::Good,
        "easy" => Rating::Easy,
        other => {
            return Err(ApiError::bad_request(format!(
                "a rating is again, hard, good or easy, not {other:?}"
            )));
        }
    };
    let outcome = station_store::review_word(
        &state.pool,
        project_id,
        request.word_id,
        rating,
        Utc::now(),
        &state.scheduler,
    )
    .await?;
    Ok(Json(outcome))
}
