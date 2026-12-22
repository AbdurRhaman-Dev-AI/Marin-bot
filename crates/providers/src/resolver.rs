use std::sync::Arc;

use marin_audio::build_api_http_client;
use marin_common::{MarinError, Track, UserId};
use marin_config::ProvidersConfig;
use reqwest::Client;
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::audius::{AudiusProvider, ResolvedAudiusUrl};
use crate::direct::DirectAudioProvider;
use crate::jamendo::JamendoProvider;
use crate::local::LocalAudioProvider;
use crate::traits::{AudioSourceProvider, ImportProgress, MetadataProvider, PlaylistImportResult};
use crate::url_parser::{parse_user_query, ParsedQuery};
use crate::youtube::YouTubeMetadataProvider;

const DEFAULT_YOUTUBE_OEMBED_URL: &str = "https://www.youtube.com/oembed";

/// Outcome of resolving a `/play` query across configured providers.
#[derive(Debug, Clone)]
pub enum ResolvedQuery {
    SingleTrack(Track),
    Playlist(PlaylistImportResult),
    SearchResults(Vec<Track>),
}

/// Unified façade coordinating metadata-only and authorized audio providers.
pub struct ProviderHub {
    http: Client,
    oembed_endpoint: Option<String>,
    youtube: Option<Arc<YouTubeMetadataProvider>>,
    audius: Arc<AudiusProvider>,
    direct: DirectAudioProvider,
    local: Option<LocalAudioProvider>,
    audio_providers: Vec<Arc<dyn AudioSourceProvider>>,
}

impl ProviderHub {
    pub fn from_config(cfg: &ProvidersConfig) -> Result<Self, MarinError> {
        let http = build_api_http_client()?;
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
            audio_providers.push(Arc::new(JamendoProvider::new(http.clone(), client_id)));
        }
        audio_providers.push(Arc::clone(&audius) as Arc<dyn AudioSourceProvider>);

