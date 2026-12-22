//! Unified application command and interactive component orchestrator for MARIN BOT.
//!
//! Decoupled from raw Serenity interaction objects so every slash command and button
//! action can be end-to-end tested with mock voice backends and in-memory storage.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use dashmap::DashMap;
use marin_audio::{AudioFilterConfig, VoiceBackend};
use marin_common::{
    format_duration, AudioFilterPreset, ChannelId, GuildId, Locale, MarinError, MessageId,
    RepeatMode, Track, UserId,
};
use marin_config::PlaybackConfig;
use marin_database::{DataStore, GuildSettingsDoc, PlaybackHistoryDoc};
use marin_monitoring::BotMetrics;
use marin_music::{EnqueueOutcome, MusicManager};
use marin_playlists::PlaylistService;
use marin_providers::{ProviderHub, ResolvedQuery};
use serenity::all::{CreateActionRow, CreateEmbed};

use crate::cooldown::CooldownManager;
use crate::i18n::{translate, MessageKey};
use crate::permissions::{check_member_permission, MemberAccess, PermissionAction};
use crate::player_ui::{
    build_now_playing_embed, build_player_components, build_playlist_import_embed,
    build_queue_components, build_queue_embed, build_track_info_embed, PlayerButtonAction,
};
use crate::responses::{
    build_embed, build_error_embed, MARIN_COLOR, MARIN_SUCCESS_COLOR, MARIN_WARN_COLOR,
};
use crate::voting::{VoteKind, VoteManager, VoteOutcome};

/// Full Discord reply payload supporting embeds, button rows, and player message tracking.
#[derive(Debug, Clone)]
pub struct RichReply {
    pub content: Option<String>,
    pub embed: Option<CreateEmbed>,
    pub components: Vec<CreateActionRow>,
    pub ephemeral: bool,
    pub is_player_message: bool,
}

impl RichReply {
    pub fn embed(embed: CreateEmbed, ephemeral: bool) -> Self {
        Self {
            content: None,
            embed: Some(embed),
            components: Vec::new(),
            ephemeral,
            is_player_message: false,
        }
    }

    pub fn info(title: impl Into<String>, desc: impl Into<String>, ephemeral: bool) -> Self {
        Self::embed(build_embed(title, desc, MARIN_COLOR), ephemeral)
    }

    pub fn success(title: impl Into<String>, desc: impl Into<String>, ephemeral: bool) -> Self {
        Self::embed(build_embed(title, desc, MARIN_SUCCESS_COLOR), ephemeral)
    }

    pub fn warn(title: impl Into<String>, desc: impl Into<String>, ephemeral: bool) -> Self {
        Self::embed(build_embed(title, desc, MARIN_WARN_COLOR), ephemeral)
    }

    pub fn error(err: &MarinError) -> Self {
        Self::embed(build_error_embed(err), true)
    }

    pub fn player(embed: CreateEmbed, components: Vec<CreateActionRow>) -> Self {
        Self {
            content: None,
            embed: Some(embed),
            components,
            ephemeral: false,
            is_player_message: true,
        }
    }
}

/// Transport-independent representation of a Discord slash command invocation.
#[derive(Debug, Clone)]
pub struct SlashInput {
    pub guild_id: Option<GuildId>,
    pub channel_id: ChannelId,
    pub user_id: UserId,
    pub command_name: String,
    pub subcommand: Option<String>,
    pub args: HashMap<String, String>,
    pub access: MemberAccess,
    pub voice_listeners: usize,
    pub locale: Locale,
}

/// Full MARIN BOT application service coordinating music, queues, providers, playlists,
/// database settings, history/stats, DJ permissions, voting, and interactive player UI.
pub struct MarinApp<V: VoiceBackend, S: DataStore> {
    pub music: Arc<MusicManager<V>>,
    pub providers: Arc<ProviderHub>,
    pub playlists: Arc<PlaylistService<S>>,
    pub store: Arc<S>,
    pub metrics: Arc<BotMetrics>,
    cooldowns: CooldownManager,
    votes: VoteManager,
    playback_config: PlaybackConfig,
    player_messages: DashMap<GuildId, (ChannelId, MessageId)>,
    settings_cache: DashMap<GuildId, GuildSettingsDoc>,
}

impl<V: VoiceBackend, S: DataStore> MarinApp<V, S> {
    pub fn new(
        music: Arc<MusicManager<V>>,
        providers: Arc<ProviderHub>,
        playlists: Arc<PlaylistService<S>>,
        store: Arc<S>,
        metrics: Arc<BotMetrics>,
        cooldown: Duration,
        playback_config: PlaybackConfig,
    ) -> Self {
        Self {
            music,
            providers,
            playlists,
            store,
            metrics,
            cooldowns: CooldownManager::new(cooldown),
            votes: VoteManager::new(),
            playback_config,
            player_messages: DashMap::new(),
            settings_cache: DashMap::new(),
        }
    }

    pub fn default_locale(&self) -> Locale {
        self.playback_config.default_locale
    }

    pub fn prune_cooldowns(&self) -> usize {
        self.cooldowns.prune_expired()
    }

    pub fn record_player_message(
        &self,
        guild_id: GuildId,
        channel_id: ChannelId,
        msg_id: MessageId,
    ) {
        self.player_messages.insert(guild_id, (channel_id, msg_id));
    }

    pub fn get_player_message(&self, guild_id: GuildId) -> Option<(ChannelId, MessageId)> {
        self.player_messages.get(&guild_id).map(|e| *e)
    }

    pub fn clear_player_message(&self, guild_id: GuildId) {
        self.player_messages.remove(&guild_id);
    }

