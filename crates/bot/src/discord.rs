use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use async_trait::async_trait;
use marin_audio::{ReconnectPolicy, SongbirdVoiceBackend};
use marin_commands::{all_slash_commands, build_error_embed, CommandContext, CommandDispatcher};
use marin_common::{GuildId, MarinError, UserId};
use marin_config::AppConfig;
use marin_monitoring::BotMetrics;
use marin_music::MusicManager;
use serenity::all::{
    Client, Command, Context, CreateInteractionResponse, CreateInteractionResponseMessage,
    EventHandler, GatewayIntents, Guild, GuildId as SerenityGuildId, Interaction, Permissions,
    Ready, ResumedEvent, UnavailableGuild,
};
use songbird::SerenityInit;

/// Serenity event handler bridging Discord Gateway events to MARIN BOT subsystems.
pub struct MarinEventHandler {
    metrics: Arc<BotMetrics>,
    dispatcher: Arc<CommandDispatcher>,
    dev_guild_id: Option<u64>,
}

impl MarinEventHandler {
    pub fn new(
        metrics: Arc<BotMetrics>,
        dispatcher: Arc<CommandDispatcher>,
        dev_guild_id: Option<u64>,
    ) -> Self {
        Self {
            metrics,
            dispatcher,
            dev_guild_id,
        }
    }
}

#[async_trait]
impl EventHandler for MarinEventHandler {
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

        self.metrics.set_ready(true);
    }

    async fn guild_create(&self, _ctx: Context, guild: Guild, is_new: Option<bool>) {
        self.metrics.inc_active_guilds();
        tracing::debug!(
            guild_id = guild.id.get(),
            is_new = ?is_new,
            "guild available"
        );
    }

    async fn guild_delete(
        &self,
        _ctx: Context,
        incomplete: UnavailableGuild,
        _full: Option<Guild>,
    ) {
        self.metrics.dec_active_guilds();
        tracing::debug!(
            guild_id = incomplete.id.get(),
            unavailable = incomplete.unavailable,
            "guild removed or unavailable"
        );
    }

    async fn resume(&self, _ctx: Context, _resumed: ResumedEvent) {
        self.metrics.record_reconnect_attempt();
        tracing::info!("Discord gateway session resumed");
    }

    async fn interaction_create(&self, ctx: Context, interaction: Interaction) {
        let Interaction::Command(command) = interaction else {
            return;
        };

        let is_admin = command
            .member
            .as_ref()
            .and_then(|member| member.permissions)
            .is_some_and(Permissions::administrator);

        let cmd_ctx = CommandContext {
            guild_id: command.guild_id.map(|id| GuildId::from(id.get())),
            user_id: UserId::from(command.user.id.get()),
            command_name: command.data.name.clone(),
            is_admin,
            locale: self.dispatcher.default_locale(),
        };

        let reply = self.dispatcher.dispatch(&cmd_ctx);
        let mut msg = CreateInteractionResponseMessage::new().ephemeral(reply.ephemeral);
        if let Some(content) = reply.content {
            msg = msg.content(content);
        }
        if let Some(embed) = reply.embed {
            msg = msg.embed(embed);
        }

        if let Err(err) = command
            .create_response(&ctx.http, CreateInteractionResponse::Message(msg))
            .await
        {
            tracing::warn!(
                command = %command.data.name,
                error = %err,
                "failed to send interaction response"
            );
            let fallback = CreateInteractionResponseMessage::new()
                .ephemeral(true)
                .embed(build_error_embed(&MarinError::Internal(
                    "interaction response failed".into(),
                )));
            let _ = command
                .create_response(&ctx.http, CreateInteractionResponse::Message(fallback))
                .await;
        }
    }
}

/// Builds the Serenity Discord client with Songbird voice support and minimal required intents.
pub async fn build_discord_client(
    config: &AppConfig,
    metrics: Arc<BotMetrics>,
) -> anyhow::Result<(Client, Arc<MusicManager<SongbirdVoiceBackend>>)> {
    let dispatcher = Arc::new(CommandDispatcher::new(
        Duration::from_secs(config.security.command_cooldown_secs),
        config.playback.default_locale,
        Arc::clone(&metrics),
    ));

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

    let intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    let handler = MarinEventHandler::new(metrics, dispatcher, config.discord.dev_guild_id);

    let client = Client::builder(config.discord.token.expose_secret(), intents)
        .event_handler(handler)
        .register_songbird_with(songbird_manager)
        .await
        .context("failed to construct Discord client")?;

    Ok((client, music_manager))
}
