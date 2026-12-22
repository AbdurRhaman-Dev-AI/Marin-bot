use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use async_trait::async_trait;
use marin_audio::{ReconnectPolicy, SongbirdVoiceBackend};
use marin_commands::{
    all_slash_commands, check_bot_voice_permissions, BotVoicePermissions, MarinApp, MemberAccess,
    RichReply, SlashInput,
};
use marin_common::{ChannelId, GuildId, MessageId, UserId};
use marin_config::AppConfig;
use marin_database::{DataStore, InMemoryStore, MongoStore};
use marin_monitoring::BotMetrics;
use marin_music::MusicManager;
use marin_playlists::PlaylistService;
use marin_providers::ProviderHub;
use serenity::all::{
    ChannelId as SerenityChannelId, Client, Command, CommandDataOption, CommandDataOptionValue,
    CommandInteraction, Context, CreateInteractionResponse, CreateInteractionResponseFollowup,
    CreateInteractionResponseMessage, EditInteractionResponse, EditMessage, EventHandler,
    GatewayIntents, Guild, GuildId as SerenityGuildId, Interaction, MessageId as SerenityMessageId,
    Permissions, Ready, ResumedEvent, RoleId, UnavailableGuild, VoiceState,
};
use songbird::SerenityInit;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Serenity event handler bridging Discord Gateway events to the unified [`MarinApp`].
pub struct MarinEventHandler<S: DataStore + 'static> {
    app: Arc<MarinApp<SongbirdVoiceBackend, S>>,
    dev_guild_id: Option<u64>,
}

impl<S: DataStore + 'static> MarinEventHandler<S> {
    pub fn new(app: Arc<MarinApp<SongbirdVoiceBackend, S>>, dev_guild_id: Option<u64>) -> Self {
        Self { app, dev_guild_id }
    }

    async fn build_member_access(
        &self,
        ctx: &Context,
        guild_id: Option<SerenityGuildId>,
        user_id: u64,
        is_admin: bool,
        role_ids: &[RoleId],
    ) -> (MemberAccess, usize) {
        let Some(gid) = guild_id else {
            return (
                MemberAccess {
                    user_id: UserId::from(user_id),
                    is_admin,
                    has_dj_role: false,
                    user_voice_channel: None,
                    bot_voice_channel: None,
                    requester_id: None,
                },
                1,
            );
        };

        let settings = self.app.guild_settings(GuildId::from(gid.get())).await;
        let has_dj_role = settings
            .dj_role_id
            .is_some_and(|dj| role_ids.iter().any(|r| r.get() == dj));

        let (user_vc, listeners) = ctx.cache.guild(gid).map_or((None, 1), |guild| {
            let vc = guild
                .voice_states
                .get(&serenity::all::UserId::new(user_id))
                .and_then(|vs| vs.channel_id);
            let count = vc.map_or(1, |channel| {
                guild
                    .voice_states
                    .values()
                    .filter(|vs| vs.channel_id == Some(channel))
                    .count()
                    .saturating_sub(1)
                    .max(1)
            });
            (vc.map(|c| ChannelId::from(c.get())), count)
        });

        let snap = self.app.music.snapshot(GuildId::from(gid.get())).await;
        let bot_vc = snap.as_ref().and_then(|s| s.voice_channel);
        let requester_id = snap.and_then(|s| s.current_track).map(|t| t.requested_by);

        (
            MemberAccess {
                user_id: UserId::from(user_id),
                is_admin,
                has_dj_role,
                user_voice_channel: user_vc,
                bot_voice_channel: bot_vc,
                requester_id,
            },
            listeners,
        )
    }
}