    /// Loads the guild's persisted settings (cached in memory to eliminate per-click DB lag).
    pub async fn guild_settings(&self, guild_id: GuildId) -> GuildSettingsDoc {
        if let Some(cached) = self.settings_cache.get(&guild_id) {
            return cached.clone();
        }
        let resolved = match self.store.get_guild_settings(guild_id).await {
            Ok(Some(doc)) => doc,
            _ => GuildSettingsDoc::defaults(
                guild_id.get(),
                self.playback_config.default_volume,
                self.playback_config.default_locale,
            ),
        };
        self.settings_cache.insert(guild_id, resolved.clone());
        resolved
    }

    /// Executes a slash command and returns a [`RichReply`].
    pub async fn handle_slash(&self, input: &SlashInput) -> RichReply {
        self.metrics.record_command_invocation();
        let Some(guild_id) = input.guild_id else {
            return RichReply::warn(
                "Server Only",
                translate(input.locale, MessageKey::GuildOnly),
                true,
            );
        };

        if let Err(err) =
            self.cooldowns
                .check_and_record(guild_id, input.user_id, &input.command_name)
        {
            return RichReply::error(&err);
        }

        let result = self.dispatch_guild_command(guild_id, input).await;
        result.unwrap_or_else(|err| RichReply::error(&err))
    }

    /// Executes an interactive player button click and returns the updated [`RichReply`].
    pub async fn handle_button(
        &self,
        guild_id: GuildId,
        custom_id: &str,
        access: &MemberAccess,
    ) -> RichReply {
        let Some(action) = PlayerButtonAction::parse(custom_id) else {
            return RichReply::error(&MarinError::InvalidInput("unknown player button".into()));
        };

        let result = self.dispatch_button(guild_id, action, access).await;
        result.unwrap_or_else(|err| RichReply::error(&err))
    }

    async fn dispatch_guild_command(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        match normalize_command_name(&input.command_name) {
            "ping" => Ok(self.cmd_ping(input.locale)),
            "help" => Ok(Self::cmd_help()),
            "join" => self.cmd_join(guild_id, input).await,
            "leave" => self.cmd_leave(guild_id, input).await,
            "play" => self.cmd_play(guild_id, input, false).await,
            "playnext" => self.cmd_play(guild_id, input, true).await,
            "search" => self.cmd_search(input).await,
            "pause" => self.cmd_pause(guild_id, &input.access).await,
            "resume" => self.cmd_resume(guild_id, &input.access).await,
            "skip" => self.cmd_skip(guild_id, input).await,
            "stop" => self.cmd_stop(guild_id, &input.access).await,
            "restart" => self.cmd_restart(guild_id, &input.access).await,
            "seek" => self.cmd_seek(guild_id, input).await,
            "volume" => self.cmd_volume(guild_id, input).await,
            "nowplaying" => self.cmd_nowplaying(guild_id).await,
            "queue" => self.cmd_queue(guild_id, input).await,
            "repeat" => self.cmd_repeat(guild_id, input).await,
            "shuffle" => self.cmd_shuffle_toggle(guild_id, &input.access).await,
            "autoplay" => self.cmd_autoplay(guild_id, input).await,
            "random" => self.cmd_random(guild_id, input).await,
            "filter" => self.cmd_filter(guild_id, input).await,
            "playlist" => self.cmd_playlist(guild_id, input).await,
            "djrole" => self.cmd_djrole(guild_id, input).await,
            "voteskip" => self.cmd_vote(guild_id, input, VoteKind::Skip).await,
            "votestop" => self.cmd_vote(guild_id, input, VoteKind::Stop).await,
            "settings" => self.cmd_settings(guild_id).await,
            "history" => self.cmd_history(guild_id, input).await,
            "stats" => self.cmd_stats(guild_id).await,
            other => Err(MarinError::InvalidInput(format!(
                "unknown command: {other}"
            ))),
        }
    }

    /// Advances playback when a track ends naturally and returns the updated control panel.
    pub async fn handle_track_finished(&self, guild_id: GuildId) -> Option<RichReply> {
        let snap = self.music.snapshot(guild_id).await?;
        if snap.state != marin_common::PlaybackState::Playing {
            return None;
        }
        let requester_id = snap
            .current_track
            .as_ref()
            .map_or_else(|| UserId::from(0), |t| t.requested_by);
        let _ = self.advance_with_autoplay(guild_id, requester_id).await;
        self.votes.reset_guild(guild_id);
        self.cmd_nowplaying(guild_id).await.ok()
    }

