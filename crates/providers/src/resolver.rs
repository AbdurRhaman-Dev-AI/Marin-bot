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
use crate::spotify::SpotifyMetadataProvider;
use crate::traits::{AudioSourceProvider, ImportProgress, MetadataProvider, PlaylistImportResult};
use crate::url_parser::{parse_user_query, ParsedQuery};
use crate::youtube::YouTubeMetadataProvider;

const DEFAULT_YOUTUBE_OEMBED_URL: &str = "https://www.youtube.com/oembed";
const DEFAULT_SPOTIFY_OEMBED_URL: &str = "https://open.spotify.com/oembed";
const MAX_PLAYLIST_CROSS_MATCH: usize = 40;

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
    spotify_oembed_endpoint: Option<String>,
    youtube: Option<Arc<YouTubeMetadataProvider>>,
    spotify: Option<Arc<SpotifyMetadataProvider>>,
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
        let spotify = match (
            cfg.spotify_client_id.clone(),
            cfg.spotify_client_secret.clone(),
        ) {
            (Some(id), Some(secret)) => Some(Arc::new(SpotifyMetadataProvider::new(
                http.clone(),
                id,
                secret,
            ))),
            _ => None,
        };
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
            spotify_oembed_endpoint: Some(DEFAULT_SPOTIFY_OEMBED_URL.to_owned()),
            youtube,
            spotify,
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

    #[must_use]
    pub fn with_spotify_oembed_endpoint(mut self, endpoint: Option<String>) -> Self {
        self.spotify_oembed_endpoint = endpoint;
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
            ParsedQuery::SpotifyTrack { track_id, url } => {
                self.resolve_spotify_track(&track_id, url.as_str(), requested_by)
                    .await
            }
            ParsedQuery::SpotifyPlaylist { playlist_id, url } => {
                self.resolve_spotify_collection(
                    true,
                    &playlist_id,
                    url.as_str(),
                    requested_by,
                    max_playlist_tracks,
                )
                .await
            }
            ParsedQuery::SpotifyAlbum { album_id, url } => {
                self.resolve_spotify_collection(
                    false,
                    &album_id,
                    url.as_str(),
                    requested_by,
                    max_playlist_tracks,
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

    async fn resolve_spotify_track(
        &self,
        track_id: &str,
        raw_url: &str,
        requested_by: UserId,
    ) -> Result<ResolvedQuery, MarinError> {
        let metadata = if let Some(ref sp) = self.spotify {
            sp.fetch_track(track_id, requested_by)
                .await
                .ok()
                .map(|t| (t.title, t.artist, t.thumbnail_url))
        } else {
            self.fetch_spotify_oembed(raw_url).await
        };

        if let Some((title, artist, thumb)) = metadata {
            if let Some(mut matched) = self
                .find_authorized_match(&title, &artist, requested_by)
                .await
            {
                if matched.thumbnail_url.is_none() {
                    matched.thumbnail_url = thumb;
                }
                return Ok(ResolvedQuery::SingleTrack(matched));
            }
            return Err(MarinError::AudioUnsupported(format!(
                "Found Spotify track **\"{title}\"**, but Spotify audio is DRM-protected and no authorized match was found on Audius/Jamendo.\n\n**What works right now:**\n• Paste a public **Spotify playlist** link (after adding `SPOTIFY_CLIENT_ID` & `SPOTIFY_CLIENT_SECRET` to `.env`)\n• Search by song/genre: `/play query: lofi`\n• Paste an Audius link (`https://audius.co/...`)"
            )));
        }

        Err(MarinError::AudioUnsupported(
            "Spotify audio is DRM-protected and cannot be streamed directly. Add `SPOTIFY_CLIENT_ID` and `SPOTIFY_CLIENT_SECRET` to `.env` for official Spotify metadata matching, or search with `/play query: <song name>`.".into(),
        ))
    }

    async fn resolve_spotify_collection(
        &self,
        is_playlist: bool,
        id: &str,
        raw_url: &str,
        requested_by: UserId,
        max_playlist_tracks: usize,
    ) -> Result<ResolvedQuery, MarinError> {
        let Some(sp) = self.spotify.as_ref() else {
            let label = if is_playlist { "playlist" } else { "album" };
            let name_hint = self
                .fetch_spotify_oembed(raw_url)
                .await
                .map(|(t, _, _)| format!(" **\"{t}\"**"))
                .unwrap_or_default();
            return Err(MarinError::AudioUnsupported(format!(
                "Detected Spotify {label}{name_hint}! To import the full track list automatically, add free Spotify Web API credentials to `.env`:\n\n1. Open **https://developer.spotify.com/dashboard** → **Create app**\n2. Copy the **Client ID** and **Client Secret**\n3. Set `SPOTIFY_CLIENT_ID=...` and `SPOTIFY_CLIENT_SECRET=...` in `.env` and restart MARIN BOT.\n\n*(Note: Spotify audio is DRM-protected, so MARIN BOT imports your playlist order through Spotify's official API and streams matching tracks from authorized sources like Audius/Jamendo.)*"
            )));
        };

        let mut result = if is_playlist {
            sp.import_playlist(id, requested_by, max_playlist_tracks)
                .await?
        } else {
            sp.import_album(id, requested_by, max_playlist_tracks)
                .await?
        };
        let total = result.tracks.len();
        let matched = self.cross_match_playlist(&mut result, requested_by).await;
        result.audio_playable_notice = Some(format!(
            "Matched `{matched}/{total}` track(s) through authorized audio providers (Spotify audio itself is DRM-protected; unmatched tracks remain metadata-only)."
        ));
        Ok(ResolvedQuery::Playlist(result))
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
        let matched = self.cross_match_playlist(&mut result, requested_by).await;
        if matched > 0 {
            result.audio_playable_notice = Some(format!(
                "Matched `{matched}` track(s) through authorized audio providers. Remaining unmatched tracks are metadata-only because direct YouTube audio extraction is not permitted."
            ));
        }
        Ok(ResolvedQuery::Playlist(result))
    }

    async fn cross_match_playlist(
        &self,
        result: &mut PlaylistImportResult,
        requested_by: UserId,
    ) -> usize {
        let mut matched = 0usize;
        for track in result.tracks.iter_mut().take(MAX_PLAYLIST_CROSS_MATCH) {
            if track.playable && !track.source_kind.is_metadata_only() {
                continue;
            }
            let fallback_thumb = track.thumbnail_url.clone();
            if let Some(mut best) = self
                .find_authorized_match(&track.title, &track.artist, requested_by)
                .await
            {
                if best.thumbnail_url.is_none() {
                    best.thumbnail_url = fallback_thumb;
                }
                *track = best;
                matched += 1;
            }
        }
        matched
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
        let body: OEmbedResponse = resp.json().await.ok()?;
        let title = body.title.trim().to_owned();
        if title.is_empty() {
            return None;
        }
        Some((title, body.author_name.unwrap_or_default()))
    }

    async fn fetch_spotify_oembed(
        &self,
        spotify_url: &str,
    ) -> Option<(String, String, Option<String>)> {
        let endpoint = self.spotify_oembed_endpoint.as_deref()?;
        let resp = self
            .http
            .get(endpoint)
            .query(&[("url", spotify_url)])
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body: OEmbedResponse = resp.json().await.ok()?;
        let title = body.title.trim().to_owned();
        if title.is_empty() {
            return None;
        }
        Some((
            title,
            body.author_name.unwrap_or_default(),
            body.thumbnail_url,
        ))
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
        let core = extract_core_query(title, artist);
        let artist_trimmed = artist.trim();
        let mut queries = vec![cleaned.clone()];
        if !artist_trimmed.is_empty() {
            queries.push(format!("{artist_trimmed} {cleaned}"));
        }
        if !core.is_empty() && !queries.contains(&core) {
            queries.push(core.clone());
        }

        let match_target = if core.is_empty() { &cleaned } else { &core };
        for query in queries {
            if let Ok(candidates) = self.search_tracks(&query, 5, requested_by).await {
                if let Some(track) = candidates.into_iter().find(|t| {
                    is_confident_title_match(&cleaned, &t.title, &t.artist)
                        || is_confident_title_match(match_target, &t.title, &t.artist)
                }) {
                    return Some(track);
                }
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
struct OEmbedResponse {
    title: String,
    author_name: Option<String>,
    thumbnail_url: Option<String>,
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

/// Extracts a concise `Artist Song` search query by removing parenthesized tags and trailing fluff.
fn extract_core_query(raw_title: &str, artist: &str) -> String {
    let mut base = String::with_capacity(raw_title.len());
    let mut depth = 0usize;
    for ch in raw_title.chars() {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => base.push(ch),
            _ => {}
        }
    }

    let before_pipe = base.split('|').next().unwrap_or(&base);
    let lower = before_pipe.to_ascii_lowercase();
    let mut cut_at = before_pipe.len();
    for marker in [
        "complete version",
        "full version",
        "tiktok viral",
        "viral version",
        "official video",
        "official audio",
        " - by ",
        " by ",
        " ft.",
        " feat.",
    ] {
        if let Some(pos) = lower.find(marker) {
            cut_at = cut_at.min(pos);
        }
    }

    let trimmed = before_pipe[..cut_at].trim().replace(" - ", " ");
    let mut tokens: Vec<&str> = trimmed.split_whitespace().take(5).collect();
    let primary_artist = artist.split(',').next().unwrap_or("").trim();
    if !primary_artist.is_empty()
        && !trimmed
            .to_ascii_lowercase()
            .contains(&primary_artist.to_ascii_lowercase())
    {
        let mut with_artist = vec![primary_artist];
        with_artist.extend(tokens.iter().copied());
        return with_artist.join(" ");
    }
    if tokens.len() > 4 {
        tokens.truncate(4);
    }
    tokens.join(" ")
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

    fn offline_hub() -> ProviderHub {
        let cfg = ProvidersConfig {
            youtube_api_key: None,
            spotify_client_id: None,
            spotify_client_secret: None,
            jamendo_client_id: None,
            audius_app_name: "marin-bot".into(),
            allowed_local_audio_dir: None,
            ffmpeg_path: "ffmpeg".into(),
        };
        ProviderHub::from_config(&cfg)
            .expect("hub")
            .with_oembed_endpoint(None)
            .with_spotify_oembed_endpoint(None)
    }

    #[tokio::test]
    async fn youtube_links_without_api_key_return_audio_unsupported_guidance() {
        let hub = offline_hub();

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

    #[tokio::test]
    async fn spotify_playlist_without_credentials_explains_setup() {
        let hub = offline_hub();
        let err = hub
            .resolve_play_query(
                "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
                UserId::from(1),
                50,
                None,
            )
            .await
            .expect_err("spotify playlist requires credentials");
        assert!(matches!(err, MarinError::AudioUnsupported(_)));
        assert!(err.user_message().contains("SPOTIFY_CLIENT_ID"));
        assert!(err.user_message().contains("SPOTIFY_CLIENT_SECRET"));
    }

    #[test]
    fn cleans_youtube_titles_extracts_core_and_checks_matches() {
        let cleaned =
            clean_search_title("Rick Astley - Never Gonna Give You Up (Official Video) [4K]");
        assert_eq!(cleaned, "Rick Astley - Never Gonna Give You Up");

        assert_eq!(
            extract_core_query(
                "Justin Bieber - Baby (Indian Vibes Remix) Complete Version Tiktok Viral - by Jayren",
                ""
            ),
            "Justin Bieber Baby"
        );
        assert_eq!(
            extract_core_query("Starboy", "The Weeknd, Daft Punk"),
            "The Weeknd Starboy"
        );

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
