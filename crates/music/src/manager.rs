use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use marin_audio::{AudioFilterConfig, PlayableSource, ReconnectPolicy, VoiceBackend};
use marin_common::{
    ChannelId, GuildId, MarinError, PlaybackState, RepeatMode, Track, TrackSourceKind,
};
use marin_config::PlaybackConfig;
use marin_monitoring::BotMetrics;
use marin_queue::QueuePage;
use rand::rngs::OsRng;
use tokio::sync::Mutex;

use crate::session::{GuildSession, SessionSnapshot};

/// Result of enqueueing a single playable track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnqueueOutcome {
    StartedPlaying(Track),
    Queued { position: usize, track: Track },
}

/// Summary of importing a batch of tracks into a guild queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchEnqueueOutcome {
    pub started_track: Option<Track>,
    pub queued_count: usize,
    pub unplayable_count: usize,
    pub skipped_queue_full: usize,
}

/// Thread-safe multi-guild music session and queue orchestrator.
///
/// Each Discord guild owns its own isolated `Mutex<GuildSession>` keyed by [`GuildId`],
/// guaranteeing that operations on Guild A never block or mutate Guild B.
pub struct MusicManager<V: VoiceBackend> {
    sessions: DashMap<GuildId, Arc<Mutex<GuildSession>>>,
    voice: Arc<V>,
    metrics: Arc<BotMetrics>,
    playback_config: PlaybackConfig,
    reconnect_policy: ReconnectPolicy,
}

impl<V: VoiceBackend> MusicManager<V> {
    pub fn new(
        voice: Arc<V>,
        metrics: Arc<BotMetrics>,
        playback_config: PlaybackConfig,
        reconnect_policy: ReconnectPolicy,
    ) -> Self {
        Self {
            sessions: DashMap::new(),
            voice,
            metrics,
            playback_config,
            reconnect_policy,
        }
    }

    pub fn active_session_count(&self) -> usize {
        self.sessions.len()
    }

    fn session_handle(&self, guild_id: GuildId) -> Arc<Mutex<GuildSession>> {
        self.sessions
            .entry(guild_id)
            .or_insert_with(|| {
                Arc::new(Mutex::new(GuildSession::new(
                    guild_id,
                    self.playback_config.default_volume,
                    self.playback_config.max_queue_size,
                )))
            })
            .clone()
    }

    /// Joins a voice channel with bounded exponential-backoff retry on transient failures.
    pub async fn join(&self, guild_id: GuildId, channel_id: ChannelId) -> Result<(), MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;

        let already_connected = session.voice_channel == Some(channel_id)
            && self.voice.is_connected(guild_id)
            && self.voice.current_channel(guild_id) == Some(channel_id);
        if already_connected {
            session.touch(Instant::now());
            return Ok(());
        }

        let mut last_err = None;
        for attempt in 1..=self.reconnect_policy.max_attempts.max(1) {
            match self.voice.join(guild_id, channel_id).await {
                Ok(()) => {
                    if session.voice_channel.is_none() {
                        self.metrics.inc_active_voice_sessions();
                    }
                    session.voice_channel = Some(channel_id);
                    session.touch(Instant::now());
                    return Ok(());
                }
                Err(err) if err.is_retryable() && attempt < self.reconnect_policy.max_attempts => {
                    self.metrics.record_reconnect_attempt();
                    let delay = self.reconnect_policy.delay_for_attempt(attempt);
                    tracing::warn!(
                        %guild_id,
                        %channel_id,
                        attempt,
                        delay_ms = delay.as_millis(),
                        error = %err,
                        "transient voice join error; retrying"
                    );
                    last_err = Some(err);
                    tokio::time::sleep(delay).await;
                }
                Err(err) => return Err(err),
            }
        }

