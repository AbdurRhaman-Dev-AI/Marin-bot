use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use dashmap::DashMap;
use marin_common::{ChannelId, GuildId, MarinError};
use serenity::model::id::{ChannelId as SerenityChannelId, GuildId as SerenityGuildId};
use songbird::tracks::{PlayMode, TrackHandle, TrackState};
use songbird::{Event, EventContext, EventHandler as SongbirdEventHandler, Songbird, TrackEvent};
use tokio::sync::{mpsc, Mutex};

use crate::filters::AudioFilterConfig;
use crate::source::{
    build_streaming_http_client, clamp_volume_gain, AudioPipeline, PlayableSource,
};

/// Bounded exponential backoff policy for voice connection retries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    pub max_attempts: u32,
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay_ms: 250,
            max_delay_ms: 4_000,
        }
    }
}

impl ReconnectPolicy {
    /// Returns the capped backoff delay for a 1-based retry attempt.
    pub fn delay_for_attempt(self, attempt: u32) -> Duration {
        let exponent = attempt.saturating_sub(1).min(16);
        let factor = 1_u64.checked_shl(exponent).unwrap_or(u64::MAX);
        let delay = self.base_delay_ms.saturating_mul(factor);
        Duration::from_millis(delay.min(self.max_delay_ms))
    }
}

/// Abstract voice transport backend allowing production Songbird playback and
/// deterministic unit/integration testing via [`MockVoiceBackend`].
#[async_trait]
pub trait VoiceBackend: Send + Sync {
    async fn join(&self, guild_id: GuildId, channel_id: ChannelId) -> Result<(), MarinError>;
    async fn leave(&self, guild_id: GuildId) -> Result<(), MarinError>;
    async fn play(
        &self,
        guild_id: GuildId,
        source: PlayableSource,
        volume: u8,
        filter: AudioFilterConfig,
    ) -> Result<(), MarinError>;
    async fn pause(&self, guild_id: GuildId) -> Result<(), MarinError>;
    async fn resume(&self, guild_id: GuildId) -> Result<(), MarinError>;
    async fn stop(&self, guild_id: GuildId) -> Result<(), MarinError>;
    async fn set_volume(&self, guild_id: GuildId, volume: u8) -> Result<(), MarinError>;
    async fn seek(&self, guild_id: GuildId, position_ms: u64) -> Result<(), MarinError>;
    fn is_connected(&self, guild_id: GuildId) -> bool;
    fn current_channel(&self, guild_id: GuildId) -> Option<ChannelId>;
}

/// Emits a guild ID when the currently active track finishes naturally.
struct TrackEndNotifier {
    guild_id: GuildId,
    generation: u64,
    generations: Arc<DashMap<GuildId, u64>>,
    paused_at: Arc<DashMap<GuildId, Instant>>,
    tx: mpsc::Sender<GuildId>,
}

#[async_trait]
impl SongbirdEventHandler for TrackEndNotifier {
    async fn act(&self, _ctx: &EventContext<'_>) -> Option<Event> {
        if self.paused_at.contains_key(&self.guild_id) {
            return None;
        }
        let current = self.generations.get(&self.guild_id).map(|g| *g);
        if current == Some(self.generation) {
            let _ = self.tx.try_send(self.guild_id);
        }
        None
    }
}

struct TrackErrorLogger {
    guild_id: GuildId,
}

#[async_trait]
impl SongbirdEventHandler for TrackErrorLogger {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        if let EventContext::Track(tracks) = ctx {
            for (state, _) in *tracks {
                tracing::warn!(guild_id = %self.guild_id, mode = ?state.playing, pos = ?state.position, "songbird track error event");
            }
        }
        None
    }
}

/// Production voice backend backed by Songbird (with native Discord DAVE/E2EE support).
pub struct SongbirdVoiceBackend {
    manager: Arc<Songbird>,
    pipeline: AudioPipeline,
    channels: DashMap<GuildId, ChannelId>,
    tracks: DashMap<GuildId, TrackHandle>,
    active_sources: DashMap<GuildId, (PlayableSource, u8, AudioFilterConfig)>,
    play_generations: Arc<DashMap<GuildId, u64>>,
    paused_at: Arc<DashMap<GuildId, Instant>>,
    track_end_tx: Option<mpsc::Sender<GuildId>>,
}

impl SongbirdVoiceBackend {
    pub fn new(manager: Arc<Songbird>, ffmpeg_path: impl Into<String>) -> Result<Self, MarinError> {
        let http_client = build_streaming_http_client()?;
        Ok(Self {
            manager,
            pipeline: AudioPipeline::new(http_client, ffmpeg_path),
            channels: DashMap::new(),
            tracks: DashMap::new(),
            active_sources: DashMap::new(),
            play_generations: Arc::new(DashMap::new()),
            paused_at: Arc::new(DashMap::new()),
            track_end_tx: None,
        })
    }