        Ok(Self {
            http,
            oembed_endpoint: Some(DEFAULT_YOUTUBE_OEMBED_URL.to_owned()),
            youtube,
            audius,
            direct,
            local,
            audio_providers,
        })
    }

    #[must_use]
    pub fn with_oembed_endpoint(mut self, endpoint: Option<String>) -> Self {
        self.oembed_endpoint = endpoint;
        self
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
                self.resolve_youtube_video(&video_id, requested_by).await
            }
            ParsedQuery::YouTubePlaylist { playlist_id, .. } => {
                self.resolve_youtube_playlist(
                    &playlist_id,
                    requested_by,
                    max_playlist_tracks,
                    progress,
                )
                .await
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

    async fn resolve_youtube_video(
        &self,
        video_id: &str,
        requested_by: UserId,
    ) -> Result<ResolvedQuery, MarinError> {
        let metadata = if let Some(ref yt) = self.youtube {
            yt.fetch_track_metadata(video_id, requested_by)
                .await
                .ok()
                .map(|t| (t.title, t.artist))
        } else {
            self.fetch_youtube_oembed(video_id).await
        };

        if let Some((title, artist)) = metadata {
            if let Some(matched) = self
                .find_authorized_match(&title, &artist, requested_by)
                .await
            {
                return Ok(ResolvedQuery::SingleTrack(matched));
            }
            return Err(MarinError::AudioUnsupported(format!(
                "Found YouTube video **\"{title}\"**, but direct YouTube audio extraction is not permitted and no authorized match was found on Audius/Jamendo.\n\n**What works right now:**\n• Search by song/genre: `/play query: lofi`\n• Paste an Audius track or playlist link (`https://audius.co/...`)\n• Paste a direct audio file link (`.mp3`, `.ogg`, `.wav`, `.flac`)"
            )));
        }

        Err(MarinError::AudioUnsupported(
            "YouTube audio playback is not permitted. Try searching by song name instead (for example `/play query: lofi`), paste an Audius link (`https://audius.co/...`), or paste a direct audio file URL (.mp3, .ogg, .wav, .flac).".into(),
        ))
    }

    async fn resolve_youtube_playlist(
        &self,
        playlist_id: &str,
        requested_by: UserId,
        max_playlist_tracks: usize,
        progress: Option<mpsc::Sender<ImportProgress>>,
    ) -> Result<ResolvedQuery, MarinError> {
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
            .import_playlist(playlist_id, requested_by, max_playlist_tracks, progress)
            .await?;
        let mut matched = 0usize;
        for track in result.tracks.iter_mut().take(25) {
            if track.playable && !track.source_kind.is_metadata_only() {
                continue;
            }
            if let Some(best) = self
                .find_authorized_match(&track.title, &track.artist, requested_by)
                .await
            {
                *track = best;
                matched += 1;
            }
        }
        if matched > 0 {
            result.audio_playable_notice = Some(format!(
                "Matched `{matched}` track(s) through authorized audio providers. Remaining unmatched tracks are metadata-only because direct YouTube audio extraction is not permitted."
            ));
        }
        Ok(ResolvedQuery::Playlist(result))
    }

    async fn fetch_youtube_oembed(&self, video_id: &str) -> Option<(String, String)> {
        let endpoint = self.oembed_endpoint.as_deref()?;
        let watch_url = format!("https://www.youtube.com/watch?v={video_id}");
        let resp = self
            .http
            .get(endpoint)
            .query(&[("url", watch_url.as_str()), ("format", "json")])
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body: YouTubeOEmbedResponse = resp.json().await.ok()?;
        let title = body.title.trim().to_owned();
        if title.is_empty() {
            return None;
        }
        Some((title, body.author_name.unwrap_or_default()))
    }

    async fn find_authorized_match(
        &self,
        title: &str,
        artist: &str,
        requested_by: UserId,
    ) -> Option<Track> {
        let cleaned = clean_search_title(title);
        if cleaned.is_empty() {
            return None;
        }
        if let Ok(candidates) = self.search_tracks(&cleaned, 5, requested_by).await {
            if let Some(track) = candidates
                .into_iter()
                .find(|t| is_confident_title_match(&cleaned, &t.title, &t.artist))
            {
                return Some(track);
            }
        }
        let artist_trimmed = artist.trim();
        if !artist_trimmed.is_empty() {
            let combined = format!("{cleaned} {artist_trimmed}");
            if let Ok(candidates) = self.search_tracks(&combined, 5, requested_by).await {
                return candidates
                    .into_iter()
                    .find(|t| is_confident_title_match(&cleaned, &t.title, &t.artist));
            }
        }
        None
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

#[derive(Debug, Deserialize)]
struct YouTubeOEmbedResponse {
    title: String,
    author_name: Option<String>,
}

const TITLE_NOISE_PHRASES: [&str; 12] = [
    "official music video",
    "official video",
    "official audio",
    "official lyric video",
    "lyric video",
    "lyrics",
    "4k remaster",
    "remastered",
    "hd",
    "4k",
    "official",
    "mv",
];

fn clean_search_title(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth_paren = 0usize;
    let mut depth_bracket = 0usize;
    let mut buf = String::new();

    for ch in raw.chars() {
        match ch {
            '(' => {
                if depth_paren == 0 && depth_bracket == 0 {
                    buf.clear();
                }
                depth_paren += 1;
            }
            ')' if depth_paren > 0 => {
                depth_paren -= 1;
                if depth_paren == 0 && depth_bracket == 0 && !is_noise_tag(&buf) {
                    out.push(' ');
                    out.push_str(buf.trim());
                    out.push(' ');
                }
            }
            '[' => {
                if depth_paren == 0 && depth_bracket == 0 {
                    buf.clear();
                }
                depth_bracket += 1;
            }
            ']' if depth_bracket > 0 => {
                depth_bracket -= 1;
                if depth_paren == 0 && depth_bracket == 0 && !is_noise_tag(&buf) {
                    out.push(' ');
                    out.push_str(buf.trim());
                    out.push(' ');
                }
            }
            _ => {
                if depth_paren > 0 || depth_bracket > 0 {
                    buf.push(ch);
                } else {
                    out.push(ch);
                }
            }
        }
    }

    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_noise_tag(tag: &str) -> bool {
    let lower = tag.trim().to_ascii_lowercase();
    TITLE_NOISE_PHRASES.iter().any(|p| lower.contains(p))
}

fn significant_tokens(text: &str) -> Vec<String> {
    const STOP_WORDS: [&str; 11] = [
        "the", "and", "feat", "official", "video", "audio", "music", "song", "full", "remix",
        "version",
    ];
    let mut tokens = Vec::new();
    for raw in text.split(|c: char| !c.is_alphanumeric()) {
        let lower = raw.to_ascii_lowercase();
        if lower.len() < 3 || STOP_WORDS.contains(&lower.as_str()) {
            continue;
        }
        if !tokens.contains(&lower) {
            tokens.push(lower);
        }
    }
    tokens
}

fn is_confident_title_match(
    expected_title: &str,
    candidate_title: &str,
    candidate_artist: &str,
) -> bool {
    let expected = significant_tokens(expected_title);
    if expected.is_empty() {
        return false;
    }
    let hay = format!("{candidate_title} {candidate_artist}").to_ascii_lowercase();
    let matched = expected
        .iter()
        .filter(|tok| hay.contains(tok.as_str()))
        .count();
    if expected.len() == 1 {
        return matched == 1;
    }
    let required = expected.len().div_ceil(2).max(2);
    matched >= required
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
        let hub = ProviderHub::from_config(&cfg)
            .expect("hub")
            .with_oembed_endpoint(None);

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

    #[test]
    fn cleans_youtube_titles_and_checks_confident_matches() {
        let cleaned =
            clean_search_title("Rick Astley - Never Gonna Give You Up (Official Video) [4K]");
        assert_eq!(cleaned, "Rick Astley - Never Gonna Give You Up");

        assert!(is_confident_title_match(
            &cleaned,
            "Never Gonna Give You Up",
            "Rick Astley"
        ));
        assert!(!is_confident_title_match(
            &cleaned,
            "Random Lofi Study Beat",
            "Chill DJ"
        ));
        assert!(is_confident_title_match(
            "Midnight",
            "Midnight Dreams",
            "Synth"
        ));
        assert!(!is_confident_title_match("Midnight", "Sunrise", "Acoustic"));
    }
}
