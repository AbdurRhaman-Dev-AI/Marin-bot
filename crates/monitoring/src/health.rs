use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Context;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::metrics::BotMetrics;

/// Builds the lightweight Axum router serving `/health`, `/ready`, and `/metrics`.
pub fn build_health_router(metrics: Arc<BotMetrics>) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route("/ready", get(ready_handler))
        .route("/metrics", get(metrics_handler))
        .with_state(metrics)
}

async fn health_handler(State(metrics): State<Arc<BotMetrics>>) -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "status": "ok",
            "service": "marin-bot",
            "version": metrics.version(),
        })),
    )
}

async fn ready_handler(State(metrics): State<Arc<BotMetrics>>) -> impl IntoResponse {
    if metrics.is_ready() {
        (StatusCode::OK, Json(json!({ "status": "ready" })))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "status": "starting" })),
        )
    }
}

async fn metrics_handler(State(metrics): State<Arc<BotMetrics>>) -> impl IntoResponse {
    (StatusCode::OK, Json(metrics.snapshot()))
}

/// Starts the health & metrics HTTP server until `shutdown` is cancelled.
pub async fn serve_health(
    bind_addr: SocketAddr,
    metrics: Arc<BotMetrics>,
    shutdown: CancellationToken,
) -> anyhow::Result<()> {
    let listener = TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("failed to bind health server on {bind_addr}"))?;

    tracing::info!(%bind_addr, "health server listening");

    axum::serve(listener, build_health_router(metrics))
        .with_graceful_shutdown(shutdown.cancelled_owned())
        .await
        .context("health server terminated unexpectedly")?;

    tracing::info!("health server shut down cleanly");
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;
    use crate::metrics::HealthSnapshot;

    #[tokio::test]
    async fn health_ready_and_metrics_endpoints() {
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let app = build_health_router(Arc::clone(&metrics));

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.expect("body").to_bytes();
        let val: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(val["status"], "ok");
        assert_eq!(val["service"], "marin-bot");
        assert_eq!(val["version"], "0.1.0-test");

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/ready")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

        metrics.set_ready(true);
        metrics.record_track_played();

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/ready")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::OK);

        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/metrics")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(resp.status(), StatusCode::OK);
        let body = resp.into_body().collect().await.expect("body").to_bytes();
        let snap: HealthSnapshot = serde_json::from_slice(&body).expect("snapshot");
        assert!(snap.ready);
        assert_eq!(snap.tracks_played, 1);
    }
}