    #[must_use]
    pub fn with_track_end_sender(mut self, tx: mpsc::Sender<GuildId>) -> Self {
        self.track_end_tx = Some(tx);
        self
    }

    pub async fn current_track_state(&self, guild_id: GuildId) -> Option<TrackState> {
        let handle = self.tracks.get(&guild_id).map(|e| e.clone())?;
        handle.get_info().await.ok()
    }

    fn bump_generation(&self, guild_id: GuildId) -> u64 {
        let mut entry = self.play_generations.entry(guild_id).or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }
}

#[async_trait]
impl VoiceBackend for SongbirdVoiceBackend {
    async fn join(&self, guild_id: GuildId, channel_id: ChannelId) -> Result<(), MarinError> {
        let s_guild = SerenityGuildId::new(guild_id.get());
        let s_channel = SerenityChannelId::new(channel_id.get());
        if let Err(err) = self.manager.join(s_guild, s_channel).await {
            if err.should_leave_server() {
                let _ = self.manager.leave(s_guild).await;
            }
            return Err(MarinError::VoiceConnection(format!(
                "failed to join channel: {err}"
            )));
        }
        self.channels.insert(guild_id, channel_id);
        Ok(())
    }

    async fn leave(&self, guild_id: GuildId) -> Result<(), MarinError> {
        self.play_generations.remove(&guild_id);
        self.paused_at.remove(&guild_id);
        self.active_sources.remove(&guild_id);
        let s_guild = SerenityGuildId::new(guild_id.get());
        if let Some((_, handle)) = self.tracks.remove(&guild_id) {
            let _ = handle.stop();
        }
        self.channels.remove(&guild_id);
        self.manager
            .remove(s_guild)
            .await
            .map_err(|err| MarinError::VoiceConnection(format!("failed to leave channel: {err}")))
    }

    async fn play(
        &self,
        guild_id: GuildId,
        source: PlayableSource,
        volume: u8,
        filter: AudioFilterConfig,
    ) -> Result<(), MarinError> {
        let s_guild = SerenityGuildId::new(guild_id.get());
        let call = self.manager.get(s_guild).ok_or_else(|| {
            MarinError::VoiceConnection("not connected to a voice channel".into())
        })?;
        let input = self.pipeline.build_input(&source, filter)?;
        let generation = self.bump_generation(guild_id);
        let handle = {
            let mut handler = call.lock().await;
            handler.play_only_input(input)
        };
        let _ = handle.set_volume(clamp_volume_gain(volume));
        let _ = handle.add_event(
            Event::Track(TrackEvent::Error),
            TrackErrorLogger { guild_id },
        );
        if let Some(ref tx) = self.track_end_tx {
            let _ = handle.add_event(
                Event::Track(TrackEvent::End),
                TrackEndNotifier {
                    guild_id,
                    generation,
                    generations: Arc::clone(&self.play_generations),
                    paused_at: Arc::clone(&self.paused_at),
                    tx: tx.clone(),
                },
            );
        }
        self.paused_at.remove(&guild_id);
        self.active_sources
            .insert(guild_id, (source, volume, filter));
        self.tracks.insert(guild_id, handle);
        Ok(())
    }

    async fn pause(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let handle = self
            .tracks
            .get(&guild_id)
            .ok_or_else(|| MarinError::NotFound("no active track".into()))?;
        self.paused_at.insert(guild_id, Instant::now());
        handle.pause().map_err(|err| {
            self.paused_at.remove(&guild_id);
            MarinError::VoiceConnection(format!("pause failed: {err}"))
        })
    }

    async fn resume(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let paused_duration = self.paused_at.remove(&guild_id).map(|(_, t)| t.elapsed());
        let is_http_source = self
            .active_sources
            .get(&guild_id)
            .is_some_and(|entry| matches!(entry.0, PlayableSource::HttpUrl(_)));
        if is_http_source && paused_duration.is_some_and(|d| d >= Duration::from_secs(15)) {
            return Err(MarinError::VoiceConnection(
                "HTTP stream paused long enough that remote socket may be closed; re-syncing"
                    .into(),
            ));
        }

        let handle = self
            .tracks
            .get(&guild_id)
            .map(|entry| entry.clone())
            .ok_or_else(|| MarinError::NotFound("no active track".into()))?;
        match handle.get_info().await {
            Ok(state) if matches!(state.playing, PlayMode::Pause | PlayMode::Play) => handle
                .play()
                .map_err(|err| MarinError::VoiceConnection(format!("resume failed: {err}"))),
            _ => Err(MarinError::VoiceConnection(
                "stream ended while paused; recovering at saved position".into(),
            )),
        }
    }

