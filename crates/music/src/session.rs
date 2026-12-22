use std::time::{Duration, Instant};

use marin_audio::AudioFilterConfig;
use marin_common::{ChannelId, GuildId, PlaybackState, RepeatMode, Track};
use marin_queue::GuildQueue;

/// Isolated playback state and bounded queue for a single Discord guild.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct GuildSession {
    pub guild_id: GuildId,
    pub state: PlaybackState,
    pub voice_channel: Option<ChannelId>,
    pub current_track: Option<Track>,
    pub queue: GuildQueue,
    pub volume: u8,
    pub pre_mute_volume: Option<u8>,
    pub repeat_mode: RepeatMode,
    pub shuffle: bool,
    pub autoplay: bool,
    pub twenty_four_seven: bool,
    pub filter: AudioFilterConfig,
    pub position_ms: u64,
    pub started_at: Option<Instant>,
    pub last_activity: Instant,
    pub worker_active: bool,
}

impl GuildSession {
    pub fn new(guild_id: GuildId, default_volume: u8, max_queue_size: usize) -> Self {
        Self {
            guild_id,
            state: PlaybackState::Idle,
            voice_channel: None,
            current_track: None,
            queue: GuildQueue::new(max_queue_size),
            volume: default_volume.min(200),
            pre_mute_volume: None,
            repeat_mode: RepeatMode::Off,
            shuffle: false,
            autoplay: false,
            twenty_four_seven: false,
            filter: AudioFilterConfig::off(),
            position_ms: 0,
            started_at: None,
            last_activity: Instant::now(),
            worker_active: false,
        }
    }

    /// Computes accurate current playback position in milliseconds.
    pub fn current_position_ms(&self, now: Instant) -> u64 {
        let elapsed = match (self.state, self.started_at) {
            (PlaybackState::Playing, Some(started)) => {
                u64::try_from(now.saturating_duration_since(started).as_millis())
                    .unwrap_or(u64::MAX)
            }
            _ => 0,
        };
        self.position_ms.saturating_add(elapsed)
    }

    /// Marks activity timestamp for idle-disconnect tracking.
    pub fn touch(&mut self, now: Instant) {
        self.last_activity = now;
    }

    /// Returns `true` when this session qualifies for idle disconnect cleanup.
    pub fn is_idle_expired(&self, now: Instant, idle_timeout: Duration) -> bool {
        if self.twenty_four_seven {
            return false;
        }
        matches!(self.state, PlaybackState::Idle | PlaybackState::Stopped)
            && self.queue.is_empty()
            && now.saturating_duration_since(self.last_activity) >= idle_timeout
    }

    /// Returns `true` when there is an active track to recover after a paused stream drop.
    pub const fn seek_recover_possible(&self) -> bool {
        self.current_track.is_some()
    }

    pub fn snapshot(&self, now: Instant) -> SessionSnapshot {
        SessionSnapshot {
            guild_id: self.guild_id,
            state: self.state,
            voice_channel: self.voice_channel,
            current_track: self.current_track.clone(),
            queue_len: self.queue.len(),
            has_previous: self.queue.has_previous(),
            volume: self.volume,
            is_muted: self.volume == 0,
            repeat_mode: self.repeat_mode,
            shuffle: self.shuffle,
            autoplay: self.autoplay,
            twenty_four_seven: self.twenty_four_seven,
            filter: self.filter,
            position_ms: self.current_position_ms(now),
            worker_active: self.worker_active,
        }
    }
}

/// Immutable snapshot of a guild session suitable for Discord UI embeds and API responses.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone)]
pub struct SessionSnapshot {
    pub guild_id: GuildId,
    pub state: PlaybackState,
    pub voice_channel: Option<ChannelId>,
    pub current_track: Option<Track>,
    pub queue_len: usize,
    pub has_previous: bool,
    pub volume: u8,
    pub is_muted: bool,
    pub repeat_mode: RepeatMode,
    pub shuffle: bool,
    pub autoplay: bool,
    pub twenty_four_seven: bool,
    pub filter: AudioFilterConfig,
    pub position_ms: u64,
    pub worker_active: bool,
}