        Err(last_err
            .unwrap_or_else(|| MarinError::VoiceConnection("voice join retries exhausted".into())))
    }

    /// Leaves the voice channel and removes the guild's session state cleanly.
    pub async fn leave(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let Some((_, handle)) = self.sessions.remove(&guild_id) else {
            return Ok(());
        };
        let mut session = handle.lock().await;
        let had_voice = session.voice_channel.take().is_some();
        session.current_track = None;
        session.queue.clear();
        session.state = PlaybackState::Stopped;
        session.started_at = None;
        session.position_ms = 0;
        session.worker_active = false;
        drop(session);

        if had_voice {
            self.metrics.dec_active_voice_sessions();
        }
        self.voice.leave(guild_id).await
    }

    /// Starts playback of an authorized playable track immediately in the given guild.
    pub async fn play_now(&self, guild_id: GuildId, track: Track) -> Result<(), MarinError> {
        ensure_playable(&track)?;
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        self.start_track_locked(&mut session, track).await
    }

    /// Plays immediately if idle, otherwise appends to the guild queue.
    pub async fn enqueue_track(
        &self,
        guild_id: GuildId,
        track: Track,
    ) -> Result<EnqueueOutcome, MarinError> {
        ensure_playable(&track)?;
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;

        let should_start_now = session.voice_channel.is_some()
            && matches!(session.state, PlaybackState::Idle | PlaybackState::Stopped)
            && session.current_track.is_none();
        if should_start_now {
            self.start_track_locked(&mut session, track.clone()).await?;
            return Ok(EnqueueOutcome::StartedPlaying(track));
        }

        let position = session.queue.push_back(track.clone())?;
        session.touch(Instant::now());
        Ok(EnqueueOutcome::Queued { position, track })
    }

    /// Inserts a track immediately at position 1 (`/playnext`) or plays immediately if idle.
    pub async fn play_next(
        &self,
        guild_id: GuildId,
        track: Track,
    ) -> Result<EnqueueOutcome, MarinError> {
        ensure_playable(&track)?;
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;

        let should_start_now = session.voice_channel.is_some()
            && matches!(session.state, PlaybackState::Idle | PlaybackState::Stopped)
            && session.current_track.is_none();
        if should_start_now {
            self.start_track_locked(&mut session, track.clone()).await?;
            return Ok(EnqueueOutcome::StartedPlaying(track));
        }

        let position = session.queue.push_next(track.clone())?;
        session.touch(Instant::now());
        Ok(EnqueueOutcome::Queued { position, track })
    }

    /// Enqueues a batch of tracks preserving order, skipping metadata-only entries.
    pub async fn enqueue_tracks(
        &self,
        guild_id: GuildId,
        tracks: Vec<Track>,
    ) -> Result<BatchEnqueueOutcome, MarinError> {
        let mut playable = Vec::new();
        let mut unplayable_count = 0usize;
        for track in tracks {
            if track.playable && !track.source_kind.is_metadata_only() {
                playable.push(track);
            } else {
                unplayable_count += 1;
            }
        }

        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let mut iter = playable.into_iter();
        let mut started_track = None;

        let should_start_now = session.voice_channel.is_some()
            && matches!(session.state, PlaybackState::Idle | PlaybackState::Stopped)
            && session.current_track.is_none();
        if should_start_now {
            if let Some(first) = iter.next() {
                self.start_track_locked(&mut session, first.clone()).await?;
                started_track = Some(first);
            }
        }

        let (queued_count, skipped_queue_full) = session.queue.push_many(iter);
        session.touch(Instant::now());
        Ok(BatchEnqueueOutcome {
            started_track,
            queued_count,
            unplayable_count,
            skipped_queue_full,
        })
    }

    /// Skips the current track and advances to the next track (respecting repeat mode).
    pub async fn skip(&self, guild_id: GuildId) -> Result<Option<Track>, MarinError> {
        self.advance_on_track_end(guild_id).await
    }

    /// Advances playback when the active track ends or is skipped.
    pub async fn advance_on_track_end(
        &self,
        guild_id: GuildId,
    ) -> Result<Option<Track>, MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let current = session.current_track.take();
        let repeat = session.repeat_mode;

        let next = if session.shuffle && repeat == RepeatMode::Off {
            if let Some(curr) = current {
                let _ = session.queue.pop_next(Some(curr), RepeatMode::Off);
                // Re-insert isn't desired; pick random directly from remaining queue.
            }
            session.queue.pop_random(&mut OsRng)
        } else {
            session.queue.pop_next(current, repeat)
        };

        if let Some(track) = next {
            self.start_track_locked(&mut session, track.clone()).await?;
            Ok(Some(track))
        } else {
            self.voice.stop(guild_id).await?;
            session.state = PlaybackState::Idle;
            session.position_ms = 0;
            session.started_at = None;
            session.worker_active = false;
            session.touch(Instant::now());
            Ok(None)
        }
    }

    /// Steps back to the previously played track if playback history exists.
    pub async fn previous(&self, guild_id: GuildId) -> Result<Option<Track>, MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let current = session.current_track.take();
        let Some(prev) = session.queue.pop_previous(current.clone()) else {
            session.current_track = current;
            return Ok(None);
        };
        self.start_track_locked(&mut session, prev.clone()).await?;
        Ok(Some(prev))
    }

    pub async fn pause(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        if session.state != PlaybackState::Playing {
            return Err(MarinError::InvalidInput(
                "nothing is currently playing".into(),
            ));
        }
        self.voice.pause(guild_id).await?;
        let now = Instant::now();
        session.position_ms = session.current_position_ms(now);
        session.started_at = None;
        session.state = PlaybackState::Paused;
        session.touch(now);
        Ok(())
    }

    pub async fn resume(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        if session.state != PlaybackState::Paused {
            return Err(MarinError::InvalidInput("playback is not paused".into()));
        }
        if let Err(err) = self.voice.resume(guild_id).await {
            tracing::info!(%guild_id, pos_ms = session.position_ms, error = %err, "recovering paused stream");
            if session.seek_recover_possible() {
                if self
                    .voice
                    .seek(guild_id, session.position_ms)
                    .await
                    .is_err()
                {
                    if let Some(ref track) = session.current_track {
                        let source = resolve_playable_source(track)?;
                        self.voice
                            .play(guild_id, source, session.volume, session.filter)
                            .await?;
                    } else {
                        return Err(err);
                    }
                }
            } else {
                return Err(err);
            }
        }
        let now = Instant::now();
        session.started_at = Some(now);
        session.state = PlaybackState::Playing;
        session.touch(now);
        Ok(())
    }

    pub async fn stop(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        self.voice.stop(guild_id).await?;
        session.current_track = None;
        session.queue.clear();
        session.state = PlaybackState::Stopped;
        session.position_ms = 0;
        session.started_at = None;
        session.worker_active = false;
        session.touch(Instant::now());
        Ok(())
    }

    pub async fn restart(&self, guild_id: GuildId) -> Result<(), MarinError> {
        let handle = self.session_handle(guild_id);
        let track = {
            let session = handle.lock().await;
            session
                .current_track
                .clone()
                .ok_or_else(|| MarinError::NotFound("no current track to restart".into()))?
        };
        self.play_now(guild_id, track).await
    }

    pub async fn set_volume(&self, guild_id: GuildId, volume: u8) -> Result<u8, MarinError> {
        let clamped = volume.min(200);
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        session.volume = clamped;
        if clamped > 0 {
            session.pre_mute_volume = None;
        }
        session.touch(Instant::now());
        self.voice.set_volume(guild_id, clamped).await?;
        Ok(clamped)
    }

    pub async fn adjust_volume(&self, guild_id: GuildId, delta: i16) -> Result<u8, MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let next = (i16::from(session.volume) + delta).clamp(0, 200);
        let next_u8 = u8::try_from(next).unwrap_or(0);
        session.volume = next_u8;
        if next_u8 > 0 {
            session.pre_mute_volume = None;
        }
        session.touch(Instant::now());
        self.voice.set_volume(guild_id, next_u8).await?;
        Ok(next_u8)
    }

    pub async fn toggle_mute(&self, guild_id: GuildId) -> Result<(bool, u8), MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        if session.volume > 0 {
            session.pre_mute_volume = Some(session.volume);
            session.volume = 0;
            session.touch(Instant::now());
            self.voice.set_volume(guild_id, 0).await?;
            Ok((true, 0))
        } else {
            let restored = session
                .pre_mute_volume
                .take()
                .unwrap_or(self.playback_config.default_volume)
                .clamp(10, 200);
            session.volume = restored;
            session.touch(Instant::now());
            self.voice.set_volume(guild_id, restored).await?;
            Ok((false, restored))
        }
    }

    pub async fn seek(&self, guild_id: GuildId, position_ms: u64) -> Result<(), MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        if session.current_track.is_none() {
            return Err(MarinError::NotFound("no active track to seek".into()));
        }
        self.voice.seek(guild_id, position_ms).await?;
        let now = Instant::now();
        session.position_ms = position_ms;
        if session.state == PlaybackState::Playing {
            session.started_at = Some(now);
        }
        session.touch(now);
        Ok(())
    }

    pub async fn seek_relative(&self, guild_id: GuildId, delta_ms: i64) -> Result<u64, MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let Some(ref track) = session.current_track else {
            return Err(MarinError::NotFound("no active track to seek".into()));
        };
        let now = Instant::now();
        let current = i128::from(session.current_position_ms(now));
        let raw_target = (current + i128::from(delta_ms)).max(0);
        let mut target = u64::try_from(raw_target).unwrap_or(u64::MAX);
        if let Some(dur) = track.duration_ms {
            target = target.min(dur.saturating_sub(1_000));
        }
        self.voice.seek(guild_id, target).await?;
        session.position_ms = target;
        if session.state == PlaybackState::Playing {
            session.started_at = Some(now);
        }
        session.touch(now);
        Ok(target)
    }

    pub async fn set_filter(
        &self,
        guild_id: GuildId,
        filter: AudioFilterConfig,
    ) -> Result<(), MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        session.filter = filter;
        session.touch(Instant::now());
        Ok(())
    }

    pub async fn set_repeat_mode(&self, guild_id: GuildId, mode: RepeatMode) {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        session.repeat_mode = mode;
        session.touch(Instant::now());
    }

    pub async fn set_shuffle(&self, guild_id: GuildId, enabled: bool) {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        session.shuffle = enabled;
        session.touch(Instant::now());
    }

    pub async fn set_autoplay(&self, guild_id: GuildId, enabled: bool) {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        session.autoplay = enabled;
        session.touch(Instant::now());
    }

    pub async fn set_twenty_four_seven(
        &self,
        guild_id: GuildId,
        enabled: bool,
    ) -> Result<(), MarinError> {
        if enabled && !self.playback_config.allow_24_7_mode {
            return Err(MarinError::Forbidden(
                "24/7 mode is disabled by server host configuration".into(),
            ));
        }
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        session.twenty_four_seven = enabled;
        session.touch(Instant::now());
        Ok(())
    }

    pub async fn queue_page(&self, guild_id: GuildId, page: usize, page_size: usize) -> QueuePage {
        let handle = self.session_handle(guild_id);
        let session = handle.lock().await;
        session.queue.page(page, page_size)
    }

    pub async fn queue_remove(
        &self,
        guild_id: GuildId,
        position_1_based: usize,
    ) -> Result<Track, MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let removed = session.queue.remove(position_1_based)?;
        session.touch(Instant::now());
        Ok(removed)
    }

    pub async fn queue_clear(&self, guild_id: GuildId) -> usize {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let cleared = session.queue.clear();
        session.touch(Instant::now());
        cleared
    }

    pub async fn queue_shuffle(&self, guild_id: GuildId) -> usize {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        session.queue.shuffle(&mut OsRng);
        session.touch(Instant::now());
        session.queue.len()
    }

    pub async fn queue_move(
        &self,
        guild_id: GuildId,
        from_1_based: usize,
        to_1_based: usize,
    ) -> Result<Track, MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let moved = session.queue.move_track(from_1_based, to_1_based)?;
        session.touch(Instant::now());
        Ok(moved)
    }

    pub async fn queue_jump(
        &self,
        guild_id: GuildId,
        position_1_based: usize,
    ) -> Result<Track, MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let target = session.queue.jump_to(position_1_based)?;
        self.start_track_locked(&mut session, target.clone())
            .await?;
        Ok(target)
    }

    pub async fn play_random(&self, guild_id: GuildId) -> Result<Option<Track>, MarinError> {
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        let Some(target) = session.queue.pop_random(&mut OsRng) else {
            return Ok(None);
        };
        self.start_track_locked(&mut session, target.clone())
            .await?;
        Ok(Some(target))
    }

    pub async fn snapshot(&self, guild_id: GuildId) -> Option<SessionSnapshot> {
        let handle = self.sessions.get(&guild_id).map(|entry| entry.clone())?;
        let session = handle.lock().await;
        Some(session.snapshot(Instant::now()))
    }

    /// Disconnects and cleans up all idle guild sessions whose idle timeout has expired.
    pub async fn cleanup_idle_sessions(&self, now: Instant) -> usize {
        let timeout = Duration::from_secs(self.playback_config.idle_disconnect_secs);
        let expired: Vec<GuildId> = {
            let mut list = Vec::new();
            for entry in &self.sessions {
                let guild_id = *entry.key();
                if let Ok(session) = entry.value().try_lock() {
                    if session.is_idle_expired(now, timeout) {
                        list.push(guild_id);
                    }
                }
            }
            list
        };

        let mut cleaned = 0;
        for guild_id in expired {
            if self.leave(guild_id).await.is_ok() {
                cleaned += 1;
            }
        }
        cleaned
    }

    /// Cleanly disconnects all active guild voice sessions during shutdown.
    pub async fn shutdown_all(&self) {
        let guild_ids: Vec<GuildId> = self.sessions.iter().map(|entry| *entry.key()).collect();
        for guild_id in guild_ids {
            if let Err(err) = self.leave(guild_id).await {
                tracing::warn!(%guild_id, error = %err, "error leaving guild voice on shutdown");
            }
        }
    }

    async fn start_track_locked(
        &self,
        session: &mut GuildSession,
        track: Track,
    ) -> Result<(), MarinError> {
        let source = resolve_playable_source(&track)?;
        if session.voice_channel.is_none() {
            return Err(MarinError::VoiceConnection(
                "bot is not connected to a voice channel in this server".into(),
            ));
        }

        session.state = PlaybackState::Loading;
        self.voice
            .play(session.guild_id, source, session.volume, session.filter)
            .await?;

        let now = Instant::now();
        session.current_track = Some(track);
        session.state = PlaybackState::Playing;
        session.position_ms = 0;
        session.started_at = Some(now);
        session.worker_active = true;
        session.touch(now);
        self.metrics.record_track_played();
        Ok(())
    }
}