    async fn dispatch_button(
        &self,
        guild_id: GuildId,
        action: PlayerButtonAction,
        access: &MemberAccess,
    ) -> Result<RichReply, MarinError> {
        match action {
            PlayerButtonAction::QueuePage(page) => {
                let qp = self.music.queue_page(guild_id, page, 10).await;
                let current = self
                    .music
                    .snapshot(guild_id)
                    .await
                    .and_then(|s| s.current_track);
                Ok(RichReply {
                    content: None,
                    embed: Some(build_queue_embed(&qp, current.as_ref())),
                    components: build_queue_components(&qp),
                    ephemeral: true,
                    is_player_message: false,
                })
            }
            PlayerButtonAction::TrackInfo => {
                let snap = self
                    .music
                    .snapshot(guild_id)
                    .await
                    .ok_or_else(|| MarinError::NotFound("no active session".into()))?;
                Ok(RichReply::embed(build_track_info_embed(&snap), true))
            }
            PlayerButtonAction::Pause
            | PlayerButtonAction::Resume
            | PlayerButtonAction::SeekBack
            | PlayerButtonAction::SeekForward
            | PlayerButtonAction::VolumeDown
            | PlayerButtonAction::VolumeReset
            | PlayerButtonAction::VolumeUp
            | PlayerButtonAction::ToggleMute
            | PlayerButtonAction::Autoplay
            | PlayerButtonAction::Shuffle
            | PlayerButtonAction::Repeat => {
                self.dispatch_voice_control_button(guild_id, action, access)
                    .await
            }
            PlayerButtonAction::Previous => {
                check_member_permission(PermissionAction::DjOrRequester, access)?;
                let _ = self.music.previous(guild_id).await?;
                self.votes.reset_guild(guild_id);
                self.cmd_nowplaying(guild_id).await
            }
            PlayerButtonAction::TogglePause => {
                check_member_permission(PermissionAction::EveryoneInVoice, access)?;
                let snap = self
                    .music
                    .snapshot(guild_id)
                    .await
                    .ok_or_else(|| MarinError::NotFound("no active session".into()))?;
                if snap.state == marin_common::PlaybackState::Paused {
                    self.music.resume(guild_id).await?;
                } else {
                    self.music.pause(guild_id).await?;
                }
                self.cmd_nowplaying(guild_id).await
            }
            PlayerButtonAction::Skip => {
                check_member_permission(PermissionAction::DjOrRequester, access)?;
                let _ = self.advance_with_autoplay(guild_id, access.user_id).await?;
                self.votes.reset_guild(guild_id);
                self.cmd_nowplaying(guild_id).await
            }
            PlayerButtonAction::Disconnect => {
                check_member_permission(PermissionAction::DjOrRequester, access)?;
                self.music.leave(guild_id).await?;
                self.votes.reset_guild(guild_id);
                self.clear_player_message(guild_id);
                Ok(RichReply {
                    content: None,
                    embed: Some(build_embed(
                        "Disconnected",
                        "Left the voice channel and cleared the queue. Use `/play` or `/mplay` to start again.",
                        MARIN_COLOR,
                    )),
                    components: Vec::new(),
                    ephemeral: false,
                    is_player_message: true,
                })
            }
            PlayerButtonAction::Stop => {
                check_member_permission(PermissionAction::DjOnly, access)?;
                self.music.stop(guild_id).await?;
                self.votes.reset_guild(guild_id);
                self.cmd_nowplaying(guild_id).await
            }
        }
    }

