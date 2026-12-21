//! MARIN BOT application entrypoint.

use std::sync::Arc;

use anyhow::Context;
use marin_config::AppConfig;
use marin_monitoring::{init_tracing, serve_health, BotMetrics};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let check_config_only = args.iter().any(|arg| arg == "--check-config");

    let config = AppConfig::from_env().context("failed to load configuration")?;
    config
        .validate(!check_config_only)
        .context("configuration validation failed")?;

    if check_config_only {
        println!(
            "MARIN BOT v{} configuration is valid: {}",
            env!("CARGO_PKG_VERSION"),
            config.sanitized_summary()
        );
        return Ok(());
    }

    init_tracing(&config.monitoring)?;
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        config = %config.sanitized_summary(),
        "starting MARIN BOT"
    );

    let metrics = Arc::new(BotMetrics::new(env!("CARGO_PKG_VERSION")));
    let shutdown = CancellationToken::new();

    let health_handle = if config.monitoring.health_enabled {
        let bind_addr = config.monitoring.health_bind_addr;
        let health_metrics = Arc::clone(&metrics);
        let health_shutdown = shutdown.clone();
        Some(tokio::spawn(async move {
            if let Err(err) = serve_health(bind_addr, health_metrics, health_shutdown).await {
                tracing::error!(error = %err, "health server failed");
            }
        }))
    } else {
        None
    };

    // Milestone 2 wires the Serenity Discord Gateway client here before marking ready.
    metrics.set_ready(true);
    tracing::info!("MARIN BOT foundation runtime ready; awaiting shutdown signal");

    wait_for_shutdown_signal().await;
    tracing::info!("shutdown signal received; stopping MARIN BOT gracefully");
    metrics.set_ready(false);
    shutdown.cancel();

    if let Some(handle) = health_handle {
        if let Err(err) = handle.await {
            tracing::warn!(error = %err, "health server task join failed");
        }
    }

    tracing::info!("MARIN BOT stopped cleanly");
    Ok(())
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm =
            signal(SignalKind::terminate()).expect("failed to install SIGTERM handler");
        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                if let Err(err) = result {
                    tracing::error!(error = %err, "failed to listen for Ctrl+C");
                }
            }
            _ = sigterm.recv() => {}
        }
    }

    #[cfg(not(unix))]
    {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %err, "failed to listen for Ctrl+C");
        }
    }
}