#[async_trait]
impl<S: DataStore + 'static> EventHandler for MarinEventHandler<S> {
    async fn ready(&self, ctx: Context, ready: Ready) {
        tracing::info!(
            bot_user = %ready.user.name,
            bot_id = ready.user.id.get(),
            guild_count = ready.guilds.len(),
            "connected to Discord gateway"
        );

        let commands = all_slash_commands();
        let sync_result = if let Some(dev_guild_id) = self.dev_guild_id {
            let guild_id = SerenityGuildId::new(dev_guild_id);
            tracing::info!(
                dev_guild_id,
                command_count = commands.len(),
                "syncing guild slash commands"
            );
            guild_id.set_commands(&ctx.http, commands).await
        } else {
            tracing::info!(
                command_count = commands.len(),
                "syncing global slash commands"
            );
            Command::set_global_commands(&ctx.http, commands).await
        };

        match sync_result {
            Ok(registered) => {
                tracing::info!(count = registered.len(), "slash commands synchronized");
            }
            Err(err) => {
                tracing::error!(error = %err, "failed to synchronize slash commands");
            }
        }

        self.app.metrics.set_ready(true);
    }

    async fn guild_create(&self, _ctx: Context, guild: Guild, is_new: Option<bool>) {
        self.app.metrics.inc_active_guilds();
        tracing::debug!(guild_id = guild.id.get(), is_new = ?is_new, "guild available");
    }

    async fn guild_delete(
        &self,
        _ctx: Context,
        incomplete: UnavailableGuild,
        _full: Option<Guild>,
    ) {
        self.app.metrics.dec_active_guilds();
        let gid = GuildId::from(incomplete.id.get());
        let _ = self.app.music.leave(gid).await;
        self.app.clear_player_message(gid);
        tracing::debug!(
            guild_id = incomplete.id.get(),
            unavailable = incomplete.unavailable,
            "guild removed or unavailable"
        );
    }

    async fn resume(&self, _ctx: Context, _resumed: ResumedEvent) {
        self.app.metrics.record_reconnect_attempt();
        tracing::info!("Discord gateway session resumed");
    }

    async fn voice_state_update(&self, ctx: Context, _old: Option<VoiceState>, new: VoiceState) {
        let bot_id = ctx.cache.current_user().id;
        if new.user_id != bot_id {
            return;
        }
        if new.channel_id.is_none() {
            if let Some(gid) = new.guild_id {
                let guild_id = GuildId::from(gid.get());
                let _ = self.app.music.leave(guild_id).await;
                self.app.clear_player_message(guild_id);
                tracing::info!(%guild_id, "bot disconnected from voice channel; cleaned up session");
            }
        }
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        match interaction {
            Interaction::Command(cmd) => self.handle_command_interaction(ctx, cmd).await,
            Interaction::Component(comp) => {
                self.handle_component_interaction(ctx, comp).await;
            }
            _ => {}
        }
    }
}

