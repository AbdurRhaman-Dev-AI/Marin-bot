//! Server-specific vote-to-skip and vote-to-stop session tracking.

use std::collections::HashSet;

use dashmap::DashMap;
use marin_common::{GuildId, UserId};

/// Supported community voting actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VoteKind {
    Skip,
    Stop,
}

/// Outcome of recording a user's vote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoteOutcome {
    Passed { required: usize },
    Recorded { current: usize, required: usize },
    AlreadyVoted { current: usize, required: usize },
}

/// Manages active vote sessions isolated by `(GuildId, VoteKind)`.
#[derive(Debug, Default)]
pub struct VoteManager {
    votes: DashMap<(GuildId, VoteKind), HashSet<UserId>>,
}

impl VoteManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Computes required votes as `ceil(listener_count * ratio)` (minimum 1).
    pub fn required_votes(listener_count: usize, ratio: f32) -> usize {
        let clamped_ratio = if ratio.is_finite() {
            f64::from(ratio.clamp(0.1, 1.0))
        } else {
            0.5
        };
        #[allow(clippy::cast_precision_loss)]
        let listeners = listener_count.max(1) as f64;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let needed = (listeners * clamped_ratio).ceil() as usize;
        needed.max(1)
    }

    /// Records a vote and clears the session automatically once threshold is reached.
    pub fn cast_vote(
        &self,
        guild_id: GuildId,
        kind: VoteKind,
        voter: UserId,
        listener_count: usize,
        ratio: f32,
    ) -> VoteOutcome {
        let required = Self::required_votes(listener_count, ratio);
        let key = (guild_id, kind);
        let mut entry = self.votes.entry(key).or_default();
        let inserted = entry.insert(voter);
        let current = entry.len();

        if current >= required {
            drop(entry);
            self.votes.remove(&key);
            return VoteOutcome::Passed { required };
        }
        if inserted {
            VoteOutcome::Recorded { current, required }
        } else {
            VoteOutcome::AlreadyVoted { current, required }
        }
    }

    /// Clears all active votes for a guild (call on track advance or stop).
    pub fn reset_guild(&self, guild_id: GuildId) {
        self.votes.remove(&(guild_id, VoteKind::Skip));
        self.votes.remove(&(guild_id, VoteKind::Stop));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_thresholds_prevents_duplicates_and_resets() {
        let vm = VoteManager::new();
        let g1 = GuildId::from(1);
        let g2 = GuildId::from(2);
        assert_eq!(VoteManager::required_votes(4, 0.5), 2);
        assert_eq!(VoteManager::required_votes(5, 0.5), 3);
        assert_eq!(VoteManager::required_votes(1, 0.5), 1);

        assert_eq!(
            vm.cast_vote(g1, VoteKind::Skip, UserId::from(1), 4, 0.5),
            VoteOutcome::Recorded {
                current: 1,
                required: 2
            }
        );
        assert_eq!(
            vm.cast_vote(g1, VoteKind::Skip, UserId::from(1), 4, 0.5),
            VoteOutcome::AlreadyVoted {
                current: 1,
                required: 2
            }
        );
        // Other guild is isolated
        assert_eq!(
            vm.cast_vote(g2, VoteKind::Skip, UserId::from(2), 4, 0.5),
            VoteOutcome::Recorded {
                current: 1,
                required: 2
            }
        );
        assert_eq!(
            vm.cast_vote(g1, VoteKind::Skip, UserId::from(2), 4, 0.5),
            VoteOutcome::Passed { required: 2 }
        );
        // Reset clears remaining guild votes
        vm.reset_guild(g2);
        assert_eq!(
            vm.cast_vote(g2, VoteKind::Skip, UserId::from(2), 4, 0.5),
            VoteOutcome::Recorded {
                current: 1,
                required: 2
            }
        );
    }
}
