use std::sync::Arc;
use std::time::Duration;

use marin_common::{GuildId, Locale, MarinError, UserId};
use marin_monitoring::BotMetrics;

use crate::cooldown::CooldownManager;
use crate::i18n::{translate, MessageKey};
use crate::responses::{build_embed, CommandReply, MARIN_SUCCESS_COLOR, MARIN_WARN_COLOR};

/// Lightweight command context detached from raw Serenity structs for clean unit testing.
#[derive(Debug, Clone)]
pub struct CommandContext {
    pub guild_id: Option<GuildId>,
    pub user_id: UserId,
    pub command_name: String,
    pub is_admin: bool,
    pub locale: Locale,
}

/// Dispatches slash commands with guild checks, cooldown enforcement, and safe error replies.
#[derive(Debug)]
pub struct CommandDispatcher {
    cooldowns: CooldownManager,
    default_locale: Locale,
    metrics: Arc<BotMetrics>,
}

impl CommandDispatcher {
    pub fn new(cooldown: Duration, default_locale: Locale, metrics: Arc<BotMetrics>) -> Self {
        Self {
            cooldowns: CooldownManager::new(cooldown),
            default_locale,
            metrics,
        }
    }

    pub fn default_locale(&self) -> Locale {
        self.default_locale
    }

    pub fn prune_cooldowns(&self) -> usize {
        self.cooldowns.prune_expired()
    }

    /// Dispatches a command context into a standardized [`CommandReply`].
    pub fn dispatch(&self, ctx: &CommandContext) -> CommandReply {
        self.metrics.record_command_invocation();

        let Some(guild_id) = ctx.guild_id else {
            return CommandReply::embed(
                build_embed(
                    "Server Only",
                    translate(ctx.locale, MessageKey::GuildOnly),
                    MARIN_WARN_COLOR,
                ),
                true,
            );
        };

        if let Err(err) = self
            .cooldowns
            .check_and_record(guild_id, ctx.user_id, &ctx.command_name)
        {
            return CommandReply::error(&err);
        }

        match ctx.command_name.as_str() {
            "ping" | "mping" => {
                let snap = self.metrics.snapshot();
                let desc = format!(
                    "{}\nUptime: `{}s` • Active servers: `{}`",
                    translate(ctx.locale, MessageKey::PingDescription),
                    snap.uptime_secs,
                    snap.active_guilds
                );
                CommandReply::embed(
                    build_embed(
                        translate(ctx.locale, MessageKey::PingTitle),
                        desc,
                        MARIN_SUCCESS_COLOR,
                    ),
                    true,
                )
            }
            "djrole" | "mdj" | "settings" | "msettings" if !ctx.is_admin => {
                CommandReply::error(&MarinError::Forbidden("administrator role required".into()))
            }
            _ => CommandReply::embed(
                build_embed(
                    format!("/{}", ctx.command_name),
                    translate(ctx.locale, MessageKey::NotImplementedYet),
                    MARIN_WARN_COLOR,
                ),
                true,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dispatcher(cooldown_secs: u64) -> CommandDispatcher {
        CommandDispatcher::new(
            Duration::from_secs(cooldown_secs),
            Locale::En,
            Arc::new(BotMetrics::new("0.1.0-test")),
        )
    }

    #[test]
    fn rejects_dm_invocation() {
        let dispatcher = test_dispatcher(0);
        let reply = dispatcher.dispatch(&CommandContext {
            guild_id: None,
            user_id: UserId::from(1),
            command_name: "ping".into(),
            is_admin: false,
            locale: Locale::En,
        });
        assert!(reply.ephemeral);
        assert!(reply.embed.is_some());
    }

    #[test]
    fn ping_and_cooldown_enforced() {
        let dispatcher = test_dispatcher(5);
        let ctx = CommandContext {
            guild_id: Some(GuildId::from(42)),
            user_id: UserId::from(7),
            command_name: "ping".into(),
            is_admin: false,
            locale: Locale::En,
        };

        let first = dispatcher.dispatch(&ctx);
        assert!(first.ephemeral);
        let second = dispatcher.dispatch(&ctx);
        assert!(second.ephemeral);
        let json = serde_json::to_value(second.embed.expect("embed")).expect("json");
        assert_eq!(json["title"], "Action Failed");
        assert!(json["description"].as_str().expect("desc").contains("wait"));
    }

    #[test]
    fn admin_command_blocks_non_admin_without_leaking_internals() {
        let dispatcher = test_dispatcher(0);
        let reply = dispatcher.dispatch(&CommandContext {
            guild_id: Some(GuildId::from(42)),
            user_id: UserId::from(7),
            command_name: "djrole".into(),
            is_admin: false,
            locale: Locale::En,
        });
        assert!(reply.ephemeral);
        let json = serde_json::to_value(reply.embed.expect("embed")).expect("json");
        assert_eq!(json["title"], "Action Failed");
    }
}