    async fn dispatch_voice_control_button(
        &self,
        guild_id: GuildId,
        action: PlayerButtonAction,
        access: &MemberAccess,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::EveryoneInVoice, access)?;
        match action {
            PlayerButtonAction::Pause => self.music.pause(guild_id).await?,
            PlayerButtonAction::Resume => self.music.resume(guild_id).await?,
            PlayerButtonAction::SeekBack => {
                let _ = self.music.seek_relative(guild_id, -10_000).await?;
            }
            PlayerButtonAction::SeekForward => {
                let _ = self.music.seek_relative(guild_id, 10_000).await?;
            }
            PlayerButtonAction::VolumeDown => {
                let _ = self.music.adjust_volume(guild_id, -10).await?;
            }
            PlayerButtonAction::VolumeReset => {
                let _ = self
                    .music
                    .set_volume(guild_id, self.playback_config.default_volume)
                    .await?;
            }
            PlayerButtonAction::VolumeUp => {
                let _ = self.music.adjust_volume(guild_id, 10).await?;
            }
            PlayerButtonAction::ToggleMute => {
                let _ = self.music.toggle_mute(guild_id).await?;
            }
            PlayerButtonAction::Autoplay => {
                let current = self
                    .music
                    .snapshot(guild_id)
                    .await
                    .is_some_and(|s| s.autoplay);
                self.music.set_autoplay(guild_id, !current).await;
            }
            PlayerButtonAction::Shuffle => {
                let current = self
                    .music
                    .snapshot(guild_id)
                    .await
                    .is_some_and(|s| s.shuffle);
                self.music.set_shuffle(guild_id, !current).await;
                if !current {
                    let _ = self.music.queue_shuffle(guild_id).await;
                }
            }
            PlayerButtonAction::Repeat => {
                let next = self
                    .music
                    .snapshot(guild_id)
                    .await
                    .map_or(RepeatMode::Off, |s| s.repeat_mode)
                    .cycle();
                self.music.set_repeat_mode(guild_id, next).await;
            }
            _ => unreachable!("only voice control buttons routed here"),
        }
        self.cmd_nowplaying(guild_id).await
    }

    fn cmd_ping(&self, locale: Locale) -> RichReply {
        let snap = self.metrics.snapshot();
        let desc = format!(
            "{}\nUptime: `{}s` • Active servers: `{}` • Voice sessions: `{}`",
            translate(locale, MessageKey::PingDescription),
            snap.uptime_secs,
            snap.active_guilds,
            snap.active_voice_sessions,
        );
        RichReply::success(translate(locale, MessageKey::PingTitle), desc, true)
    }

    fn cmd_help() -> RichReply {
        let desc = "\
**Playback**\n\
`/play <link or song>` • `/mplay <query>` • `/msearch <query>` • `/mnext <query>`\n\
`/mjoin` • `/mleave` • `/mpause` • `/mresume` • `/mskip` • `/mstop`\n\
`/mnow` • `/mrestart` • `/mseek <secs>` • `/mvol <0-200>`\n\n\
**Queue & Modes**\n\
`/mqueue view|remove|clear|shuffle|move|jump`\n\
`/mrepeat <off|track|queue>` • `/mshuffle` • `/mautoplay` • `/mrandom` • `/mfilter`\n\n\
**Playlists**\n\
`/mplaylist create|save|delete|rename|add|remove|view|play|list`\n\n\
**Server & Utility**\n\
`/mdj [role]` • `/mvoteskip` • `/mvotestop` • `/msettings` • `/mhistory` • `/mstats` • `/mping`";
        RichReply::info("MARIN BOT Commands", desc, true)
    }

    async fn cmd_join(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        let vc = input
            .access
            .user_voice_channel
            .ok_or_else(|| MarinError::Unauthorized("join a voice channel first".into()))?;
        self.music.join(guild_id, vc).await?;
        Ok(RichReply::success(
            "Connected",
            format!("Joined voice channel <#{}>.", vc.get()),
            false,
        ))
    }

    async fn cmd_leave(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOnly, &input.access)?;
        self.music.leave(guild_id).await?;
        self.votes.reset_guild(guild_id);
        self.clear_player_message(guild_id);
        Ok(RichReply::info(
            "Disconnected",
            "Left the voice channel and cleaned up this server's playback session.",
            false,
        ))
    }

    async fn cmd_play(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
        play_next: bool,
    ) -> Result<RichReply, MarinError> {
        let vc = input
            .access
            .user_voice_channel
            .ok_or_else(|| MarinError::Unauthorized("join a voice channel first".into()))?;
        let query = required_arg(&input.args, "query")?;

        let resolved = self
            .providers
            .resolve_play_query(
                query,
                input.user_id,
                self.playback_config.max_playlist_import_tracks,
                None,
            )
            .await?;

        match resolved {
            ResolvedQuery::SingleTrack(track) => {
                if track.playable && !track.source_kind.is_metadata_only() {
                    self.music.join(guild_id, vc).await?;
                }
                let outcome = if play_next {
                    self.music.play_next(guild_id, track).await?
                } else {
                    self.music.enqueue_track(guild_id, track).await?
                };
                match outcome {
                    EnqueueOutcome::StartedPlaying(t) => {
                        self.record_history_if_enabled(guild_id, &t).await;
                        self.cmd_nowplaying(guild_id).await
                    }
                    EnqueueOutcome::Queued { position, track } => Ok(RichReply::success(
                        "Added to Queue",
                        format!(
                            "**{}** by {} queued at position `#{position}`.",
                            track.title, track.artist
                        ),
                        false,
                    )),
                }
            }
            ResolvedQuery::Playlist(pl) => self.handle_playlist_play_result(guild_id, vc, pl).await,
            ResolvedQuery::SearchResults(tracks) => {
                let Some(first) = tracks.into_iter().next() else {
                    return Err(MarinError::NotFound(
                        "no matching authorized tracks found".into(),
                    ));
                };
                self.music.join(guild_id, vc).await?;
                let outcome = if play_next {
                    self.music.play_next(guild_id, first).await?
                } else {
                    self.music.enqueue_track(guild_id, first).await?
                };
                match outcome {
                    EnqueueOutcome::StartedPlaying(t) => {
                        self.record_history_if_enabled(guild_id, &t).await;
                        self.cmd_nowplaying(guild_id).await
                    }
                    EnqueueOutcome::Queued { position, track } => Ok(RichReply::success(
                        "Added to Queue",
                        format!(
                            "**{}** by {} queued at position `#{position}`.",
                            track.title, track.artist
                        ),
                        false,
                    )),
                }
            }
        }
    }

    async fn handle_playlist_play_result(
        &self,
        guild_id: GuildId,
        vc: ChannelId,
        pl: marin_providers::PlaylistImportResult,
    ) -> Result<RichReply, MarinError> {
        if pl
            .tracks
            .iter()
            .any(|t| t.playable && !t.source_kind.is_metadata_only())
        {
            self.music.join(guild_id, vc).await?;
        }
        self.metrics.record_playlist_imported();
        let batch = self
            .music
            .enqueue_tracks(guild_id, pl.tracks.clone())
            .await?;
        if let Some(ref started) = batch.started_track {
            self.record_history_if_enabled(guild_id, started).await;
            let mut reply = self.cmd_nowplaying(guild_id).await?;
            let extra_notice = if batch.unplayable_count > 0 {
                format!(
                    " (`{}` unavailable/metadata-only track(s) skipped)",
                    batch.unplayable_count
                )
            } else {
                String::new()
            };
            reply.content = Some(format!(
                "Loaded playlist **{}** — playing now + `{}` track(s) queued next!{extra_notice}",
                pl.title, batch.queued_count
            ));
            return Ok(reply);
        }
        if batch.queued_count > 0 {
            return Ok(RichReply::success(
                "Playlist Queued",
                format!(
                    "Added `{}` track(s) from **{}** to the queue.",
                    batch.queued_count, pl.title
                ),
                false,
            ));
        }
        Ok(RichReply::embed(
            build_playlist_import_embed(&pl, &batch),
            false,
        ))
    }

    async fn cmd_search(&self, input: &SlashInput) -> Result<RichReply, MarinError> {
        let query = required_arg(&input.args, "query")?;
        let results = self
            .providers
            .search_tracks(query, 5, input.user_id)
            .await?;
        if results.is_empty() {
            return Ok(RichReply::warn(
                "No Results",
                "No authorized audio tracks matched your search query.",
                true,
            ));
        }
        let lines: Vec<String> = results
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let dur = t
                    .duration_ms
                    .map_or_else(|| "?".to_owned(), format_duration);
                format!("`{}.` **{}** — {} (`{dur}`)", i + 1, t.title, t.artist)
            })
            .collect();
        Ok(RichReply::info("Search Results", lines.join("\n"), true))
    }

    async fn cmd_pause(
        &self,
        guild_id: GuildId,
        access: &MemberAccess,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::EveryoneInVoice, access)?;
        self.music.pause(guild_id).await?;
        Ok(RichReply::info("Paused", "Playback paused.", false))
    }

    async fn cmd_resume(
        &self,
        guild_id: GuildId,
        access: &MemberAccess,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::EveryoneInVoice, access)?;
        self.music.resume(guild_id).await?;
        Ok(RichReply::success("Resumed", "Playback resumed.", false))
    }

    async fn cmd_skip(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOrRequester, &input.access)?;
        let next = self.advance_with_autoplay(guild_id, input.user_id).await?;
        self.votes.reset_guild(guild_id);
        match next {
            Some(t) => Ok(RichReply::info(
                "Skipped",
                format!("Now playing **{}** by {}.", t.title, t.artist),
                false,
            )),
            None => Ok(RichReply::info(
                "Skipped",
                "Reached the end of the queue.",
                false,
            )),
        }
    }

    async fn cmd_stop(
        &self,
        guild_id: GuildId,
        access: &MemberAccess,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOnly, access)?;
        self.music.stop(guild_id).await?;
        self.votes.reset_guild(guild_id);
        Ok(RichReply::info(
            "Stopped",
            "Playback stopped and queue cleared.",
            false,
        ))
    }

    async fn cmd_restart(
        &self,
        guild_id: GuildId,
        access: &MemberAccess,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOrRequester, access)?;
        self.music.restart(guild_id).await?;
        self.cmd_nowplaying(guild_id).await
    }

    async fn cmd_seek(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOrRequester, &input.access)?;
        let secs: u64 = required_arg(&input.args, "seconds")?
            .parse()
            .map_err(|_| MarinError::InvalidInput("invalid seconds value".into()))?;
        self.music
            .seek(guild_id, secs.saturating_mul(1_000))
            .await?;
        Ok(RichReply::info(
            "Seeked",
            format!(
                "Jumped to `{}`.",
                format_duration(secs.saturating_mul(1_000))
            ),
            false,
        ))
    }

    async fn cmd_volume(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOnly, &input.access)?;
        let level: u8 = required_arg(&input.args, "level")?
            .parse()
            .map_err(|_| MarinError::InvalidInput("volume must be 0..=200".into()))?;
        let applied = self.music.set_volume(guild_id, level).await?;
        Ok(RichReply::info(
            "Volume Updated",
            format!("Server volume set to `{applied}%`."),
            false,
        ))
    }

    async fn cmd_nowplaying(&self, guild_id: GuildId) -> Result<RichReply, MarinError> {
        let snap = self
            .music
            .snapshot(guild_id)
            .await
            .ok_or_else(|| MarinError::NotFound("no active playback session".into()))?;
        Ok(RichReply::player(
            build_now_playing_embed(&snap),
            build_player_components(&snap),
        ))
    }

    async fn cmd_queue(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        match input.subcommand.as_deref().unwrap_or("view") {
            "view" => {
                let page: usize = input
                    .args
                    .get("page")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1);
                let qp = self.music.queue_page(guild_id, page, 10).await;
                let current = self
                    .music
                    .snapshot(guild_id)
                    .await
                    .and_then(|s| s.current_track);
                Ok(RichReply {
                    content: None,
                    embed: Some(build_queue_embed(&qp, current.as_ref())),
                    components: build_queue_components(&qp),
                    ephemeral: false,
                    is_player_message: false,
                })
            }
            "remove" => {
                check_member_permission(PermissionAction::DjOrRequester, &input.access)?;
                let pos: usize = required_arg(&input.args, "position")?
                    .parse()
                    .map_err(|_| MarinError::InvalidInput("invalid position".into()))?;
                let removed = self.music.queue_remove(guild_id, pos).await?;
                Ok(RichReply::info(
                    "Removed from Queue",
                    format!("Removed **{}** from position `#{pos}`.", removed.title),
                    false,
                ))
            }
            "clear" => {
                check_member_permission(PermissionAction::DjOnly, &input.access)?;
                let count = self.music.queue_clear(guild_id).await;
                Ok(RichReply::info(
                    "Queue Cleared",
                    format!("Removed `{count}` upcoming track(s)."),
                    false,
                ))
            }
            "shuffle" => {
                check_member_permission(PermissionAction::DjOnly, &input.access)?;
                let count = self.music.queue_shuffle(guild_id).await;
                Ok(RichReply::info(
                    "Queue Shuffled",
                    format!("Shuffled `{count}` upcoming track(s)."),
                    false,
                ))
            }
            "move" => {
                check_member_permission(PermissionAction::DjOnly, &input.access)?;
                let from: usize = required_arg(&input.args, "from")?
                    .parse()
                    .map_err(|_| MarinError::InvalidInput("invalid from position".into()))?;
                let to: usize = required_arg(&input.args, "to")?
                    .parse()
                    .map_err(|_| MarinError::InvalidInput("invalid to position".into()))?;
                let moved = self.music.queue_move(guild_id, from, to).await?;
                Ok(RichReply::info(
                    "Track Moved",
                    format!("Moved **{}** from `#{from}` to `#{to}`.", moved.title),
                    false,
                ))
            }
            "jump" => {
                check_member_permission(PermissionAction::DjOnly, &input.access)?;
                let pos: usize = required_arg(&input.args, "position")?
                    .parse()
                    .map_err(|_| MarinError::InvalidInput("invalid position".into()))?;
                let target = self.music.queue_jump(guild_id, pos).await?;
                self.record_history_if_enabled(guild_id, &target).await;
                self.votes.reset_guild(guild_id);
                self.cmd_nowplaying(guild_id).await
            }
            other => Err(MarinError::InvalidInput(format!(
                "unknown queue subcommand: {other}"
            ))),
        }
    }

    async fn cmd_repeat(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOnly, &input.access)?;
        let mode = match required_arg(&input.args, "mode")? {
            "off" => RepeatMode::Off,
            "track" => RepeatMode::Track,
            "queue" => RepeatMode::Queue,
            other => {
                return Err(MarinError::InvalidInput(format!(
                    "invalid repeat mode: {other}"
                )))
            }
        };
        self.music.set_repeat_mode(guild_id, mode).await;
        Ok(RichReply::info(
            "Repeat Mode",
            format!("Repeat mode set to **{}**.", mode.label()),
            false,
        ))
    }

    async fn cmd_shuffle_toggle(
        &self,
        guild_id: GuildId,
        access: &MemberAccess,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOnly, access)?;
        let current = self
            .music
            .snapshot(guild_id)
            .await
            .is_some_and(|s| s.shuffle);
        let next = !current;
        self.music.set_shuffle(guild_id, next).await;
        if next {
            let _ = self.music.queue_shuffle(guild_id).await;
        }
        Ok(RichReply::info(
            "Shuffle Mode",
            format!("Shuffle is now **{}**.", if next { "On" } else { "Off" }),
            false,
        ))
    }

    async fn cmd_autoplay(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOnly, &input.access)?;
        let enabled = required_arg(&input.args, "enabled")? == "true";
        self.music.set_autoplay(guild_id, enabled).await;
        let mut settings = self.guild_settings(guild_id).await;
        settings.autoplay = enabled;
        settings.updated_at = Utc::now();
        let _ = self.store.upsert_guild_settings(&settings).await;
        self.settings_cache.insert(guild_id, settings);
        Ok(RichReply::info(
            "Autoplay",
            format!(
                "Autoplay is now **{}** (uses authorized recommendations only).",
                if enabled { "On" } else { "Off" }
            ),
            false,
        ))
    }

    async fn cmd_random(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOnly, &input.access)?;
        match self.music.play_random(guild_id).await? {
            Some(t) => {
                self.record_history_if_enabled(guild_id, &t).await;
                self.votes.reset_guild(guild_id);
                self.cmd_nowplaying(guild_id).await
            }
            None => Ok(RichReply::warn(
                "Queue Empty",
                "Add tracks to the queue before picking a random song.",
                true,
            )),
        }
    }

    async fn cmd_filter(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::DjOnly, &input.access)?;
        let preset = match required_arg(&input.args, "preset")? {
            "off" => AudioFilterPreset::Off,
            "bass_boost" => AudioFilterPreset::BassBoost,
            "treble_boost" => AudioFilterPreset::TrebleBoost,
            "nightcore" => AudioFilterPreset::Nightcore,
            "slowed" => AudioFilterPreset::Slowed,
            "normalize" => AudioFilterPreset::Normalize,
            other => {
                return Err(MarinError::InvalidInput(format!(
                    "unknown filter preset: {other}"
                )));
            }
        };
        self.music
            .set_filter(guild_id, AudioFilterConfig::with_preset(preset))
            .await?;
        Ok(RichReply::info(
            "Audio Filter",
            format!("Filter set to **{preset}** (applies on next track or `/mrestart`)."),
            false,
        ))
    }

    #[allow(clippy::too_many_lines)]
    async fn cmd_playlist(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        let is_dj = input.access.is_admin || input.access.has_dj_role;
        match input.subcommand.as_deref().unwrap_or("list") {
            "create" => {
                let name = required_arg(&input.args, "name")?;
                let desc = input.args.get("description").map(String::as_str);
                let is_server = input.args.get("server").is_some_and(|v| v == "true");
                let doc = self
                    .playlists
                    .create(
                        input.user_id,
                        Some(guild_id),
                        name,
                        desc,
                        is_server,
                        !is_server,
                        is_dj,
                    )
                    .await?;
                Ok(RichReply::success(
                    "Playlist Created",
                    format!(
                        "Created {} playlist **{}**.",
                        if doc.is_server_playlist {
                            "server"
                        } else {
                            "personal"
                        },
                        doc.name
                    ),
                    true,
                ))
            }
            "save" => {
                let name = required_arg(&input.args, "name")?;
                let mut tracks = Vec::new();
                if let Some(snap) = self.music.snapshot(guild_id).await {
                    if let Some(curr) = snap.current_track {
                        tracks.push(curr);
                    }
                    let qp = self.music.queue_page(guild_id, 1, 500).await;
                    tracks.extend(qp.items.into_iter().map(|(_, t)| t));
                }
                if tracks.is_empty() {
                    return Err(MarinError::InvalidInput("nothing to save right now".into()));
                }
                let doc = self
                    .playlists
                    .save_tracks(input.user_id, Some(guild_id), name, &tracks, false, is_dj)
                    .await?;
                Ok(RichReply::success(
                    "Playlist Saved",
                    format!("Saved `{}` track(s) to **{}**.", doc.tracks.len(), doc.name),
                    true,
                ))
            }
            "delete" => {
                let name = required_arg(&input.args, "name")?;
                self.playlists
                    .delete(input.user_id, Some(guild_id), name, is_dj)
                    .await?;
                Ok(RichReply::info(
                    "Playlist Deleted",
                    format!("Deleted playlist **{name}**."),
                    true,
                ))
            }
            "rename" => {
                let name = required_arg(&input.args, "name")?;
                let new_name = required_arg(&input.args, "new_name")?;
                let doc = self
                    .playlists
                    .rename(input.user_id, Some(guild_id), name, new_name, is_dj)
                    .await?;
                Ok(RichReply::success(
                    "Playlist Renamed",
                    format!("Renamed **{name}** to **{}**.", doc.name),
                    true,
                ))
            }
            "add" => {
                let name = required_arg(&input.args, "name")?;
                let query = required_arg(&input.args, "query")?;
                let resolved = self
                    .providers
                    .resolve_play_query(query, input.user_id, 1, None)
                    .await?;
                let track = match resolved {
                    ResolvedQuery::SingleTrack(t) => t,
                    ResolvedQuery::SearchResults(mut list) if !list.is_empty() => list.remove(0),
                    _ => return Err(MarinError::NotFound("no track found to add".into())),
                };
                let count = self
                    .playlists
                    .add_track(input.user_id, Some(guild_id), name, &track, is_dj)
                    .await?;
                Ok(RichReply::success(
                    "Track Added to Playlist",
                    format!(
                        "Added **{}** to **{name}** (`{count}` tracks).",
                        track.title
                    ),
                    true,
                ))
            }
            "remove" => {
                let name = required_arg(&input.args, "name")?;
                let pos: usize = required_arg(&input.args, "position")?
                    .parse()
                    .map_err(|_| MarinError::InvalidInput("invalid position".into()))?;
                let removed = self
                    .playlists
                    .remove_track(input.user_id, Some(guild_id), name, pos, is_dj)
                    .await?;
                Ok(RichReply::info(
                    "Track Removed",
                    format!("Removed **{}** from **{name}**.", removed.title),
                    true,
                ))
            }
            "view" => {
                let name = required_arg(&input.args, "name")?;
                let page: usize = input
                    .args
                    .get("page")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1);
                let pl = self
                    .playlists
                    .view_page(input.user_id, Some(guild_id), name, page, 10)
                    .await?;
                let lines: Vec<String> = if pl.items.is_empty() {
                    vec!["This playlist is empty.".to_owned()]
                } else {
                    pl.items
                        .iter()
                        .map(|(p, t)| format!("`{p}.` **{}** — {}", t.title, t.artist))
                        .collect()
                };
                Ok(RichReply::info(
                    format!(
                        "Playlist: {} ({}/{})",
                        pl.playlist_name, pl.page, pl.total_pages
                    ),
                    lines.join("\n"),
                    true,
                ))
            }
            "play" => {
                let vc = input
                    .access
                    .user_voice_channel
                    .ok_or_else(|| MarinError::Unauthorized("join a voice channel first".into()))?;
                let name = required_arg(&input.args, "name")?;
                let (pl_name, tracks) = self
                    .playlists
                    .load_tracks(input.user_id, Some(guild_id), name)
                    .await?;
                self.music.join(guild_id, vc).await?;
                let batch = self.music.enqueue_tracks(guild_id, tracks).await?;
                if let Some(ref started) = batch.started_track {
                    self.record_history_if_enabled(guild_id, started).await;
                }
                Ok(RichReply::success(
                    "Playlist Loaded",
                    format!(
                        "Loaded **{}** — `{}` queued, `{}` skipped (metadata-only/unplayable).",
                        pl_name,
                        batch.queued_count + usize::from(batch.started_track.is_some()),
                        batch.unplayable_count
                    ),
                    false,
                ))
            }
            "list" => {
                let list = self.playlists.list(input.user_id, Some(guild_id)).await?;
                if list.is_empty() {
                    return Ok(RichReply::info(
                        "Saved Playlists",
                        "No saved playlists yet. Use `/mplaylist create` or `/mplaylist save`.",
                        true,
                    ));
                }
                let lines: Vec<String> = list
                    .iter()
                    .map(|p| {
                        let scope = if p.is_server_playlist {
                            "Server"
                        } else if p.is_private {
                            "Private"
                        } else {
                            "Personal"
                        };
                        format!("• **{}** ({scope}) — `{}` track(s)", p.name, p.tracks.len())
                    })
                    .collect();
                Ok(RichReply::info("Saved Playlists", lines.join("\n"), true))
            }
            other => Err(MarinError::InvalidInput(format!(
                "unknown playlist subcommand: {other}"
            ))),
        }
    }

    async fn cmd_djrole(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::AdminOnly, &input.access)?;
        let role_id = input
            .args
            .get("role")
            .and_then(|raw| raw.parse::<u64>().ok());
        let mut settings = self.guild_settings(guild_id).await;
        settings.dj_role_id = role_id;
        settings.updated_at = Utc::now();
        self.store.upsert_guild_settings(&settings).await?;
        self.settings_cache.insert(guild_id, settings);

        let msg = role_id.map_or_else(
            || "Cleared the DJ role for this server.".to_owned(),
            |id| format!("Set DJ role to <@&{id}>."),
        );
        Ok(RichReply::success("DJ Role Updated", msg, true))
    }

    async fn cmd_vote(
        &self,
        guild_id: GuildId,
        input: &SlashInput,
        kind: VoteKind,
    ) -> Result<RichReply, MarinError> {
        check_member_permission(PermissionAction::EveryoneInVoice, &input.access)?;
        let settings = self.guild_settings(guild_id).await;
        let outcome = self.votes.cast_vote(
            guild_id,
            kind,
            input.user_id,
            input.voice_listeners,
            settings.vote_skip_ratio,
        );
        match outcome {
            VoteOutcome::Passed { required } => {
                match kind {
                    VoteKind::Skip => {
                        let _ = self.advance_with_autoplay(guild_id, input.user_id).await?;
                    }
                    VoteKind::Stop => {
                        self.music.stop(guild_id).await?;
                    }
                }
                self.votes.reset_guild(guild_id);
                Ok(RichReply::success(
                    "Vote Passed",
                    format!(
                        "Reached `{required}` vote(s) — {} executed.",
                        if kind == VoteKind::Skip {
                            "skip"
                        } else {
                            "stop"
                        }
                    ),
                    false,
                ))
            }
            VoteOutcome::Recorded { current, required } => Ok(RichReply::info(
                "Vote Recorded",
                format!("`{current}/{required}` votes recorded."),
                false,
            )),
            VoteOutcome::AlreadyVoted { current, required } => Ok(RichReply::warn(
                "Already Voted",
                format!("You already voted (`{current}/{required}`)."),
                true,
            )),
        }
    }

    async fn cmd_settings(&self, guild_id: GuildId) -> Result<RichReply, MarinError> {
        let s = self.guild_settings(guild_id).await;
        let dj = s
            .dj_role_id
            .map_or_else(|| "None".to_owned(), |id| format!("<@&{id}>"));
        let desc = format!(
            "**DJ Role:** {dj}\n**Default Volume:** `{}%`\n**Vote Ratio:** `{:.0}%`\n**Autoplay:** `{}`\n**24/7 Mode:** `{}`\n**Locale:** `{}`",
            s.default_volume,
            s.vote_skip_ratio * 100.0,
            if s.autoplay { "On" } else { "Off" },
            if s.twenty_four_seven { "On" } else { "Off" },
            s.locale
        );
        Ok(RichReply::info("Server Settings", desc, true))
    }

    async fn cmd_history(
        &self,
        guild_id: GuildId,
        _input: &SlashInput,
    ) -> Result<RichReply, MarinError> {
        if !self.playback_config.enable_history {
            return Ok(RichReply::warn(
                "History Disabled",
                "Playback history is disabled by host configuration.",
                true,
            ));
        }
        let entries = self.store.recent_guild_history(guild_id, 10).await?;
        if entries.is_empty() {
            return Ok(RichReply::info(
                "Recently Played",
                "No playback history recorded for this server yet.",
                true,
            ));
        }
        let lines: Vec<String> = entries
            .iter()
            .enumerate()
            .map(|(i, e)| format!("`{}.` **{}** — {}", i + 1, e.title, e.artist))
            .collect();
        Ok(RichReply::info("Recently Played", lines.join("\n"), true))
    }

    async fn cmd_stats(&self, guild_id: GuildId) -> Result<RichReply, MarinError> {
        if !self.playback_config.enable_stats {
            return Ok(RichReply::warn(
                "Stats Disabled",
                "Server playback statistics are disabled by host configuration.",
                true,
            ));
        }
        let stats = self.store.guild_stats(guild_id, 5).await?;
        let mut desc = format!("**Total tracks played:** `{}`\n", stats.total_plays);
        if !stats.top_tracks.is_empty() {
            desc.push_str("\n**Most Requested:**\n");
            for (i, t) in stats.top_tracks.iter().enumerate() {
                let _ = writeln!(
                    desc,
                    "`{}.` **{}** — {} (`{}` plays)",
                    i + 1,
                    t.title,
                    t.artist,
                    t.play_count
                );
            }
        }
        Ok(RichReply::info("Server Music Stats", desc, true))
    }

    async fn advance_with_autoplay(
        &self,
        guild_id: GuildId,
        requester_id: UserId,
    ) -> Result<Option<Track>, MarinError> {
        let prev_snap = self.music.snapshot(guild_id).await;
        if let Some(next) = self.music.advance_on_track_end(guild_id).await? {
            self.record_history_if_enabled(guild_id, &next).await;
            return Ok(Some(next));
        }

        if let Some(snap) = prev_snap {
            if snap.autoplay {
                if let Some(seed) = snap.current_track {
                    let recs = self
                        .providers
                        .recommend_for_autoplay(&seed, 1, requester_id)
                        .await;
                    if let Some(rec) = recs.into_iter().next() {
                        if let Ok(()) = self.music.play_now(guild_id, rec.clone()).await {
                            self.record_history_if_enabled(guild_id, &rec).await;
                            return Ok(Some(rec));
                        }
                    }
                }
            }
        }
        Ok(None)
    }

    async fn record_history_if_enabled(&self, guild_id: GuildId, track: &Track) {
        if !self.playback_config.enable_history && !self.playback_config.enable_stats {
            return;
        }
        if let Ok(Some(prefs)) = self.store.get_user_preferences(track.requested_by).await {
            if prefs.history_opt_out {
                return;
            }
        }
        let entry = PlaybackHistoryDoc {
            guild_id: guild_id.get(),
            user_id: track.requested_by.get(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            source_url: track.source_url.clone(),
            duration_ms: track.duration_ms,
            played_at: Utc::now(),
        };
        if let Err(err) = self.store.record_playback_history(&entry).await {
            self.metrics.record_db_error();
            tracing::warn!(%guild_id, error = %err, "failed to record playback history");
        }
    }
}

fn normalize_command_name(raw: &str) -> &str {
    match raw {
        "mplay" => "play",
        "msearch" => "search",
        "mnext" => "playnext",
        "mpause" => "pause",
        "mresume" => "resume",
        "mskip" => "skip",
        "mstop" => "stop",
        "mjoin" => "join",
        "mleave" => "leave",
        "mnow" => "nowplaying",
        "mrestart" => "restart",
        "mseek" => "seek",
        "mvol" => "volume",
        "mqueue" => "queue",
        "mrepeat" => "repeat",
        "mshuffle" => "shuffle",
        "mautoplay" => "autoplay",
        "mrandom" => "random",
        "mfilter" => "filter",
        "mplaylist" => "playlist",
        "mdj" => "djrole",
        "mvoteskip" => "voteskip",
        "mvotestop" => "votestop",
        "msettings" => "settings",
        "mhistory" => "history",
        "mstats" => "stats",
        "mping" => "ping",
        "mhelp" => "help",
        other => other,
    }
}

fn required_arg<'a>(args: &'a HashMap<String, String>, key: &str) -> Result<&'a str, MarinError> {
    args.get(key)
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| MarinError::InvalidInput(format!("missing required option '{key}'")))
}
