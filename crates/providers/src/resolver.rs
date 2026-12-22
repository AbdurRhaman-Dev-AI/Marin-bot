use std::sync::Arc;

use marin_audio::build_streaming_http_client;
use marin_common::{MarinError, Track, UserId};
use marin_config::ProvidersConfig;
use tokio::sync::mpsc;

use crate::audius::{AudiusProvider, ResolvedAudiusUrl};
use crate::direct::DirectAudioProvider;
use crate::jamendo::JamendoProvider;
use crate::local::LocalAudioProvider;
use crate::traits::{AudioSourceProvider, ImportProgress, MetadataProvider, PlaylistImportResult};
use crate::url_parser::{parse_user_query, ParsedQuery};
use crate::youtube::YouTubeMetadataProvider;

/// Outcome of resolving a `/play` query across configured providers.
#[derive(Debug, Clone)]
pub enum ResolvedQuery {
    SingleTrack(Track),
    Playlist(PlaylistImportResult),
    SearchResults(Vec<Track>),
}

/// Unified façade coordinating metadata-only and authorized audio providers.
pub struct ProviderHub {
    youtube: Option<Arc<YouTubeMetadataProvider>>,
    audius: Arc<AudiusProvider>,
    direct: DirectAudioProvider,
    local: Option<LocalAudioProvider>,
    audio_providers: Vec<Arc<dyn AudioSourceProvider>>,
}

impl ProviderHub {
    pub fn from_config(cfg: &ProvidersConfig) -> Result<Self, MarinError> {
        let http = build_streaming_http_client()?;
        let youtube = cfg
            .youtube_api_key
            .clone()
            .map(|key| Arc::new(YouTubeMetadataProvider::new(http.clone(), key)));
        let direct = DirectAudioProvider::new(http.clone(), true);
        let local = cfg
            .allowed_local_audio_dir
            .clone()
            .map(LocalAudioProvider::new);

        let audius = Arc::new(AudiusProvider::new(
            http.clone(),
            cfg.audius_app_name.clone(),
        ));
        let mut audio_providers: Vec<Arc<dyn AudioSourceProvider>> = Vec::new();
        if let Some(client_id) = cfg.jamendo_client_id.clone() {
            audio_providers.push(Arc::new(JamendoProvider::new(http, client_id)));
        }
        audio_providers.push(Arc::clone(&audius) as Arc<dyn AudioSourceProvider>);

        Ok(Self {
            youtube,
            audius,
            direct,
            local,
            audio_providers,
        })
    }

