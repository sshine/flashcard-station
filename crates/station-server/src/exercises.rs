//! The exercise worker: one generation set at a time, outliving the request
//! that queued it. The screen watches the set row and reads the stored
//! artifacts after it lands.

use std::time::Duration;

/// Starts the loop, first re-queueing sets a previous process left running.
pub fn spawn(pool: station_store::Pool, llm: station_pipeline::Llm) {
    tokio::spawn(async move {
        match station_store::recover_exercise_sets(&pool).await {
            Ok(recovered) if recovered > 0 => {
                tracing::info!(recovered, "re-queued interrupted exercise sets");
            }
            Ok(_) => {}
            Err(err) => tracing::error!(%err, "could not recover exercise sets"),
        }
        loop {
            match station_store::claim_exercise_set(&pool).await {
                Ok(Some((set, owner_id))) => {
                    run(&pool, &llm, owner_id, set).await;
                }
                Ok(None) => tokio::time::sleep(Duration::from_secs(1)).await,
                Err(err) => {
                    tracing::error!(%err, "could not claim an exercise set");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });
}

async fn run(
    pool: &station_store::Pool,
    llm: &station_pipeline::Llm,
    owner_id: uuid::Uuid,
    set: station_store::ExerciseSet,
) {
    match station_pipeline::exercise::generate_set(llm, pool, owner_id, set.project_id, set.id)
        .await
    {
        Ok(report) => {
            if let Err(err) = station_store::finish_exercise_set(pool, set.id, &report.note()).await
            {
                tracing::error!(%err, "could not mark the exercise set done");
            }
        }
        Err(err) => {
            tracing::warn!(%err, "exercise generation failed");
            let _ = station_store::fail_exercise_set(pool, set.id, &err.to_string()).await;
        }
    }
}
