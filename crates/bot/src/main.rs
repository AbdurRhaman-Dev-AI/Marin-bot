//! MARIN BOT application entrypoint.

mod demo;
mod discord;

use std::sync::Arc;

use anyhow::Context;
use marin_config::AppConfig;
use marin_monitoring::{init_tracing, serve_health, BotMetrics};
use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--demo") {
        return demo::run_demo().await;
    }

    if let Some(idx) = args.iter().position(|arg| arg == "--self-test-voice") {
        let guild_id: u64 = args
            .get(idx + 1)
            .context("missing guild_id for --self-test-voice")?
            .parse()
            .context("invalid guild_id")?;
        let channel_id: u64 = args
            .get(idx + 2)
            .context("missing channel_id for --self-test-voice")?
            .parse()
            .context("invalid channel_id")?;
        let config = AppConfig::from_env().context("failed to load configuration")?;
        config
            .validate(true)
            .context("configuration validation failed")?;
        return discord::run_live_voice_self_test(&config, guild_id, channel_id).await;
    }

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

    let (mut client, music_manager) =
        discord::build_discord_client(&config, Arc::clone(&metrics), shutdown.clone()).await?;

    // Periodic idle-session cleanup task (cancelled gracefully on shutdown).
    let cleanup_music = Arc::clone(&music_manager);
    let cleanup_shutdown = shutdown.clone();
    let cleanup_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            tokio::select! {
                () = cleanup_shutdown.cancelled() => break,
                _ = interval.tick() => {
                    let cleaned = cleanup_music.cleanup_idle_sessions(std::time::Instant::now()).await;
                    if cleaned > 0 {
                        tracing::info!(cleaned, "cleaned up idle guild voice sessions");
                    }
                }
            }
        }
    });

    let shard_manager = Arc::clone(&client.shard_manager);
    let signal_shutdown = shutdown.clone();
    let signal_metrics = Arc::clone(&metrics);
    let signal_music = Arc::clone(&music_manager);

    let signal_handle = tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        tracing::info!("shutdown signal received; stopping MARIN BOT gracefully");
        signal_metrics.set_ready(false);
        signal_music.shutdown_all().await;
        signal_shutdown.cancel();
        shard_manager.shutdown_all().await;
    });

    if let Err(err) = client.start().await {
        metrics.set_ready(false);
        music_manager.shutdown_all().await;
        shutdown.cancel();
        tracing::error!(error = %err, "Discord client exited with error");
        return Err(err).context("Discord client failed");
    }

    cleanup_handle.abort();
    signal_shutdown_complete(signal_handle, health_handle).await;
    tracing::info!("MARIN BOT stopped cleanly");
    Ok(())
}

async fn signal_shutdown_complete(
    signal_handle: tokio::task::JoinHandle<()>,
    health_handle: Option<tokio::task::JoinHandle<()>>,
) {
    signal_handle.abort();
    if let Some(handle) = health_handle {
        if let Err(err) = handle.await {
            tracing::warn!(error = %err, "health server task join failed");
        }
    }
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