impl<S: DataStore + 'static> MarinEventHandler<S> {
    async fn handle_component_interaction(
        &self,
        ctx: Context,
        comp: serenity::all::ComponentInteraction,
    ) {
        let Some(gid) = comp.guild_id else {
            return;
        };
        tracing::info!(
            guild_id = gid.get(),
            user_id = comp.user.id.get(),
            button = %comp.data.custom_id,
            "button interaction received"
        );

        let needs_defer = matches!(
            comp.data.custom_id.as_str(),
            "marin:skip" | "marin:prev" | "marin:seek_back" | "marin:seek_fwd"
        );
        let deferred = if needs_defer {
            comp.defer(&ctx.http).await.is_ok()
        } else {
            false
        };

        let is_admin = comp
            .member
            .as_ref()
            .and_then(|m| m.permissions)
            .is_some_and(Permissions::administrator);
        let roles = comp.member.as_ref().map_or(&[][..], |m| m.roles.as_slice());
        let (access, _) = self
            .build_member_access(&ctx, Some(gid), comp.user.id.get(), is_admin, roles)
            .await;

        let reply = self
            .app
            .handle_button(GuildId::from(gid.get()), &comp.data.custom_id, &access)
            .await;

        if deferred {
            if reply.is_player_message {
                if let Err(err) = comp.edit_response(&ctx.http, reply_to_edit(reply)).await {
                    tracing::warn!(error = %err, "failed to edit deferred button response");
                }
            } else if let Err(err) = comp
                .create_followup(&ctx.http, reply_to_followup(reply))
                .await
            {
                tracing::warn!(error = %err, "failed to send button followup");
            }
            return;
        }

        let msg = reply_to_message(reply.clone());
        let response = if reply.is_player_message {
            CreateInteractionResponse::UpdateMessage(msg)
        } else {
            CreateInteractionResponse::Message(msg)
        };
        if let Err(err) = comp.create_response(&ctx.http, response).await {
            tracing::warn!(error = %err, "failed to respond to button interaction");
        }
    }

    async fn handle_command_interaction(&self, ctx: Context, command: CommandInteraction) {
        let cmd_name = command.data.name.clone();
        tracing::info!(
            command = %cmd_name,
            guild_id = ?command.guild_id.map(SerenityGuildId::get),
            user_id = command.user.id.get(),
            "slash command received"
        );

        let is_instant = matches!(
            cmd_name.as_str(),
            "mping" | "mhelp" | "msettings" | "mhistory" | "mstats" | "ping" | "help"
        );
        // Immediately acknowledge slower voice/provider/DB commands so Discord never times out.
        let deferred = if is_instant {
            false
        } else if let Err(err) = command.defer(&ctx.http).await {
            tracing::warn!(command = %cmd_name, error = %err, "failed to defer interaction");
            false
        } else {
            true
        };

        let is_admin = command
            .member
            .as_ref()
            .and_then(|m| m.permissions)
            .is_some_and(Permissions::administrator);
        let roles = command
            .member
            .as_ref()
            .map_or(&[][..], |m| m.roles.as_slice());
        let (access, voice_listeners) = self
            .build_member_access(
                &ctx,
                command.guild_id,
                command.user.id.get(),
                is_admin,
                roles,
            )
            .await;

        if matches!(
            cmd_name.as_str(),
            "mjoin" | "join" | "mplay" | "play" | "mnext" | "playnext"
        ) {
            if let (Some(gid), Some(vc_id)) = (command.guild_id, access.user_voice_channel) {
                if let Some(warn_reply) = self.check_bot_voice_access(&ctx, gid, vc_id).await {
                    self.send_command_reply(&ctx, &command, &cmd_name, deferred, warn_reply)
                        .await;
                    return;
                }
            }
        }

        let (subcommand, args) = extract_command_options(&command.data.options);
        let input = SlashInput {
            guild_id: command.guild_id.map(|id| GuildId::from(id.get())),
            channel_id: ChannelId::from(command.channel_id.get()),
            user_id: UserId::from(command.user.id.get()),
            command_name: cmd_name.clone(),
            subcommand,
            args,
            access,
            voice_listeners,
            locale: self.app.default_locale(),
        };

        let reply = self.app.handle_slash(&input).await;
        self.send_command_reply(&ctx, &command, &cmd_name, deferred, reply)
            .await;
    }

    async fn send_command_reply(
        &self,
        ctx: &Context,
        command: &CommandInteraction,
        cmd_name: &str,
        deferred: bool,
        reply: RichReply,
    ) {
        let is_player = reply.is_player_message;

        if deferred {
            let edit = reply_to_edit(reply);
            match command.edit_response(&ctx.http, edit).await {
                Ok(sent) => {
                    if is_player {
                        if let Some(gid) = command.guild_id {
                            self.app.record_player_message(
                                GuildId::from(gid.get()),
                                ChannelId::from(sent.channel_id.get()),
                                MessageId::from(sent.id.get()),
                            );
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(command = %cmd_name, error = %err, "failed to edit deferred response");
                }
            }
            return;
        }

        let msg = reply_to_message(reply);
        if let Err(err) = command
            .create_response(&ctx.http, CreateInteractionResponse::Message(msg))
            .await
        {
            tracing::warn!(command = %cmd_name, error = %err, "failed to send interaction response");
            return;
        }

        if is_player {
            if let (Some(gid), Ok(sent)) = (command.guild_id, command.get_response(&ctx.http).await)
            {
                self.app.record_player_message(
                    GuildId::from(gid.get()),
                    ChannelId::from(sent.channel_id.get()),
                    MessageId::from(sent.id.get()),
                );
            }
        }
    }

    async fn check_bot_voice_access(
        &self,
        ctx: &Context,
        gid: SerenityGuildId,
        vc_id: ChannelId,
    ) -> Option<RichReply> {
        let bot_id = ctx.cache.current_user().id;
        let s_vc = SerenityChannelId::new(vc_id.get());

        let (cached_channel, cached_member, cached_perms) =
            ctx.cache.guild(gid).map_or((None, None, None), |guild| {
                let ch = guild.channels.get(&s_vc).cloned();
                let mem = guild.members.get(&bot_id).cloned();
                let perms = match (ch.as_ref(), mem.as_ref()) {
                    (Some(c), Some(m)) => Some(guild.user_permissions_in(c, m)),
                    _ => None,
                };
                (ch, mem, perms)
            });

        let bot_perms = if let Some(perms) = cached_perms {
            BotVoicePermissions {
                can_view: perms.view_channel(),
                can_connect: perms.connect(),
                can_speak: perms.speak(),
            }
        } else if let Some(ch) = cached_channel {
            let member = if cached_member.is_some() {
                cached_member
            } else {
                gid.member(&ctx.http, bot_id).await.ok()
            };
            let m = member?;
            let perms = ctx
                .cache
                .guild(gid)
                .map(|guild| guild.user_permissions_in(&ch, &m))?;
            BotVoicePermissions {
                can_view: perms.view_channel(),
                can_connect: perms.connect(),
                can_speak: perms.speak(),
            }
        } else {
            match ctx.http.get_channel(s_vc).await {
                Ok(_) => return None,
                Err(_) => BotVoicePermissions {
                    can_view: false,
                    can_connect: false,
                    can_speak: false,
                },
            }
        };

        if check_bot_voice_permissions(&bot_perms).is_ok() {
            return None;
        }

        let mut missing = Vec::new();
        if !bot_perms.can_view {
            missing.push("View Channel");
        }
        if !bot_perms.can_connect {
            missing.push("Connect");
        }
        if !bot_perms.can_speak {
            missing.push("Speak");
        }
        let missing_list = missing.join(", ");

        Some(RichReply::warn(
            "Missing Voice Channel Permissions",
            format!(
                "MARIN BOT cannot join <#{}> because it is missing: **{missing_list}**.\n\nPlease edit that voice channel's permissions to allow **MARIN BOT** (`View Channel`, `Connect`, and `Speak`), or join an open voice channel and try again.",
                vc_id.get()
            ),
            true,
        ))
    }
}

fn reply_to_edit_message(reply: RichReply) -> EditMessage {
    let mut edit = EditMessage::new().components(reply.components);
    if let Some(content) = reply.content {
        edit = edit.content(content);
    } else {
        edit = edit.content("");
    }
    if let Some(embed) = reply.embed {
        edit = edit.embed(embed);
    }
    edit
}

fn reply_to_followup(reply: RichReply) -> CreateInteractionResponseFollowup {
    let mut followup = CreateInteractionResponseFollowup::new()
        .ephemeral(reply.ephemeral)
        .components(reply.components);
    if let Some(content) = reply.content {
        followup = followup.content(content);
    }
    if let Some(embed) = reply.embed {
        followup = followup.embed(embed);
    }
    followup
}

fn reply_to_edit(reply: RichReply) -> EditInteractionResponse {
    let mut edit = EditInteractionResponse::new().components(reply.components);
    if let Some(content) = reply.content {
        edit = edit.content(content);
    }
    if let Some(embed) = reply.embed {
        edit = edit.embed(embed);
    }
    edit
}

fn reply_to_message(reply: RichReply) -> CreateInteractionResponseMessage {
    let mut msg = CreateInteractionResponseMessage::new()
        .ephemeral(reply.ephemeral)
        .components(reply.components);
    if let Some(content) = reply.content {
        msg = msg.content(content);
    }
    if let Some(embed) = reply.embed {
        msg = msg.embed(embed);
    }
    msg
}

fn extract_command_options(
    options: &[CommandDataOption],
) -> (Option<String>, HashMap<String, String>) {
    let mut args = HashMap::new();
    let mut subcommand = None;

    for opt in options {
        match &opt.value {
            CommandDataOptionValue::SubCommand(nested) => {
                subcommand = Some(opt.name.clone());
                for sub_opt in nested {
                    if let Some(v) = option_value_to_string(&sub_opt.value) {
                        args.insert(sub_opt.name.clone(), v);
                    }
                }
            }
            other => {
                if let Some(v) = option_value_to_string(other) {
                    args.insert(opt.name.clone(), v);
                }
            }
        }
    }

    (subcommand, args)
}

fn option_value_to_string(val: &CommandDataOptionValue) -> Option<String> {
    match val {
        CommandDataOptionValue::String(s) => Some(s.clone()),
        CommandDataOptionValue::Integer(i) => Some(i.to_string()),
        CommandDataOptionValue::Boolean(b) => Some(b.to_string()),
        CommandDataOptionValue::Number(n) => Some(n.to_string()),
        CommandDataOptionValue::Role(r) => Some(r.get().to_string()),
        CommandDataOptionValue::User(u) => Some(u.get().to_string()),
        CommandDataOptionValue::Channel(c) => Some(c.get().to_string()),
        _ => None,
    }
}

fn spawn_track_end_listener<S: DataStore + 'static>(
    app: Arc<MarinApp<SongbirdVoiceBackend, S>>,
    http: Arc<serenity::http::Http>,
    mut rx: mpsc::Receiver<GuildId>,
    shutdown: CancellationToken,
) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                maybe_guild = rx.recv() => {
                    let Some(guild_id) = maybe_guild else {
                        break;
                    };
                    if let Some(reply) = app.handle_track_finished(guild_id).await {
                        if let Some((ch_id, msg_id)) = app.get_player_message(guild_id) {
                            let edit = reply_to_edit_message(reply);
                            if let Err(err) = SerenityChannelId::new(ch_id.get())
                                .edit_message(&http, SerenityMessageId::new(msg_id.get()), edit)
                                .await
                            {
                                tracing::debug!(%guild_id, error = %err, "could not update player panel after track end");
                            }
                        }
                    }
                }
            }
        }
    });
}