    pub async fn resolve_play_query(
        &self,
        raw_query: &str,
        requested_by: UserId,
        max_playlist_tracks: usize,
        progress: Option<mpsc::Sender<ImportProgress>>,
    ) -> Result<ResolvedQuery, MarinError> {
        match parse_user_query(raw_query)? {
            ParsedQuery::YouTubeVideo { video_id, .. } => {
                let yt = self.youtube.as_ref().ok_or_else(|| {
                    MarinError::AudioUnsupported(
                        "YouTube audio playback is not permitted. Try searching by song name instead (for example `/mplay query: <song name>`) or paste a direct audio file URL (.mp3, .ogg, .wav, .flac).".into(),
                    )
                })?;
                let track = yt.fetch_track_metadata(&video_id, requested_by).await?;
                Ok(ResolvedQuery::SingleTrack(track))
            }
            ParsedQuery::YouTubePlaylist { playlist_id, .. } => {
                let Some(yt) = self.youtube.as_ref() else {
                    if playlist_id.starts_with("RD") {
                        return Err(MarinError::AudioUnsupported(
                            "YouTube does not permit direct audio streaming, and personalized `RD...` Mix playlists are not exposed by the official YouTube Data API.\n\n**How to play full playlists automatically right now:**\n• Paste an **Audius playlist link** (`https://audius.co/.../playlist/...`)\n• Build a saved playlist with `/mplaylist create` + `/mplaylist add` + `/mplaylist play`\n• Or queue songs with `/play <song name>`\n\n*(For public `PL...` YouTube playlist metadata import + authorized auto-matching, add a free `YOUTUBE_API_KEY` to `.env`.)*".into(),
                        ));
                    }
                    return Err(MarinError::AudioUnsupported(
                        "YouTube audio extraction is not permitted, and `YOUTUBE_API_KEY` is not configured for public YouTube playlist metadata import.\n\n**Working playlist options:**\n• Paste an **Audius playlist link** (`https://audius.co/.../playlist/...`)\n• Use `/mplaylist create` + `/mplaylist add` + `/mplaylist play`\n• Or search by song name with `/play <song name>`".into(),
                    ));
                };
                if playlist_id.starts_with("RD") {
                    return Err(MarinError::AudioUnsupported(
                        "YouTube's auto-generated `RD...` Mix playlists are personalized and not exposed by the official YouTube Data API. Share a public `PL...` YouTube playlist URL, an Audius playlist link (`https://audius.co/.../playlist/...`), or use `/mplaylist`.".into(),
                    ));
                }
                let mut result = yt
                    .import_playlist(&playlist_id, requested_by, max_playlist_tracks, progress)
                    .await?;
                // Bounded cross-match of metadata-only tracks against authorized audio providers.
                let mut matched = 0usize;
                for track in result.tracks.iter_mut().take(25) {
                    if track.playable && !track.source_kind.is_metadata_only() {
                        continue;
                    }
                    let q = format!("{} {}", track.title, track.artist);
                    if let Ok(found) = self.search_tracks(&q, 1, requested_by).await {
                        if let Some(best) = found.into_iter().next() {
                            *track = best;
                            matched += 1;
                        }
                    }
                }
                if matched > 0 {
                    result.audio_playable_notice = Some(format!(
                        "Matched `{matched}` track(s) through authorized audio providers. Remaining unmatched tracks are metadata-only because direct YouTube audio extraction is not permitted."
                    ));
                }
                Ok(ResolvedQuery::Playlist(result))
            }
            ParsedQuery::AudiusUrl { url } => {
                match self
                    .audius
                    .resolve_url(url.as_str(), requested_by, max_playlist_tracks)
                    .await?
                {
                    ResolvedAudiusUrl::SingleTrack(track) => Ok(ResolvedQuery::SingleTrack(track)),
                    ResolvedAudiusUrl::Playlist(result) => Ok(ResolvedQuery::Playlist(result)),
                }
            }
            ParsedQuery::DirectAudioUrl { url } => {
                let track = self.direct.resolve_url(&url, requested_by).await?;
                Ok(ResolvedQuery::SingleTrack(track))
            }
            ParsedQuery::LocalAudioPath { relative_path } => {
                let local = self.local.as_ref().ok_or_else(|| {
                    MarinError::Config("ALLOWED_LOCAL_AUDIO_DIR is not configured".into())
                })?;
                let track = local.resolve_relative(&relative_path, requested_by)?;
                Ok(ResolvedQuery::SingleTrack(track))
            }
            ParsedQuery::SearchQuery(query) => {
                let results = self.search_tracks(&query, 5, requested_by).await?;
                Ok(ResolvedQuery::SearchResults(results))
            }
        }
    }

    pub async fn search_tracks(
        &self,
        query: &str,
        limit: usize,
        requested_by: UserId,
    ) -> Result<Vec<Track>, MarinError> {
        let mut last_err = None;
        for provider in &self.audio_providers {
            match provider.search(query, limit, requested_by).await {
                Ok(tracks) if !tracks.is_empty() => return Ok(tracks),
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(provider = provider.name(), error = %err, "search provider failed");
                    last_err = Some(err);
                }
            }
        }
        if let Some(err) = last_err {
            Err(err)
        } else {
            Ok(Vec::new())
        }
    }

    /// Requests genuine autoplay recommendations from authorized audio providers.
    pub async fn recommend_for_autoplay(
        &self,
        seed_track: &Track,
        limit: usize,
        requested_by: UserId,
    ) -> Vec<Track> {
        for provider in &self.audio_providers {
            if let Ok(tracks) = provider.recommend(seed_track, limit, requested_by).await {
                if !tracks.is_empty() {
                    return tracks;
                }
            }
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn youtube_links_without_api_key_return_audio_unsupported_guidance() {
        let cfg = ProvidersConfig {
            youtube_api_key: None,
            jamendo_client_id: None,
            audius_app_name: "marin-bot".into(),
            allowed_local_audio_dir: None,
            ffmpeg_path: "ffmpeg".into(),
        };
        let hub = ProviderHub::from_config(&cfg).expect("hub");

        let video_err = hub
            .resolve_play_query(
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
                UserId::from(1),
                50,
                None,
            )
            .await
            .expect_err("video should fail without api key");
        assert!(matches!(video_err, MarinError::AudioUnsupported(_)));
        assert!(video_err.user_message().contains("YouTube audio playback"));
        assert!(!video_err
            .user_message()
            .contains("unexpected internal error"));

        let pl_err = hub
            .resolve_play_query(
                "https://www.youtube.com/playlist?list=PL12345_abc",
                UserId::from(1),
                50,
                None,
            )
            .await
            .expect_err("playlist should fail without api key");
        assert!(matches!(pl_err, MarinError::AudioUnsupported(_)));
        assert!(pl_err.user_message().contains("YOUTUBE_API_KEY"));
        assert!(!pl_err.user_message().contains("unexpected internal error"));
    }
}
