use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::error::MarinError;
use crate::ids::{TrackId, UserId};

/// Supported localization codes. Prepared for English (default) and Bengali.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Locale {
    #[default]
    En,
    Bn,
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::En => f.write_str("en"),
            Self::Bn => f.write_str("bn"),
        }
    }
}

impl FromStr for Locale {
    type Err = MarinError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "en-gb" | "english" => Ok(Self::En),
            "bn" | "bn-bd" | "bn-in" | "bengali" | "bangla" => Ok(Self::Bn),
            other => Err(MarinError::Config(format!("unsupported locale: {other}"))),
        }
    }
}

/// Queue repeat behavior for a guild playback session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    Track,
    Queue,
}

impl RepeatMode {
    /// Cycles `Off -> Track -> Queue -> Off`.
    #[must_use]
    pub const fn cycle(self) -> Self {
        match self {
            Self::Off => Self::Track,
            Self::Track => Self::Queue,
            Self::Queue => Self::Off,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Track => "Repeat Track",
            Self::Queue => "Repeat Queue",
        }
    }
}

impl fmt::Display for RepeatMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Current state of a guild's playback engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackState {
    #[default]
    Idle,
    Loading,
    Playing,
    Paused,
    Stopped,
}

/// Optional audio filter presets applied only when explicitly enabled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioFilterPreset {
    #[default]
    Off,
    BassBoost,
    TrebleBoost,
    Nightcore,
    Slowed,
    Normalize,
}

impl fmt::Display for AudioFilterPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Off => "Off",
            Self::BassBoost => "Bass Boost",
            Self::TrebleBoost => "Treble Boost",
            Self::Nightcore => "Nightcore",
            Self::Slowed => "Slowed",
            Self::Normalize => "Volume Normalize",
        };
        f.write_str(label)
    }
}

/// Source classification for a track, cleanly separating metadata-only imports
/// from authorized playable audio sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackSourceKind {
    DirectUrl,
    DiscordAttachment,
    LocalFile,
    Audius,
    Jamendo,
    YouTubeMetadataOnly,
    SpotifyMetadataOnly,
}

impl TrackSourceKind {
    pub const fn is_metadata_only(self) -> bool {
        matches!(self, Self::YouTubeMetadataOnly | Self::SpotifyMetadataOnly)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::DirectUrl => "Direct Audio URL",
            Self::DiscordAttachment => "Discord Attachment",
            Self::LocalFile => "Local Audio",
            Self::Audius => "Audius",
            Self::Jamendo => "Jamendo",
            Self::YouTubeMetadataOnly => "YouTube (Metadata Only)",
            Self::SpotifyMetadataOnly => "Spotify (Metadata Only)",
        }
    }
}

/// Canonical track representation shared across queues, providers, playlists, and UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub source_url: String,
    pub stream_url: Option<String>,
    pub source_kind: TrackSourceKind,
    pub playable: bool,
    pub unavailability_reason: Option<String>,
    pub requested_by: UserId,
    pub added_at: DateTime<Utc>,
}

/// Formats a millisecond duration into `M:SS` or `H:MM:SS`.
pub fn format_duration(ms: u64) -> String {
    let total_secs = ms / 1_000;
    let hours = total_secs / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;

    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_parsing() {
        assert_eq!("en".parse::<Locale>().expect("en"), Locale::En);
        assert_eq!("EN-US".parse::<Locale>().expect("EN-US"), Locale::En);
        assert_eq!("bn".parse::<Locale>().expect("bn"), Locale::Bn);
        assert_eq!("bangla".parse::<Locale>().expect("bangla"), Locale::Bn);
        assert!("xx".parse::<Locale>().is_err());
    }

    #[test]
    fn repeat_mode_cycles() {
        assert_eq!(RepeatMode::Off.cycle(), RepeatMode::Track);
        assert_eq!(RepeatMode::Track.cycle(), RepeatMode::Queue);
        assert_eq!(RepeatMode::Queue.cycle(), RepeatMode::Off);
    }

    #[test]
    fn duration_formatting() {
        assert_eq!(format_duration(0), "0:00");
        assert_eq!(format_duration(5_400), "0:05");
        assert_eq!(format_duration(225_000), "3:45");
        assert_eq!(format_duration(3_729_000), "1:02:09");
    }

    #[test]
    fn track_source_kind_metadata_check() {
        assert!(TrackSourceKind::YouTubeMetadataOnly.is_metadata_only());
        assert!(!TrackSourceKind::DirectUrl.is_metadata_only());
        assert!(!TrackSourceKind::LocalFile.is_metadata_only());
        assert!(!TrackSourceKind::Audius.is_metadata_only());
        assert!(!TrackSourceKind::Jamendo.is_metadata_only());
    }
}
