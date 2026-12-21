use std::time::{Duration, Instant};

use dashmap::DashMap;
use marin_common::{GuildId, MarinError, UserId};

/// Per-guild, per-user, per-command cooldown tracker.
#[derive(Debug)]
pub struct CooldownManager {
    cooldown: Duration,
    entries: DashMap<(GuildId, UserId, String), Instant>,
}

impl CooldownManager {
    pub fn new(cooldown: Duration) -> Self {
        Self {
            cooldown,
            entries: DashMap::new(),
        }
    }

    /// Checks whether the user may invoke `command` in `guild_id` now,
    /// recording the current timestamp if allowed.
    pub fn check_and_record(
        &self,
        guild_id: GuildId,
        user_id: UserId,
        command: &str,
    ) -> Result<(), MarinError> {
        self.check_and_record_at(guild_id, user_id, command, Instant::now())
    }

    /// Deterministic clock-injected variant used by unit tests.
    pub fn check_and_record_at(
        &self,
        guild_id: GuildId,
        user_id: UserId,
        command: &str,
        now: Instant,
    ) -> Result<(), MarinError> {
        if self.cooldown.is_zero() {
            return Ok(());
        }

        let key = (guild_id, user_id, command.to_owned());
        if let Some(last) = self.entries.get(&key) {
            let elapsed = now.saturating_duration_since(*last);
            if elapsed < self.cooldown {
                let remaining = self.cooldown.saturating_sub(elapsed);
                let retry_after_secs = remaining.as_secs().max(1);
                return Err(MarinError::RateLimited { retry_after_secs });
            }
        }

        self.entries.insert(key, now);
        Ok(())
    }

    /// Removes expired cooldown entries to prevent unbounded memory growth.
    pub fn prune_expired(&self) -> usize {
        self.prune_expired_at(Instant::now())
    }

    /// Deterministic pruning helper for unit tests.
    pub fn prune_expired_at(&self, now: Instant) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|_, timestamp| now.saturating_duration_since(*timestamp) < self.cooldown);
        before.saturating_sub(self.entries.len())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_cooldown_and_isolates_guilds() {
        let manager = CooldownManager::new(Duration::from_secs(3));
        let start = Instant::now();
        let g1 = GuildId::from(1);
        let g2 = GuildId::from(2);
        let u1 = UserId::from(10);

        assert!(manager.check_and_record_at(g1, u1, "play", start).is_ok());
        assert!(matches!(
            manager.check_and_record_at(g1, u1, "play", start + Duration::from_secs(1)),
            Err(MarinError::RateLimited { .. })
        ));
        // Different command and different guild are independent.
        assert!(manager.check_and_record_at(g1, u1, "skip", start).is_ok());
        assert!(manager.check_and_record_at(g2, u1, "play", start).is_ok());
        // Expires after cooldown elapses.
        assert!(manager
            .check_and_record_at(g1, u1, "play", start + Duration::from_secs(3))
            .is_ok());
    }

    #[test]
    fn prunes_expired_entries() {
        let manager = CooldownManager::new(Duration::from_secs(2));
        let start = Instant::now();
        assert!(manager
            .check_and_record_at(GuildId::from(1), UserId::from(1), "ping", start)
            .is_ok());
        assert_eq!(manager.len(), 1);
        assert_eq!(manager.prune_expired_at(start + Duration::from_secs(1)), 0);
        assert_eq!(manager.prune_expired_at(start + Duration::from_secs(3)), 1);
        assert!(manager.is_empty());
    }
}
