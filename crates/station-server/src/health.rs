//! The probes, on their own port.
//!
//! Liveness touches nothing: a database failover is a pause, not a crash
//! loop. Readiness queries the pool, so a pod that cannot serve leaves the
//! Service.

use axum::{Router, routing::get};
use station_store::Pool;
use std::net::SocketAddr;

/// Serves `/healthz` and `/readyz` on `bind` until the process ends.
pub async fn serve(bind: SocketAddr, pool: Pool) -> std::io::Result<()> {
    let app = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/readyz",
            get(move || {
                let pool = pool.clone();
                async move {
                    match station_store::ready(&pool).await {
                        Ok(()) => axum::http::StatusCode::OK,
                        Err(source) => {
                            tracing::warn!("readiness: {source}");
                            axum::http::StatusCode::SERVICE_UNAVAILABLE
                        }
                    }
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind(bind).await?;
    axum::serve(listener, app).await
}
