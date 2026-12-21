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
use tokio::sync::Mutex;

use crate::session::{GuildSession, SessionSnapshot};

/// Thread-safe multi-guild music session orchestrator.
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

    /// Starts playback of an authorized playable track in the given guild.
    ///
    /// Metadata-only tracks (e.g. `YouTubeMetadataOnly`) are explicitly rejected with
    /// [`MarinError::AudioUnsupported`].
    pub async fn play_now(&self, guild_id: GuildId, track: Track) -> Result<(), MarinError> {
        if !track.playable || track.source_kind.is_metadata_only() {
            let reason = track.unavailability_reason.unwrap_or_else(|| {
                "track metadata is available but audio cannot be streamed legally".into()
            });
            return Err(MarinError::AudioUnsupported(reason));
        }

        let source = resolve_playable_source(&track)?;
        let handle = self.session_handle(guild_id);
        let mut session = handle.lock().await;
        if session.voice_channel.is_none() {
            return Err(MarinError::VoiceConnection(
                "bot is not connected to a voice channel in this server".into(),
            ));
        }

        session.state = PlaybackState::Loading;
        self.voice
            .play(guild_id, source, session.volume, session.filter)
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
        self.voice.resume(guild_id).await?;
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
        session.touch(Instant::now());
        self.voice.set_volume(guild_id, clamped).await?;
        Ok(clamped)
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
        TrackSourceKind::YouTubeMetadataOnly => Err(MarinError::AudioUnsupported(
            "YouTube audio extraction is not permitted".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use marin_audio::MockVoiceBackend;
    use marin_common::{AudioFilterPreset, Locale, TrackId, UserId};

    use super::*;

    fn test_playback_config(allow_24_7: bool, idle_secs: u64) -> PlaybackConfig {
        PlaybackConfig {
            default_volume: 75,
            max_queue_size: 100,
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
            test_playback_config(true, 60),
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
    async fn transient_retry_recovers_and_permanent_failure_stops() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = MusicManager::new(
            Arc::clone(&voice),
            Arc::clone(&metrics),
            test_playback_config(false, 60),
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
        // Total reconnect attempts = 2 (g1) + 2 (g2 attempts 1 & 2 before attempt 3 fails) = 4
        assert_eq!(metrics.snapshot().reconnect_attempts, 4);
    }

    #[tokio::test]
    async fn rejects_metadata_only_youtube_track() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = MusicManager::new(
            voice,
            metrics,
            test_playback_config(false, 60),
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
            test_playback_config(true, 10),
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
    async fn five_guilds_operate_concurrently_without_interference() {
        let voice = Arc::new(MockVoiceBackend::new());
        let metrics = Arc::new(BotMetrics::new("0.1.0-test"));
        let manager = Arc::new(MusicManager::new(
            voice,
            Arc::clone(&metrics),
            test_playback_config(false, 60),
            fast_policy(2),
        ));

        let mut tasks = Vec::new();
        for i in 1_u64..=5 {
            let mgr = Arc::clone(&manager);
            tasks.push(tokio::spawn(async move {
                let g = GuildId::from(i);
                let ch = ChannelId::from(100 + i);
                let vol = u8::try_from(i * 20).expect("vol");
                mgr.join(g, ch).await.expect("join");
                let track = make_track(
                    &format!("Track {i}"),
                    &format!("https://example.com/t{i}.mp3"),
                    TrackSourceKind::DirectUrl,
                    true,
                );
                mgr.play_now(g, track).await.expect("play");
                mgr.set_volume(g, vol).await.expect("vol");
                if i % 2 == 0 {
                    mgr.pause(g).await.expect("pause");
                }
            }));
        }

        for task in tasks {
            task.await.expect("task");
        }

        assert_eq!(manager.active_session_count(), 5);
        assert_eq!(metrics.snapshot().tracks_played, 5);
        for i in 1_u64..=5 {
            let snap = manager.snapshot(GuildId::from(i)).await.expect("snap");
            assert_eq!(snap.volume, u8::try_from(i * 20).expect("vol"));
            let expected_state = if i % 2 == 0 {
                PlaybackState::Paused
            } else {
                PlaybackState::Playing
            };
            assert_eq!(snap.state, expected_state);
            assert_eq!(
                snap.current_track.expect("track").title,
                format!("Track {i}")
            );
        }

        manager.shutdown_all().await;
        assert_eq!(manager.active_session_count(), 0);
        assert_eq!(metrics.snapshot().active_voice_sessions, 0);
    }
}
