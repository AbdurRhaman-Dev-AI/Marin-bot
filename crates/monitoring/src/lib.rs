//! Structured logging, lightweight atomic metrics, and HTTP health endpoints for MARIN BOT.

pub mod health;
pub mod logging;
pub mod metrics;

pub use health::{build_health_router, serve_health};
pub use logging::init_tracing;
pub use metrics::{BotMetrics, HealthSnapshot};
