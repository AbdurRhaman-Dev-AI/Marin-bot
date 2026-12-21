//! Slash command definitions, permission checks, cooldown enforcement, localization,
//! response builders, and testable command routing for MARIN BOT.

pub mod cooldown;
pub mod i18n;
pub mod permissions;
pub mod registry;
pub mod responses;
pub mod router;

pub use cooldown::CooldownManager;
pub use i18n::{translate, MessageKey};
pub use permissions::{
    check_bot_voice_permissions, check_member_permission, BotVoicePermissions, MemberAccess,
    PermissionAction,
};
pub use registry::all_slash_commands;
pub use responses::{
    build_embed, build_error_embed, CommandReply, MARIN_COLOR, MARIN_ERROR_COLOR,
    MARIN_SUCCESS_COLOR, MARIN_WARN_COLOR,
};
pub use router::{CommandContext, CommandDispatcher};