/// Connects to MongoDB if reachable, otherwise falls back cleanly to [`InMemoryStore`]
/// with a warning log so the bot remains functional during temporary database outages.
pub async fn build_discord_client(
    config: &AppConfig,
    metrics: Arc<BotMetrics>,
    shutdown: CancellationToken,
) -> anyhow::Result<(Client, Arc<MusicManager<SongbirdVoiceBackend>>)> {
    let (track_end_tx, track_end_rx) = mpsc::channel::<GuildId>(64);
    let songbird_manager = songbird::Songbird::serenity();
    let voice_backend = Arc::new(
        SongbirdVoiceBackend::new(
            Arc::clone(&songbird_manager),
            config.providers.ffmpeg_path.clone(),
        )
        .context("failed to initialize Songbird voice backend")?
        .with_track_end_sender(track_end_tx),
    );
    let music_manager = Arc::new(MusicManager::new(
        voice_backend,
        Arc::clone(&metrics),
        config.playback.clone(),
        ReconnectPolicy {
            max_attempts: 2,
            base_delay_ms: 250,
            max_delay_ms: 1_000,
        },
    ));
    let providers = Arc::new(
        ProviderHub::from_config(&config.providers)
            .context("failed to initialize music providers")?,
    );

    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let cooldown = Duration::from_secs(config.security.command_cooldown_secs);

    match MongoStore::connect_and_migrate(&config.database, config.playback.history_retention_days)
        .await
    {
        Ok(mongo) => {
            let store = Arc::new(mongo);
            let playlists = Arc::new(PlaylistService::new(Arc::clone(&store)));
            let app = Arc::new(MarinApp::new(
                Arc::clone(&music_manager),
                providers,
                playlists,
                store,
                metrics,
                cooldown,
                config.playback.clone(),
            ));
            let handler = MarinEventHandler::new(Arc::clone(&app), config.discord.dev_guild_id);
            let client = Client::builder(config.discord.token.expose_secret(), intents)
                .event_handler(handler)
                .register_songbird_with(songbird_manager)
                .await
                .context("failed to construct Discord client")?;
            spawn_track_end_listener(app, Arc::clone(&client.http), track_end_rx, shutdown);
            Ok((client, music_manager))
        }
        Err(err) => {
            metrics.record_db_error();
            tracing::warn!(
                error = %err,
                "MongoDB unavailable; falling back to in-memory storage (playlists/settings won't persist across restarts)"
            );
            let store = Arc::new(InMemoryStore::new());
            let playlists = Arc::new(PlaylistService::new(Arc::clone(&store)));
            let app = Arc::new(MarinApp::new(
                Arc::clone(&music_manager),
                providers,
                playlists,
                store,
                metrics,
                cooldown,
                config.playback.clone(),
            ));
            let handler = MarinEventHandler::new(Arc::clone(&app), config.discord.dev_guild_id);
            let client = Client::builder(config.discord.token.expose_secret(), intents)
                .event_handler(handler)
                .register_songbird_with(songbird_manager)
                .await
                .context("failed to construct Discord client")?;
            spawn_track_end_listener(app, Arc::clone(&client.http), track_end_rx, shutdown);
            Ok((client, music_manager))
        }
    }
}

