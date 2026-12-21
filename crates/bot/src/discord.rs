use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use async_trait::async_trait;
use marin_audio::{ReconnectPolicy, SongbirdVoiceBackend};
use marin_commands::{all_slash_commands, MarinApp, MemberAccess, RichReply, SlashInput};
use marin_common::{ChannelId, GuildId, MessageId, UserId};
use marin_config::AppConfig;
use marin_database::{DataStore, InMemoryStore, MongoStore};
use marin_monitoring::BotMetrics;
use marin_music::MusicManager;
use marin_playlists::PlaylistService;
use marin_providers::ProviderHub;
use serenity::all::{
    Client, Command, CommandDataOption, CommandDataOptionValue, CommandInteraction, Context,
    CreateInteractionResponse, CreateInteractionResponseMessage, EventHandler, GatewayIntents,
    Guild, GuildId as SerenityGuildId, Interaction, Permissions, Ready, ResumedEvent, RoleId,
    UnavailableGuild, VoiceState,
};
use songbird::SerenityInit;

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
                let Some(gid) = comp.guild_id else {
                    return;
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
            _ => {}
        }
    }
}

impl<S: DataStore + 'static> MarinEventHandler<S> {
    async fn handle_command_interaction(&self, ctx: Context, command: CommandInteraction) {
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

        let (subcommand, args) = extract_command_options(&command.data.options);
        let input = SlashInput {
            guild_id: command.guild_id.map(|id| GuildId::from(id.get())),
            channel_id: ChannelId::from(command.channel_id.get()),
            user_id: UserId::from(command.user.id.get()),
            command_name: command.data.name.clone(),
            subcommand,
            args,
            access,
            voice_listeners,
            locale: self.app.default_locale(),
        };

        let reply = self.app.handle_slash(&input).await;
        let is_player = reply.is_player_message;
        let msg = reply_to_message(reply);

        if let Err(err) = command
            .create_response(&ctx.http, CreateInteractionResponse::Message(msg))
            .await
        {
            tracing::warn!(
                command = %command.data.name,
                error = %err,
                "failed to send interaction response"
            );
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

/// Connects to MongoDB if reachable, otherwise falls back cleanly to [`InMemoryStore`]
/// with a warning log so the bot remains functional during temporary database outages.
pub async fn build_discord_client(
    config: &AppConfig,
    metrics: Arc<BotMetrics>,
) -> anyhow::Result<(Client, Arc<MusicManager<SongbirdVoiceBackend>>)> {
    let songbird_manager = songbird::Songbird::serenity();
    let voice_backend = Arc::new(
        SongbirdVoiceBackend::new(
            Arc::clone(&songbird_manager),
            config.providers.ffmpeg_path.clone(),
        )
        .context("failed to initialize Songbird voice backend")?,
    );
    let music_manager = Arc::new(MusicManager::new(
        voice_backend,
        Arc::clone(&metrics),
        config.playback.clone(),
        ReconnectPolicy::default(),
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
            let handler = MarinEventHandler::new(app, config.discord.dev_guild_id);
            let client = Client::builder(config.discord.token.expose_secret(), intents)
                .event_handler(handler)
                .register_songbird_with(songbird_manager)
                .await
                .context("failed to construct Discord client")?;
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
            let handler = MarinEventHandler::new(app, config.discord.dev_guild_id);
            let client = Client::builder(config.discord.token.expose_secret(), intents)
                .event_handler(handler)
                .register_songbird_with(songbird_manager)
                .await
                .context("failed to construct Discord client")?;
            Ok((client, music_manager))
        }
    }
}
