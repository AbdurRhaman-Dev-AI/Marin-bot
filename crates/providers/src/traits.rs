use async_trait::async_trait;
use marin_common::{MarinError, Track, UserId};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

/// Bounded progress update emitted during multi-page playlist metadata imports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProgress {
    pub provider: String,
    pub imported: usize,
    pub unavailable: usize,
    pub total_estimated: Option<usize>,
    pub done: bool,
}

/// Information about a playlist entry that could not be imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnavailableTrack {
    pub position: usize,
    pub title: Option<String>,
    pub source_id: Option<String>,
    pub reason: String,
}

/// Result of importing a playlist's metadata from an authorized provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistImportResult {
    pub title: String,
    pub provider: String,
    pub source_url: String,
    pub tracks: Vec<Track>,
    pub unavailable_tracks: Vec<UnavailableTrack>,
    pub truncated_by_limit: bool,
    pub audio_playable_notice: Option<String>,
}

/// Provider supplying permitted track and playlist metadata (without audio extraction).
#[async_trait]
pub trait MetadataProvider: Send + Sync {
    fn name(&self) -> &'static str;

    async fn fetch_track_metadata(
        &self,
        item_id: &str,
        requested_by: UserId,
    ) -> Result<Track, MarinError>;

    async fn import_playlist(
        &self,
        playlist_id: &str,
        requested_by: UserId,
        max_tracks: usize,
        progress: Option<mpsc::Sender<ImportProgress>>,
    ) -> Result<PlaylistImportResult, MarinError>;
}

/// Authorized audio catalog provider supplying searchable, legally playable tracks
/// and genuine recommendations for autoplay.
#[async_trait]
pub trait AudioSourceProvider: Send + Sync {
    fn name(&self) -> &'static str;

    async fn search(
        &self,
        query: &str,
        limit: usize,
        requested_by: UserId,
    ) -> Result<Vec<Track>, MarinError>;

    async fn recommend(
        &self,
        seed_track: &Track,
        limit: usize,
        requested_by: UserId,
    ) -> Result<Vec<Track>, MarinError>;
}
