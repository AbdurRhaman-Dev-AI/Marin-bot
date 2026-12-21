//! Shared identifiers, domain models, error types, secret wrappers, and security utilities
//! for MARIN BOT.

pub mod error;
pub mod ids;
pub mod models;
pub mod secret;
pub mod security;

pub use error::MarinError;
pub use ids::{ChannelId, GuildId, MessageId, PlaylistId, TrackId, UserId};
pub use models::{
    format_duration, AudioFilterPreset, Locale, PlaybackState, RepeatMode, Track, TrackSourceKind,
};
pub use secret::SecretString;
pub use security::{sanitize_display_text, validate_public_http_url, MAX_URL_LENGTH};