struct ReadySignalHandler {
    ready_tx: Arc<tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
}

#[async_trait]
impl EventHandler for ReadySignalHandler {
    async fn ready(&self, _ctx: Context, ready: Ready) {
        println!(
            "[SELF-TEST] Gateway ready as {} (id={})",
            ready.user.name,
            ready.user.id.get()
        );
        if let Some(tx) = self.ready_tx.lock().await.take() {
            let _ = tx.send(());
        }
    }
}

/// Runs a real end-to-end live Discord voice & Audius streaming self-test against a target channel.
pub async fn run_live_voice_self_test(
    config: &AppConfig,
    guild_id: u64,
    channel_id: u64,
) -> anyhow::Result<()> {
    use songbird::tracks::PlayMode;

    let _ = marin_monitoring::init_tracing(&config.monitoring);
    println!(
        "[SELF-TEST] Starting live Discord voice self-test: guild={guild_id} channel={channel_id}"
    );
    let metrics = Arc::new(BotMetrics::new(env!("CARGO_PKG_VERSION")));
    let songbird_manager = songbird::Songbird::serenity();
    let voice_backend = Arc::new(
        SongbirdVoiceBackend::new(
            Arc::clone(&songbird_manager),
            config.providers.ffmpeg_path.clone(),
        )
        .context("failed to initialize Songbird voice backend")?,
    );
    let music = Arc::new(MusicManager::new(
        Arc::clone(&voice_backend),
        Arc::clone(&metrics),
        config.playback.clone(),
        ReconnectPolicy {
            max_attempts: 2,
            base_delay_ms: 250,
            max_delay_ms: 1_000,
        },
    ));
    let providers = Arc::new(
        ProviderHub::from_config(&config.providers)
            .context("failed to initialize music providers")?,
    );

    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
    let handler = ReadySignalHandler {
        ready_tx: Arc::new(tokio::sync::Mutex::new(Some(ready_tx))),
    };
    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let mut client = Client::builder(config.discord.token.expose_secret(), intents)
        .event_handler(handler)
        .register_songbird_with(songbird_manager)
        .await
        .context("failed to construct Discord client")?;
    let shard_manager = Arc::clone(&client.shard_manager);
    let client_task = tokio::spawn(async move { client.start().await });

    tokio::time::timeout(Duration::from_secs(20), ready_rx)
        .await
        .context("timed out waiting for Discord Gateway ready")?
        .context("ready channel dropped before ready fired")?;

    let test_result =
        execute_live_voice_checks(&music, &voice_backend, &providers, guild_id, channel_id).await;
    let _ = music.leave(GuildId::from(guild_id)).await;
    shard_manager.shutdown_all().await;
    let _ = tokio::time::timeout(Duration::from_secs(5), client_task).await;

    let (p1, p2) = match test_result {
        Ok(res) => res,
        Err(err) => return Err(err),
    };
    assert_eq!(p1, PlayMode::Play);
    assert_eq!(p2, PlayMode::Play);
    println!("[SELF-TEST] ALL LIVE DISCORD VOICE CHECKS PASSED.");
    Ok(())
}