fn ensure_playable(track: &Track) -> Result<(), MarinError> {
    if !track.playable || track.source_kind.is_metadata_only() {
        let reason = track.unavailability_reason.clone().unwrap_or_else(|| {
            "track metadata is available but audio cannot be streamed legally".into()
        });
        return Err(MarinError::AudioUnsupported(reason));
    }
    Ok(())
}

fn resolve_playable_source(track: &Track) -> Result<PlayableSource, MarinError> {
    match track.source_kind {
        TrackSourceKind::LocalFile => {
            let path = track.stream_url.as_deref().unwrap_or(&track.source_url);
            Ok(PlayableSource::LocalFile(PathBuf::from(path)))
        }
        TrackSourceKind::DirectUrl
        | TrackSourceKind::DiscordAttachment
        | TrackSourceKind::Audius
        | TrackSourceKind::Jamendo => {
            let raw = track.stream_url.as_deref().unwrap_or(&track.source_url);
            PlayableSource::from_public_url(raw)
        }
        TrackSourceKind::YouTubeMetadataOnly | TrackSourceKind::SpotifyMetadataOnly => {
            Err(MarinError::AudioUnsupported(
                "Direct audio extraction from this platform is not permitted".into(),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use marin_audio::MockVoiceBackend;
    use marin_common::{AudioFilterPreset, Locale, TrackId, UserId};

    use super::*;

    fn test_playback_config(allow_24_7: bool, idle_secs: u64, max_queue: usize) -> PlaybackConfig {
        PlaybackConfig {
            default_volume: 75,
            max_queue_size: max_queue,
            max_playlist_import_tracks: 100,
            idle_disconnect_secs: idle_secs,
            allow_24_7_mode: allow_24_7,
            enable_history: true,
            enable_stats: true,
            history_retention_days: 30,
            default_locale: Locale::En,
        }
    }

    fn make_track(title: &str, url: &str, kind: TrackSourceKind, playable: bool) -> Track {
        Track {
            id: TrackId::new(),
            title: title.to_owned(),
            artist: "Test Artist".to_owned(),
            duration_ms: Some(180_000),
            thumbnail_url: None,
            source_url: url.to_owned(),
            stream_url: Some(url.to_owned()),
            source_kind: kind,
            playable,
            unavailability_reason: if playable {
                None
            } else {
                Some("metadata only".to_owned())
            },
            requested_by: UserId::from(99),
            added_at: Utc::now(),
        }
    }

    fn fast_policy(max_attempts: u32) -> ReconnectPolicy {
        ReconnectPolicy {
            max_attempts,
            base_delay_ms: 1,
            max_delay_ms: 2,
        }
    }

    #[tokio::test]
    async fn full_playback_lifecycle() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = MusicManager::new(
            Arc::clone(&voice),
            Arc::clone(&metrics),
            test_playback_config(true, 60, 100),
            fast_policy(3),
        );
        let g = GuildId::from(1);
        let ch = ChannelId::from(10);

        manager.join(g, ch).await.expect("join");
        let track = make_track(
            "Song A",
            "https://example.com/a.mp3",
            TrackSourceKind::DirectUrl,
            true,
        );
        manager.play_now(g, track).await.expect("play");
        assert_eq!(metrics.snapshot().tracks_played, 1);

        manager.pause(g).await.expect("pause");
        assert_eq!(
            manager.snapshot(g).await.expect("snap").state,
            PlaybackState::Paused
        );
        manager.resume(g).await.expect("resume");
        assert_eq!(
            manager.snapshot(g).await.expect("snap").state,
            PlaybackState::Playing
        );

        manager.seek(g, 30_000).await.expect("seek");
        assert!(manager.snapshot(g).await.expect("snap").position_ms >= 30_000);
        assert_eq!(manager.set_volume(g, 120).await.expect("volume"), 120);
        manager
            .set_filter(
                g,
                AudioFilterConfig::with_preset(AudioFilterPreset::BassBoost),
            )
            .await
            .expect("filter");
        manager.restart(g).await.expect("restart");
        assert_eq!(metrics.snapshot().tracks_played, 2);

        manager.stop(g).await.expect("stop");
        assert_eq!(
            manager.snapshot(g).await.expect("snap").state,
            PlaybackState::Stopped
        );
        manager.leave(g).await.expect("leave");
        assert!(manager.snapshot(g).await.is_none());
        assert_eq!(metrics.snapshot().active_voice_sessions, 0);
    }

    #[tokio::test]
    async fn continuous_queue_playback_repeat_modes_and_previous() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = MusicManager::new(
            voice,
            metrics,
            test_playback_config(false, 60, 10),
            fast_policy(2),
        );
        let g = GuildId::from(7);
        manager.join(g, ChannelId::from(70)).await.expect("join");

        let batch = vec![
            make_track(
                "T1",
                "https://example.com/1.mp3",
                TrackSourceKind::DirectUrl,
                true,
            ),
            make_track(
                "T2",
                "https://example.com/2.mp3",
                TrackSourceKind::DirectUrl,
                true,
            ),
            make_track(
                "YT",
                "https://www.youtube.com/watch?v=abc",
                TrackSourceKind::YouTubeMetadataOnly,
                false,
            ),
            make_track(
                "T3",
                "https://example.com/3.mp3",
                TrackSourceKind::DirectUrl,
                true,
            ),
        ];
        let outcome = manager.enqueue_tracks(g, batch).await.expect("enqueue");
        assert_eq!(outcome.started_track.expect("started").title, "T1");
        assert_eq!(outcome.queued_count, 2);
        assert_eq!(outcome.unplayable_count, 1);

        // Repeat Track
        manager.set_repeat_mode(g, RepeatMode::Track).await;
        assert_eq!(
            manager.skip(g).await.expect("skip").expect("t1").title,
            "T1"
        );

        // Repeat Queue
        manager.set_repeat_mode(g, RepeatMode::Queue).await;
        assert_eq!(
            manager.skip(g).await.expect("skip").expect("t2").title,
            "T2"
        );
        assert_eq!(manager.queue_page(g, 1, 10).await.total_tracks, 2);

        // Previous returns T1
        assert_eq!(
            manager
                .previous(g)
                .await
                .expect("prev")
                .expect("t1 prev")
                .title,
            "T1"
        );

        // Repeat Off drains queue cleanly to Idle
        manager.set_repeat_mode(g, RepeatMode::Off).await;
        assert_eq!(
            manager
                .advance_on_track_end(g)
                .await
                .expect("adv")
                .expect("t2")
                .title,
            "T2"
        );
        let _ = manager.queue_clear(g).await;
        assert!(manager
            .advance_on_track_end(g)
            .await
            .expect("end")
            .is_none());
        assert_eq!(
            manager.snapshot(g).await.expect("snap").state,
            PlaybackState::Idle
        );
    }

    #[tokio::test]
    async fn transient_retry_recovers_and_permanent_failure_stops() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = MusicManager::new(
            Arc::clone(&voice),
            Arc::clone(&metrics),
            test_playback_config(false, 60, 100),
            fast_policy(3),
        );

        let g1 = GuildId::from(1);
        voice.fail_next_joins(g1, 2).await;
        manager
            .join(g1, ChannelId::from(10))
            .await
            .expect("should recover on attempt 3");
        assert_eq!(metrics.snapshot().reconnect_attempts, 2);

        let g2 = GuildId::from(2);
        voice.fail_next_joins(g2, 10).await;
        assert!(manager.join(g2, ChannelId::from(20)).await.is_err());
        assert_eq!(metrics.snapshot().reconnect_attempts, 4);
    }

    #[tokio::test]
    async fn rejects_metadata_only_youtube_track() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = MusicManager::new(
            voice,
            metrics,
            test_playback_config(false, 60, 100),
            fast_policy(2),
        );
        let g = GuildId::from(1);
        manager.join(g, ChannelId::from(1)).await.expect("join");

        let yt_meta = make_track(
            "YT Track",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            TrackSourceKind::YouTubeMetadataOnly,
            false,
        );
        assert!(matches!(
            manager.play_now(g, yt_meta).await,
            Err(MarinError::AudioUnsupported(_))
        ));
    }

    #[tokio::test]
    async fn idle_cleanup_respects_24_7_mode() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = MusicManager::new(
            voice,
            metrics,
            test_playback_config(true, 10, 100),
            fast_policy(2),
        );
        let g_normal = GuildId::from(1);
        let g_24_7 = GuildId::from(2);
        manager
            .join(g_normal, ChannelId::from(1))
            .await
            .expect("join");
        manager
            .join(g_24_7, ChannelId::from(2))
            .await
            .expect("join");
        manager
            .set_twenty_four_seven(g_24_7, true)
            .await
            .expect("24/7");

        let cleaned = manager
            .cleanup_idle_sessions(Instant::now() + Duration::from_secs(20))
            .await;
        assert_eq!(cleaned, 1);
        assert!(manager.snapshot(g_normal).await.is_none());
        assert!(manager.snapshot(g_24_7).await.is_some());
    }

    #[tokio::test]
    async fn concurrent_twenty_task_multi_guild_queue_stress_test() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = Arc::new(MusicManager::new(
            voice,
            Arc::clone(&metrics),
            test_playback_config(false, 60, 50),
            fast_policy(2),
        ));

        for g in 1_u64..=4 {
            manager
                .join(GuildId::from(g), ChannelId::from(100 + g))
                .await
                .expect("join");
        }

        let mut tasks = Vec::new();
        for t in 0_usize..20 {
            let mgr = Arc::clone(&manager);
            tasks.push(tokio::spawn(async move {
                let g = GuildId::from(u64::try_from((t % 4) + 1).expect("guild"));
                for i in 0..10 {
                    let track = make_track(
                        &format!("Task{t}_Song{i}"),
                        &format!("https://example.com/{t}/{i}.mp3"),
                        TrackSourceKind::DirectUrl,
                        true,
                    );
                    let _ = mgr.enqueue_track(g, track).await;
                    if i % 3 == 0 {
                        let _ = mgr.queue_shuffle(g).await;
                    }
                    if i % 4 == 0 {
                        let _ = mgr.skip(g).await;
                    }
                }
            }));
        }

        for task in tasks {
            task.await.expect("stress task panicked");
        }

        assert_eq!(manager.active_session_count(), 4);
        for g in 1_u64..=4 {
            let snap = manager.snapshot(GuildId::from(g)).await.expect("snap");
            assert!(snap.queue_len <= 50, "queue exceeded max bound");
        }

        manager.shutdown_all().await;
        assert_eq!(manager.active_session_count(), 0);
        assert_eq!(metrics.snapshot().active_voice_sessions, 0);
    }

    #[tokio::test]
    async fn long_running_ten_guild_soak_and_cleanup_test() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = Arc::new(MusicManager::new(
            voice,
            Arc::clone(&metrics),
            test_playback_config(false, 10, 100),
            fast_policy(2),
        ));

        let mut tasks = Vec::new();
        for g in 1_u64..=10 {
            let mgr = Arc::clone(&manager);
            tasks.push(tokio::spawn(async move {
                let gid = GuildId::from(g);
                mgr.join(gid, ChannelId::from(500 + g)).await.expect("join");
                let batch: Vec<Track> = (0..25)
                    .map(|i| {
                        make_track(
                            &format!("G{g}_T{i}"),
                            &format!("https://example.com/{g}/{i}.mp3"),
                            TrackSourceKind::DirectUrl,
                            true,
                        )
                    })
                    .collect();
                let _ = mgr.enqueue_tracks(gid, batch).await.expect("batch");
                for step in 0..25 {
                    if step % 5 == 0 {
                        let _ = mgr.pause(gid).await;
                        let _ = mgr.resume(gid).await;
                        let _ = mgr
                            .set_volume(gid, u8::try_from(50 + step * 2).expect("vol"))
                            .await;
                    }
                    let _ = mgr.advance_on_track_end(gid).await.expect("advance");
                }
                assert_eq!(
                    mgr.snapshot(gid).await.expect("snap").state,
                    PlaybackState::Idle
                );
            }));
        }

        for t in tasks {
            t.await.expect("soak task");
        }

        let cleaned = manager
            .cleanup_idle_sessions(Instant::now() + Duration::from_secs(30))
            .await;
        assert_eq!(cleaned, 10);
        assert_eq!(manager.active_session_count(), 0);
        assert_eq!(metrics.snapshot().active_voice_sessions, 0);
    }

    #[tokio::test]
    async fn adjust_volume_mute_toggle_and_relative_seek() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = MusicManager::new(
            voice,
            metrics,
            test_playback_config(false, 60, 10),
            fast_policy(2),
        );
        let g = GuildId::from(42);
        manager.join(g, ChannelId::from(420)).await.expect("join");
        let track = make_track(
            "Seek Song",
            "https://example.com/seek.mp3",
            TrackSourceKind::DirectUrl,
            true,
        );
        manager.play_now(g, track).await.expect("play");

        assert_eq!(manager.adjust_volume(g, 15).await.expect("up"), 90);
        assert_eq!(manager.adjust_volume(g, -20).await.expect("down"), 70);
        assert_eq!(manager.adjust_volume(g, 500).await.expect("clamp hi"), 200);
        assert_eq!(manager.adjust_volume(g, -500).await.expect("clamp lo"), 0);

        // Unmute from 0 falls back to default (75)
        let (muted, vol) = manager.toggle_mute(g).await.expect("unmute");
        assert!(!muted);
        assert_eq!(vol, 75);

        // Mute saves previous volume and restores it
        manager.set_volume(g, 125).await.expect("set 125");
        let (muted, vol) = manager.toggle_mute(g).await.expect("mute");
        assert!(muted);
        assert_eq!(vol, 0);
        assert!(manager.snapshot(g).await.expect("snap").is_muted);
        let (muted, vol) = manager.toggle_mute(g).await.expect("restore");
        assert!(!muted);
        assert_eq!(vol, 125);
        assert!(!manager.snapshot(g).await.expect("snap").is_muted);

        // Relative seek clamps cleanly at 0 and duration - 1s
        let fwd = manager.seek_relative(g, 10_000).await.expect("fwd");
        assert!(fwd >= 10_000);
        let back = manager.seek_relative(g, -60_000).await.expect("back");
        assert_eq!(back, 0);
        let capped = manager.seek_relative(g, 999_000).await.expect("cap");
        assert_eq!(capped, 179_000);
    }

    #[tokio::test]
    async fn resume_recovers_stream_when_backend_handle_dropped_while_paused() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = MusicManager::new(
            Arc::clone(&voice),
            metrics,
            test_playback_config(false, 60, 10),
            fast_policy(2),
        );
        let g = GuildId::from(99);
        manager.join(g, ChannelId::from(990)).await.expect("join");
        let track = make_track(
            "Long Song",
            "https://example.com/long.mp3",
            TrackSourceKind::DirectUrl,
            true,
        );
        manager.play_now(g, track).await.expect("play");
        manager.seek(g, 25_000).await.expect("seek");
        manager.pause(g).await.expect("pause");
        // Simulate remote CDN closing socket while paused by stopping backend handle.
        voice.stop(g).await.expect("simulate drop");
        manager.resume(g).await.expect("resume recovers");
        assert_eq!(
            manager.snapshot(g).await.expect("snap").state,
            PlaybackState::Playing
        );
        // Verify seek fallback ran against the saved position.
        assert_eq!(
            voice
                .guild_state(g)
                .await
                .expect("voice state")
                .last_seek_ms,
            25_000
        );
    }
}
