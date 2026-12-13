//! The ingest worker: one job at a time, outliving every request that asked
//! for it. The request only enqueues; the work, the progress and the outcome
//! live in the `ingest_jobs` row, so a reload or a navigated-away tab can
//! rejoin a paste that is already running.

use std::time::Duration;

use station_pipeline::PhaseEvent;
use tokio::sync::mpsc;
use uuid::Uuid;

/// Starts the loop. The first thing it does is put interrupted jobs back on
/// the queue: a restart delays a paste, it does not lose one.
pub fn spawn(pool: station_store::Pool, llm: station_pipeline::Llm) {
    tokio::spawn(async move {
        match station_store::recover(&pool).await {
            Ok(recovered) if recovered > 0 => {
                tracing::info!(recovered, "re-queued interrupted ingests");
            }
            Ok(_) => {}
            Err(err) => tracing::error!(%err, "could not recover ingest jobs"),
        }
        loop {
            match station_store::claim(&pool).await {
                Ok(Some((job, text, script))) => {
                    // The job's project names its owner; the dump's words go
                    // into that person's dictionary, not a shared one.
                    match station_store::project_owner(&pool, job.project_id).await {
                        Ok(Some(owner_id)) => {
                            run(
                                &pool,
                                &llm,
                                owner_id,
                                job,
                                text,
                                station_pipeline::Script::from_stored(&script),
                            )
                            .await;
                        }
                        Ok(None) => {
                            // The project vanished between the claim and the
                            // lookup; its job cascaded with it. Drop the work.
                            tracing::warn!(
                                job = %job.id,
                                "claimed a job whose project no longer exists"
                            );
                        }
                        Err(err) => {
                            tracing::error!(%err, "could not find an ingest job's owner");
                            let _ = station_store::failed(
                                &pool,
                                job.id,
                                "the job's project could not be read",
                            )
                            .await;
                        }
                    }
                }
                Ok(None) => tokio::time::sleep(Duration::from_secs(1)).await,
                Err(err) => {
                    tracing::error!(%err, "could not claim an ingest job");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });
}

/// One paste, from the claimed row to its terminal state.
async fn run(
    pool: &station_store::Pool,
    llm: &station_pipeline::Llm,
    owner_id: Uuid,
    job: station_store::Job,
    text: String,
    script: station_pipeline::Script,
) {
    let (progress_tx, mut progress_rx) = mpsc::channel::<PhaseEvent>(16);

    // The pipeline's phases become the row's columns, which is what every
    // screen reads; a screen that reconnects later reads the same row.
    let forward = {
        let pool = pool.clone();
        let id = job.id;
        tokio::spawn(async move {
            while let Some(event) = progress_rx.recv().await {
                let result = match event {
                    PhaseEvent::Slicing => Ok(()),
                    PhaseEvent::Sliced => station_store::sliced(&pool, id).await,
                    PhaseEvent::Indexed { dump_id, counts } => {
                        station_store::indexed(
                            &pool,
                            id,
                            dump_id,
                            counts.sentences as i32,
                            counts.distinct_words as i32,
                            counts.new_words as i32,
                        )
                        .await
                    }
                    PhaseEvent::Enriched { looked_up } => {
                        station_store::enriched(&pool, id, looked_up as i64).await
                    }
                    PhaseEvent::Done { .. } => Ok(()),
                };
                if let Err(err) = result {
                    tracing::warn!(%err, "could not record ingest progress");
                }
            }
        })
    };

    // Boxed so the cancelled arm can drop it. A completed future has already
    // dropped its locals, including the progress sender; a cancelled one has
    // not, and while it holds the sender the forward task waits on a channel
    // that never closes — one cancel would wedge the worker for every later
    // paste. Dropping the future closes the channel so the forward can end.
    let mut ingest = Box::pin(station_pipeline::ingest(
        llm,
        pool,
        owner_id,
        job.project_id,
        &text,
        station_pipeline::IngestOptions {
            dialogue: job.dialogue,
            script,
        },
        progress_tx,
    ));

    // The cancel button flips a column; the select turns that into a dropped
    // future — the request in flight goes with it.
    let outcome = tokio::select! {
        result = &mut ingest => Some(result),
        _ = cancelled(pool, job.id) => None,
    };
    drop(ingest);

    match outcome {
        Some(Ok(report)) => {
            if let Err(err) = station_store::finished(pool, job.id, &report.note).await {
                tracing::error!(%err, "could not mark the ingest done");
            }
        }
        Some(Err(err)) => {
            tracing::warn!(%err, "ingest failed");
            let _ = station_store::failed(pool, job.id, &err.to_string()).await;
        }
        None => {
            tracing::info!(job = %job.id, "ingest cancelled");
            let _ = station_store::cancelled(pool, job.id).await;
        }
    }

    let _ = forward.await;
}

/// Resolves once the row says the screen pressed cancel.
async fn cancelled(pool: &station_store::Pool, id: Uuid) {
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if matches!(station_store::cancel_requested(pool, id).await, Ok(true)) {
            return;
        }
    }
}