async fn execute_live_voice_checks(
    music: &MusicManager<SongbirdVoiceBackend>,
    voice_backend: &SongbirdVoiceBackend,
    providers: &ProviderHub,
    guild_id: u64,
    channel_id: u64,
) -> anyhow::Result<(songbird::tracks::PlayMode, songbird::tracks::PlayMode)> {
    let gid = GuildId::from(guild_id);
    let cid = ChannelId::from(channel_id);

    music
        .join(gid, cid)
        .await
        .context("failed to join target voice channel")?;
    println!("[SELF-TEST] Joined voice channel {channel_id} cleanly (DAVE/E2EE handshake OK)");

    let tracks = providers
        .search_tracks("lofi", 3, UserId::from(1))
        .await
        .context("Audius live search failed")?;
    anyhow::ensure!(tracks.len() >= 2, "expected at least 2 live Audius tracks");
    println!(
        "[SELF-TEST] Found {} live Audius tracks; #1='{}' #2='{}'",
        tracks.len(),
        tracks[0].title,
        tracks[1].title
    );

    let batch = music
        .enqueue_tracks(gid, tracks.into_iter().take(2).collect())
        .await
        .context("enqueue failed")?;
    anyhow::ensure!(
        batch.started_track.is_some(),
        "track #1 did not start playing"
    );

    let mut state1 = None;
    for sec in 1..=10 {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Some(st) = voice_backend.current_track_state(gid).await {
            println!(
                "[SELF-TEST] Track #1 poll t={sec}s: mode={:?} position={:?}",
                st.playing, st.position
            );
            let done = st.position > Duration::ZERO
                || !matches!(st.playing, songbird::tracks::PlayMode::Play);
            state1 = Some(st);
            if done {
                break;
            }
        }
    }
    let state1 = state1.context("no Songbird TrackState for track #1")?;
    anyhow::ensure!(
        state1.playing == songbird::tracks::PlayMode::Play && state1.position > Duration::ZERO,
        "track #1 is not actively playing audio frames: mode={:?} pos={:?}",
        state1.playing,
        state1.position
    );

    music.pause(gid).await.context("pause failed")?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    music.resume(gid).await.context("resume failed")?;
    let v_up = music
        .adjust_volume(gid, 10)
        .await
        .context("adjust_volume failed")?;
    let (muted, m_vol) = music.toggle_mute(gid).await.context("mute failed")?;
    let (unmuted, r_vol) = music.toggle_mute(gid).await.context("unmute failed")?;
    println!("[SELF-TEST] Pause/Resume OK | Volume +10={v_up}% | Mute=({muted},{m_vol}) Unmute=({unmuted},{r_vol})");

    let seek_pos = music
        .seek_relative(gid, 10_000)
        .await
        .context("HTTP FFmpeg seek_relative failed")?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let state_after_seek = voice_backend
        .current_track_state(gid)
        .await
        .context("no Songbird TrackState after HTTP seek")?;
    println!(
        "[SELF-TEST] Seek target={seek_pos}ms | After seek: mode={:?} position={:?}",
        state_after_seek.playing, state_after_seek.position
    );
    anyhow::ensure!(
        state_after_seek.playing == songbird::tracks::PlayMode::Play,
        "track failed to resume playing after HTTP seek"
    );

    let next_track = music
        .skip(gid)
        .await
        .context("skip failed")?
        .context("skip did not advance to track #2")?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let state2 = voice_backend
        .current_track_state(gid)
        .await
        .context("no Songbird TrackState for track #2")?;
    println!(
        "[SELF-TEST] Skipped to #2='{}' | mode={:?} position={:?}",
        next_track.title, state2.playing, state2.position
    );
    anyhow::ensure!(
        state2.playing == songbird::tracks::PlayMode::Play,
        "track #2 is not playing after skip"
    );

    Ok((state1.playing, state2.playing))
}
