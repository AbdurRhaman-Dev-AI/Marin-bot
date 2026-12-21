//! Slash command definitions, interactive player UI, voting, permission checks,
//! cooldown enforcement, localization, and unified `MarinApp` orchestration.

pub mod app_service;
pub mod cooldown;
pub mod i18n;
pub mod permissions;
pub mod player_ui;
pub mod registry;
pub mod responses;
pub mod router;
pub mod voting;

pub use app_service::{MarinApp, RichReply, SlashInput};
pub use cooldown::CooldownManager;
pub use i18n::{translate, MessageKey};
pub use permissions::{
    check_bot_voice_permissions, check_member_permission, BotVoicePermissions, MemberAccess,
    PermissionAction,
};
pub use player_ui::{
    build_now_playing_embed, build_player_components, build_playlist_import_embed,
    build_queue_components, build_queue_embed, PlayerButtonAction,
};
pub use registry::all_slash_commands;
pub use responses::{
    build_embed, build_error_embed, CommandReply, MARIN_COLOR, MARIN_ERROR_COLOR,
    MARIN_SUCCESS_COLOR, MARIN_WARN_COLOR,
};
pub use router::{CommandContext, CommandDispatcher};
pub use voting::{VoteKind, VoteManager, VoteOutcome};
