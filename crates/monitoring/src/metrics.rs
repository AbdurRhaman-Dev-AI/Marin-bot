use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// Serializable snapshot returned by the `/metrics` endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthSnapshot {
    pub service: String,
    pub version: String,
    pub uptime_secs: u64,
    pub ready: bool,
    pub active_guilds: u64,
    pub active_voice_sessions: u64,
    pub tracks_played: u64,
    pub playlists_imported: u64,
    pub provider_errors: u64,
    pub db_errors: u64,
    pub command_invocations: u64,
    pub reconnect_attempts: u64,
}

/// Lock-free atomic metrics container shared across bot subsystems.
#[derive(Debug)]
pub struct BotMetrics {
    version: String,
    started_at: Instant,
    ready: AtomicBool,
    active_guilds: AtomicU64,
    active_voice_sessions: AtomicU64,
    tracks_played: AtomicU64,
    playlists_imported: AtomicU64,
    provider_errors: AtomicU64,
    db_errors: AtomicU64,
    command_invocations: AtomicU64,
    reconnect_attempts: AtomicU64,
}

impl BotMetrics {
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            started_at: Instant::now(),
            ready: AtomicBool::new(false),
            active_guilds: AtomicU64::new(0),
            active_voice_sessions: AtomicU64::new(0),
            tracks_played: AtomicU64::new(0),
            playlists_imported: AtomicU64::new(0),
            provider_errors: AtomicU64::new(0),
            db_errors: AtomicU64::new(0),
            command_invocations: AtomicU64::new(0),
            reconnect_attempts: AtomicU64::new(0),
        }
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::Release);
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub fn inc_active_guilds(&self) {
        self.active_guilds.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dec_active_guilds(&self) {
        saturating_dec(&self.active_guilds);
    }

    pub fn inc_active_voice_sessions(&self) {
        self.active_voice_sessions.fetch_add(1, Ordering::Relaxed);
    }

    pub fn dec_active_voice_sessions(&self) {
        saturating_dec(&self.active_voice_sessions);
    }

    pub fn record_track_played(&self) {
        self.tracks_played.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_playlist_imported(&self) {
        self.playlists_imported.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_provider_error(&self) {
        self.provider_errors.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_db_error(&self) {
        self.db_errors.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_command_invocation(&self) {
        self.command_invocations.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_reconnect_attempt(&self) {
        self.reconnect_attempts.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> HealthSnapshot {
        HealthSnapshot {
            service: "marin-bot".to_owned(),
            version: self.version.clone(),
            uptime_secs: self.started_at.elapsed().as_secs(),
            ready: self.is_ready(),
            active_guilds: self.active_guilds.load(Ordering::Relaxed),
            active_voice_sessions: self.active_voice_sessions.load(Ordering::Relaxed),
            tracks_played: self.tracks_played.load(Ordering::Relaxed),
            playlists_imported: self.playlists_imported.load(Ordering::Relaxed),
            provider_errors: self.provider_errors.load(Ordering::Relaxed),
            db_errors: self.db_errors.load(Ordering::Relaxed),
            command_invocations: self.command_invocations.load(Ordering::Relaxed),
            reconnect_attempts: self.reconnect_attempts.load(Ordering::Relaxed),
        }
    }
}

fn saturating_dec(counter: &AtomicU64) {
    let mut current = counter.load(Ordering::Relaxed);
    while current > 0 {
        match counter.compare_exchange_weak(
            current,
            current - 1,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_and_saturating_decrement() {
        let metrics = BotMetrics::new("0.1.0");
        assert!(!metrics.is_ready());
        metrics.dec_active_guilds();
        metrics.dec_active_voice_sessions();
        assert_eq!(metrics.snapshot().active_guilds, 0);
        assert_eq!(metrics.snapshot().active_voice_sessions, 0);

        metrics.set_ready(true);
        metrics.inc_active_guilds();
        metrics.inc_active_guilds();
        metrics.dec_active_guilds();
        metrics.inc_active_voice_sessions();
        metrics.record_track_played();
        metrics.record_playlist_imported();
        metrics.record_provider_error();
        metrics.record_db_error();
        metrics.record_command_invocation();
        metrics.record_reconnect_attempt();

        let snap = metrics.snapshot();
        assert!(snap.ready);
        assert_eq!(snap.service, "marin-bot");
        assert_eq!(snap.version, "0.1.0");
        assert_eq!(snap.active_guilds, 1);
        assert_eq!(snap.active_voice_sessions, 1);
        assert_eq!(snap.tracks_played, 1);
        assert_eq!(snap.playlists_imported, 1);
        assert_eq!(snap.provider_errors, 1);
        assert_eq!(snap.db_errors, 1);
        assert_eq!(snap.command_invocations, 1);
        assert_eq!(snap.reconnect_attempts, 1);
    }
}
