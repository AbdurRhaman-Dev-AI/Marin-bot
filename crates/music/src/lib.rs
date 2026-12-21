//! Per-guild playback session management and multi-server music orchestration for MARIN BOT.

pub mod manager;
pub mod session;

pub use manager::{BatchEnqueueOutcome, EnqueueOutcome, MusicManager};
pub use session::{GuildSession, SessionSnapshot};
