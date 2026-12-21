use anyhow::Context;
use marin_config::{LogFormat, MonitoringConfig};
use tracing_subscriber::EnvFilter;

/// Initializes global structured tracing according to [`MonitoringConfig`].
pub fn init_tracing(cfg: &MonitoringConfig) -> anyhow::Result<()> {
    let env_filter = EnvFilter::try_new(&cfg.log_filter)
        .with_context(|| format!("invalid RUST_LOG filter '{}'", cfg.log_filter))?;

    match cfg.log_format {
        LogFormat::Pretty => tracing_subscriber::fmt()
            .with_env_filter(env_filter)
            .pretty()
            .try_init()
            .map_err(|err| anyhow::anyhow!("failed to initialize pretty tracing: {err}")),
        LogFormat::Compact => tracing_subscriber::fmt()
            .with_env_filter(env_filter)
            .compact()
            .try_init()
            .map_err(|err| anyhow::anyhow!("failed to initialize compact tracing: {err}")),
        LogFormat::Json => tracing_subscriber::fmt()
            .with_env_filter(env_filter)
            .json()
            .try_init()
            .map_err(|err| anyhow::anyhow!("failed to initialize json tracing: {err}")),
    }
}