    async fn stop(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let _ = self.bump_generation(guild_id);
        self.paused_at.remove(&guild_id);
        self.active_sources.remove(&guild_id);
        if let Some((_, handle)) = self.tracks.remove(&guild_id) {
            let _ = handle.stop();
        }
        Ok(())
    }

    async fn set_volume(&self, guild_id: GuildId, volume: u8) -> Result<(), MarinError> {
        if let Some(mut entry) = self.active_sources.get_mut(&guild_id) {
            entry.1 = volume;
        }
        if let Some(handle) = self.tracks.get(&guild_id) {
            handle
                .set_volume(clamp_volume_gain(volume))
                .map_err(|err| {
                    MarinError::VoiceConnection(format!("volume update failed: {err}"))
                })?;
        }
        Ok(())
    }

    async fn seek(&self, guild_id: GuildId, position_ms: u64) -> Result<(), MarinError> {
        let handle = self
            .tracks
            .get(&guild_id)
            .map(|entry| entry.clone())
            .ok_or_else(|| MarinError::NotFound("no active track".into()))?;
        if handle
            .seek_async(Duration::from_millis(position_ms))
            .await
            .is_ok()
        {
            return Ok(());
        }

        // Fallback for non-seekable HTTP streams: restart via FFmpeg with fast -ss offset.
        let (source, volume, filter) = self
            .active_sources
            .get(&guild_id)
            .map(|entry| entry.clone())
            .ok_or_else(|| {
                MarinError::AudioUnsupported("seeking is not supported for this stream".into())
            })?;
        let s_guild = SerenityGuildId::new(guild_id.get());
        let call = self.manager.get(s_guild).ok_or_else(|| {
            MarinError::VoiceConnection("not connected to a voice channel".into())
        })?;
        let input = self
            .pipeline
            .build_input_at_offset(&source, filter, position_ms)?;
        let generation = self.bump_generation(guild_id);
        let new_handle = {
            let mut handler = call.lock().await;
            handler.play_only_input(input)
        };
        let _ = new_handle.set_volume(clamp_volume_gain(volume));
        let _ = new_handle.add_event(
            Event::Track(TrackEvent::Error),
            TrackErrorLogger { guild_id },
        );
        if let Some(ref tx) = self.track_end_tx {
            let _ = new_handle.add_event(
                Event::Track(TrackEvent::End),
                TrackEndNotifier {
                    guild_id,
                    generation,
                    generations: Arc::clone(&self.play_generations),
                    paused_at: Arc::clone(&self.paused_at),
                    tx: tx.clone(),
                },
            );
        }
        self.tracks.insert(guild_id, new_handle);
        Ok(())
    }

    fn is_connected(&self, guild_id: GuildId) -> bool {
        self.channels.contains_key(&guild_id)
    }

    fn current_channel(&self, guild_id: GuildId) -> Option<ChannelId> {
        self.channels.get(&guild_id).map(|entry| *entry)
    }
}

/// Stateful per-guild record maintained by [`MockVoiceBackend`].
#[derive(Debug, Clone, PartialEq)]
pub struct MockGuildVoiceState {
    pub channel_id: ChannelId,
    pub last_source: Option<PlayableSource>,
    pub volume: u8,
    pub paused: bool,
    pub last_seek_ms: u64,
    pub last_filter: AudioFilterConfig,
}

/// In-memory mock voice backend for deterministic lifecycle, multi-guild, and failure-recovery tests.
#[derive(Debug, Default)]
pub struct MockVoiceBackend {
    state: Mutex<HashMap<GuildId, MockGuildVoiceState>>,
    channels: DashMap<GuildId, ChannelId>,
    join_failures_remaining: Mutex<HashMap<GuildId, u32>>,
}

impl MockVoiceBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Causes the next `count` calls to `join` for `guild_id` to fail with a transient voice error.
    pub async fn fail_next_joins(&self, guild_id: GuildId, count: u32) {
        self.join_failures_remaining
            .lock()
            .await
            .insert(guild_id, count);
    }

    pub async fn guild_state(&self, guild_id: GuildId) -> Option<MockGuildVoiceState> {
        self.state.lock().await.get(&guild_id).cloned()
    }
}

#[async_trait]
impl VoiceBackend for MockVoiceBackend {
    async fn join(&self, guild_id: GuildId, channel_id: ChannelId) -> Result<(), MarinError> {
        {
            let mut failures = self.join_failures_remaining.lock().await;
            if let Some(remaining) = failures.get_mut(&guild_id) {
                if *remaining > 0 {
                    *remaining -= 1;
                    return Err(MarinError::VoiceConnection(
                        "simulated transient voice gateway timeout".into(),
                    ));
                }
            }
        }
        self.channels.insert(guild_id, channel_id);
        self.state
            .lock()
            .await
            .entry(guild_id)
            .and_modify(|s| s.channel_id = channel_id)
            .or_insert(MockGuildVoiceState {
                channel_id,
                last_source: None,
                volume: 80,
                paused: false,
                last_seek_ms: 0,
                last_filter: AudioFilterConfig::off(),
            });
        Ok(())
    }

