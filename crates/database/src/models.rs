use chrono::{DateTime, Utc};
use marin_common::{AudioFilterPreset, Locale, Track, TrackId, TrackSourceKind, UserId};
use serde::{Deserialize, Serialize};

/// Persistent per-guild music configuration. Never stores tokens or credentials.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GuildSettingsDoc {
    pub guild_id: u64,
    pub dj_role_id: Option<u64>,
    pub default_volume: u8,
    pub vote_skip_ratio: f32,
    pub twenty_four_seven: bool,
    pub autoplay: bool,
    pub locale: Locale,
    pub filter_preset: AudioFilterPreset,
    pub updated_at: DateTime<Utc>,
}

impl GuildSettingsDoc {
    pub fn defaults(guild_id: u64, default_volume: u8, locale: Locale) -> Self {
        Self {
            guild_id,
            dj_role_id: None,
            default_volume: default_volume.min(200),
            vote_skip_ratio: 0.5,
            twenty_four_seven: false,
            autoplay: false,
            locale,
            filter_preset: AudioFilterPreset::Off,
            updated_at: Utc::now(),
        }
    }
}

/// Persistent per-user preferences including privacy opt-out for playback history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserPreferencesDoc {
    pub user_id: u64,
    pub locale: Locale,
    pub history_opt_out: bool,
    pub updated_at: DateTime<Utc>,
}

impl UserPreferencesDoc {
    pub fn defaults(user_id: u64, locale: Locale) -> Self {
        Self {
            user_id,
            locale,
            history_opt_out: false,
            updated_at: Utc::now(),
        }
    }
}

/// Track metadata persisted inside a saved playlist document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTrackDoc {
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub source_url: String,
    pub stream_url: Option<String>,
    pub source_kind: TrackSourceKind,
    pub playable: bool,
}

impl From<&Track> for SavedTrackDoc {
    fn from(track: &Track) -> Self {
        Self {
            title: track.title.clone(),
            artist: track.artist.clone(),
            duration_ms: track.duration_ms,
            thumbnail_url: track.thumbnail_url.clone(),
            source_url: track.source_url.clone(),
            stream_url: track.stream_url.clone(),
            source_kind: track.source_kind,
            playable: track.playable,
        }
    }
}

impl SavedTrackDoc {
    pub fn to_track(&self, requested_by: UserId) -> Track {
        Track {
            id: TrackId::new(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            duration_ms: self.duration_ms,
            thumbnail_url: self.thumbnail_url.clone(),
            source_url: self.source_url.clone(),
            stream_url: self.stream_url.clone(),
            source_kind: self.source_kind,
            playable: self.playable,
            unavailability_reason: if self.playable {
                None
            } else {
                Some("metadata only".to_owned())
            },
            requested_by,
            added_at: Utc::now(),
        }
    }
}

/// Persistent personal or server-shared playlist document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPlaylistDoc {
    pub id: String,
    pub name: String,
    pub name_lower: String,
    pub description: Option<String>,
    pub owner_id: u64,
    pub guild_id: Option<u64>,
    pub is_server_playlist: bool,
    pub is_private: bool,
    pub tracks: Vec<SavedTrackDoc>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Persistent playback history entry (respects user opt-out and retention policies).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackHistoryDoc {
    pub guild_id: u64,
    pub user_id: u64,
    pub title: String,
    pub artist: String,
    pub source_url: String,
    pub duration_ms: Option<u64>,
    pub played_at: DateTime<Utc>,
}

/// Aggregated play count for a single track inside a guild.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackStatEntry {
    pub source_url: String,
    pub title: String,
    pub artist: String,
    pub play_count: u64,
}

/// Aggregated server playback statistics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuildStatsSummary {
    pub guild_id: u64,
    pub total_plays: u64,
    pub top_tracks: Vec<TrackStatEntry>,
}

/// Record of an applied database schema migration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaMigrationDoc {
    pub version: u32,
    pub name: String,
    pub applied_at: DateTime<Utc>,
}
