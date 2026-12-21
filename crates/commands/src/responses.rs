use marin_common::MarinError;
use serenity::builder::{CreateEmbed, CreateEmbedFooter};

pub const MARIN_COLOR: u32 = 0x0058_65F2;
pub const MARIN_SUCCESS_COLOR: u32 = 0x0057_F287;
pub const MARIN_WARN_COLOR: u32 = 0x00FE_E75C;
pub const MARIN_ERROR_COLOR: u32 = 0x00ED_4245;

/// Standardized command response payload before sending to Discord.
#[derive(Debug, Clone)]
pub struct CommandReply {
    pub content: Option<String>,
    pub embed: Option<CreateEmbed>,
    pub ephemeral: bool,
}

impl CommandReply {
    pub fn embed(embed: CreateEmbed, ephemeral: bool) -> Self {
        Self {
            content: None,
            embed: Some(embed),
            ephemeral,
        }
    }

    pub fn info(title: impl Into<String>, description: impl Into<String>, ephemeral: bool) -> Self {
        Self::embed(build_embed(title, description, MARIN_COLOR), ephemeral)
    }

    pub fn success(
        title: impl Into<String>,
        description: impl Into<String>,
        ephemeral: bool,
    ) -> Self {
        Self::embed(
            build_embed(title, description, MARIN_SUCCESS_COLOR),
            ephemeral,
        )
    }

    pub fn error(err: &MarinError) -> Self {
        Self::embed(build_error_embed(err), true)
    }
}

/// Builds a branded MARIN BOT Discord embed.
pub fn build_embed(
    title: impl Into<String>,
    description: impl Into<String>,
    color: u32,
) -> CreateEmbed {
    CreateEmbed::new()
        .title(title)
        .description(description)
        .color(color)
        .footer(CreateEmbedFooter::new("MARIN BOT"))
}

/// Builds an error embed using ONLY [`MarinError::user_message`], never internal error text.
pub fn build_error_embed(err: &MarinError) -> CreateEmbed {
    build_embed("Action Failed", err.user_message(), MARIN_ERROR_COLOR)
}