    async fn leave(&self, guild_id: GuildId) -> Result<(), MarinError> {
        self.channels.remove(&guild_id);
        self.state.lock().await.remove(&guild_id);
        Ok(())
    }

    async fn play(
        &self,
        guild_id: GuildId,
        source: PlayableSource,
        volume: u8,
        filter: AudioFilterConfig,
    ) -> Result<(), MarinError> {
        let mut guard = self.state.lock().await;
        let entry = guard
            .get_mut(&guild_id)
            .ok_or_else(|| MarinError::VoiceConnection("not connected".into()))?;
        entry.last_source = Some(source);
        entry.volume = volume.min(200);
        entry.paused = false;
        entry.last_seek_ms = 0;
        entry.last_filter = filter;
        Ok(())
    }

    async fn pause(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let mut guard = self.state.lock().await;
        let entry = guard
            .get_mut(&guild_id)
            .ok_or_else(|| MarinError::NotFound("no active track".into()))?;
        entry.paused = true;
        Ok(())
    }

    async fn resume(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let mut guard = self.state.lock().await;
        let entry = guard
            .get_mut(&guild_id)
            .ok_or_else(|| MarinError::NotFound("no active track".into()))?;
        if entry.last_source.is_none() {
            return Err(MarinError::VoiceConnection(
                "simulated stream drop while paused".into(),
            ));
        }
        entry.paused = false;
        Ok(())
    }

    async fn stop(&self, guild_id: GuildId) -> Result<(), MarinError> {
        if let Some(entry) = self.state.lock().await.get_mut(&guild_id) {
            entry.last_source = None;
            entry.paused = false;
            entry.last_seek_ms = 0;
        }
        Ok(())
    }

    async fn set_volume(&self, guild_id: GuildId, volume: u8) -> Result<(), MarinError> {
        if let Some(entry) = self.state.lock().await.get_mut(&guild_id) {
            entry.volume = volume.min(200);
        }
        Ok(())
    }

    async fn seek(&self, guild_id: GuildId, position_ms: u64) -> Result<(), MarinError> {
        let mut guard = self.state.lock().await;
        let entry = guard
            .get_mut(&guild_id)
            .ok_or_else(|| MarinError::NotFound("no active track".into()))?;
        entry.last_seek_ms = position_ms;
        Ok(())
    }

    fn is_connected(&self, guild_id: GuildId) -> bool {
        self.channels.contains_key(&guild_id)
    }

    fn current_channel(&self, guild_id: GuildId) -> Option<ChannelId> {
        self.channels.get(&guild_id).map(|entry| *entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_policy_backoff_is_bounded() {
        let policy = ReconnectPolicy {
            max_attempts: 4,
            base_delay_ms: 200,
            max_delay_ms: 1_000,
        };
        assert_eq!(policy.delay_for_attempt(1), Duration::from_millis(200));
        assert_eq!(policy.delay_for_attempt(2), Duration::from_millis(400));
        assert_eq!(policy.delay_for_attempt(3), Duration::from_millis(800));
        assert_eq!(policy.delay_for_attempt(4), Duration::from_millis(1_000));
        assert_eq!(policy.delay_for_attempt(100), Duration::from_millis(1_000));
    }

    #[tokio::test]
    async fn mock_backend_lifecycle_and_transient_failure() {
        let backend = MockVoiceBackend::new();
        let g = GuildId::from(1);
        let ch = ChannelId::from(42);
        backend.fail_next_joins(g, 1).await;
        assert!(backend.join(g, ch).await.is_err());
        assert!(backend.join(g, ch).await.is_ok());
        assert!(backend.is_connected(g));
        assert_eq!(backend.current_channel(g), Some(ch));

        let src = PlayableSource::from_public_url("https://example.com/song.mp3").expect("url");
        backend
            .play(g, src, 90, AudioFilterConfig::off())
            .await
            .expect("play");
        backend.pause(g).await.expect("pause");
        assert!(backend.guild_state(g).await.expect("state").paused);
        backend.resume(g).await.expect("resume");
        assert!(!backend.guild_state(g).await.expect("state").paused);
        backend.seek(g, 12_000).await.expect("seek");
        assert_eq!(
            backend.guild_state(g).await.expect("state").last_seek_ms,
            12_000
        );
        backend.set_volume(g, 250).await.expect("volume");
        assert_eq!(backend.guild_state(g).await.expect("state").volume, 200);
        backend.stop(g).await.expect("stop");
        backend.leave(g).await.expect("leave");
        assert!(!backend.is_connected(g));
    }
}
