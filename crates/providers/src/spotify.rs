//! Official Spotify Web API metadata provider (OAuth2 Client Credentials flow).
//!
//! Strictly retrieves permitted track, playlist, and album metadata without
//! extracting DRM-protected Spotify audio. Callers cross-match imported entries
//! against authorized playable audio sources such as Audius or Jamendo.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use marin_common::{
    sanitize_display_text, MarinError, SecretString, Track, TrackId, TrackSourceKind, UserId,
};
use reqwest::Client;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::traits::{PlaylistImportResult, UnavailableTrack};

const DEFAULT_ACCOUNTS_BASE: &str = "https://accounts.spotify.com";
const DEFAULT_API_BASE: &str = "https://api.spotify.com/v1";
const TOKEN_REFRESH_MARGIN: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
struct CachedSpotifyToken {
    access_token: String,
    expires_at: Instant,
}

/// Official Spotify Web API client for metadata-only track, playlist, and album imports.
#[derive(Debug, Clone)]
pub struct SpotifyMetadataProvider {
    http_client: Client,
    client_id: SecretString,
    client_secret: SecretString,
    accounts_base_url: String,
    api_base_url: String,
    cached_token: Arc<Mutex<Option<CachedSpotifyToken>>>,
}

impl SpotifyMetadataProvider {
    pub fn new(http_client: Client, client_id: SecretString, client_secret: SecretString) -> Self {
        Self::with_base_urls(
            http_client,
            client_id,
            client_secret,
            DEFAULT_ACCOUNTS_BASE,
            DEFAULT_API_BASE,
        )
    }

    pub fn with_base_urls(
        http_client: Client,
        client_id: SecretString,
        client_secret: SecretString,
        accounts_base_url: impl Into<String>,
        api_base_url: impl Into<String>,
    ) -> Self {
        Self {
            http_client,
            client_id,
            client_secret,
            accounts_base_url: accounts_base_url.into().trim_end_matches('/').to_owned(),
            api_base_url: api_base_url.into().trim_end_matches('/').to_owned(),
            cached_token: Arc::new(Mutex::new(None)),
        }
    }

    async fn bearer_token(&self) -> Result<String, MarinError> {
        let mut guard = self.cached_token.lock().await;
        if let Some(ref cached) = *guard {
            if Instant::now() < cached.expires_at {
                return Ok(cached.access_token.clone());
            }
        }

        let token_url = format!("{}/api/token", self.accounts_base_url);
        let resp = self
            .http_client
            .post(&token_url)
            .basic_auth(
                self.client_id.expose_secret(),
                Some(self.client_secret.expose_secret()),
            )
            .form(&[("grant_type", "client_credentials")])
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "spotify".into(),
                reason: err.to_string(),
            })?;

        if !resp.status().is_success() {
            return Err(MarinError::ProviderUnavailable {
                provider: "spotify".into(),
                reason: format!("Spotify auth failed with HTTP {}", resp.status().as_u16()),
            });
        }

        let body: SpotifyTokenResponse =
            resp.json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "spotify".into(),
                    reason: err.to_string(),
                })?;

        let ttl = Duration::from_secs(body.expires_in)
            .saturating_sub(TOKEN_REFRESH_MARGIN)
            .max(Duration::from_secs(10));
        *guard = Some(CachedSpotifyToken {
            access_token: body.access_token.clone(),
            expires_at: Instant::now() + ttl,
        });
        Ok(body.access_token)
    }

    /// Fetches metadata for a single public Spotify track.
    pub async fn fetch_track(
        &self,
        track_id: &str,
        requested_by: UserId,
    ) -> Result<Track, MarinError> {
        let token = self.bearer_token().await?;
        let url = format!("{}/tracks/{track_id}", self.api_base_url);
        let resp = self
            .http_client
            .get(&url)
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "spotify".into(),
                reason: err.to_string(),
            })?;

        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(MarinError::NotFound(
                "Spotify track was not found or is unavailable.".into(),
            ));
        }
        if !resp.status().is_success() {
            return Err(MarinError::ProviderUnavailable {
                provider: "spotify".into(),
                reason: format!(
                    "Spotify track lookup returned HTTP {}",
                    resp.status().as_u16()
                ),
            });
        }

        let item: SpotifyTrack =
            resp.json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "spotify".into(),
                    reason: err.to_string(),
                })?;
        Ok(map_spotify_track(item, None, requested_by))
    }

    /// Imports ordered metadata from a public Spotify playlist, following pagination up to `max_tracks`.
    pub async fn import_playlist(
        &self,
        playlist_id: &str,
        requested_by: UserId,
        max_tracks: usize,
    ) -> Result<PlaylistImportResult, MarinError> {
        let token = self.bearer_token().await?;
        let initial_url = format!("{}/playlists/{playlist_id}", self.api_base_url);
        let resp = self
            .http_client
            .get(&initial_url)
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "spotify".into(),
                reason: err.to_string(),
            })?;

        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(MarinError::AudioUnsupported(
                "Spotify returned 404 for this playlist. Note that Spotify's official API blocks private playlists and Spotify-owned algorithmic mixes (like Daily Mix / Today's Top Hits). Copy the tracks into your own public Spotify playlist and paste that link!".into(),
            ));
        }
        if !resp.status().is_success() {
            return Err(MarinError::ProviderUnavailable {
                provider: "spotify".into(),
                reason: format!(
                    "Spotify playlist lookup returned HTTP {}",
                    resp.status().as_u16()
                ),
            });
        }

        let playlist: SpotifyPlaylistResponse =
            resp.json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "spotify".into(),
                    reason: err.to_string(),
                })?;

        let playlist_title = sanitize_display_text(&playlist.name, 160);
        let source_url = format!("https://open.spotify.com/playlist/{playlist_id}");
        let (tracks, unavailable_tracks, truncated_by_limit) = self
            .collect_playlist_pages(playlist.tracks, &token, requested_by, max_tracks)
            .await?;

        Ok(PlaylistImportResult {
            title: if playlist_title.is_empty() {
                "Spotify Playlist".to_owned()
            } else {
                playlist_title
            },
            provider: "spotify".to_owned(),
            source_url,
            tracks,
            unavailable_tracks,
            truncated_by_limit,
            audio_playable_notice: Some(
                "Spotify audio is DRM-protected; MARIN BOT imports metadata through Spotify's official API and matches playable tracks via authorized sources."
                    .to_owned(),
            ),
        })
    }

    async fn collect_playlist_pages(
        &self,
        mut page: SpotifyPage<SpotifyPlaylistItem>,
        token: &str,
        requested_by: UserId,
        max_tracks: usize,
    ) -> Result<(Vec<Track>, Vec<UnavailableTrack>, bool), MarinError> {
        let mut tracks = Vec::new();
        let mut unavailable_tracks = Vec::new();
        let mut truncated_by_limit = false;
        let mut position = 0usize;

        loop {
            for entry in page.items {
                position += 1;
                if tracks.len() >= max_tracks {
                    truncated_by_limit = true;
                    break;
                }
                if entry.is_local == Some(true) {
                    unavailable_tracks.push(UnavailableTrack {
                        position,
                        title: entry.track.as_ref().map(|t| t.name.clone()),
                        source_id: entry.track.as_ref().and_then(|t| t.id.clone()),
                        reason: "local Spotify file is unavailable".to_owned(),
                    });
                    continue;
                }
                let Some(track_item) = entry.track else {
                    unavailable_tracks.push(UnavailableTrack {
                        position,
                        title: None,
                        source_id: None,
                        reason: "unavailable or removed playlist item".to_owned(),
                    });
                    continue;
                };
                if track_item.track_type.as_deref() == Some("episode") {
                    unavailable_tracks.push(UnavailableTrack {
                        position,
                        title: Some(track_item.name),
                        source_id: track_item.id,
                        reason: "podcast episodes are not imported as music tracks".to_owned(),
                    });
                    continue;
                }
                tracks.push(map_spotify_track(track_item, None, requested_by));
            }

            if truncated_by_limit {
                break;
            }
            let Some(next_url) = page.next else {
                break;
            };
            let next_resp = self
                .http_client
                .get(&next_url)
                .bearer_auth(token)
                .send()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "spotify".into(),
                    reason: err.to_string(),
                })?;
            if !next_resp.status().is_success() {
                break;
            }
            page = next_resp
                .json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "spotify".into(),
                    reason: err.to_string(),
                })?;
        }

        Ok((tracks, unavailable_tracks, truncated_by_limit))
    }

    /// Imports ordered metadata from a public Spotify album, following pagination up to `max_tracks`.
    pub async fn import_album(
        &self,
        album_id: &str,
        requested_by: UserId,
        max_tracks: usize,
    ) -> Result<PlaylistImportResult, MarinError> {
        let token = self.bearer_token().await?;
        let initial_url = format!("{}/albums/{album_id}", self.api_base_url);
        let resp = self
            .http_client
            .get(&initial_url)
            .bearer_auth(&token)
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "spotify".into(),
                reason: err.to_string(),
            })?;

        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(MarinError::NotFound(
                "Spotify album was not found or is unavailable.".into(),
            ));
        }
        if !resp.status().is_success() {
            return Err(MarinError::ProviderUnavailable {
                provider: "spotify".into(),
                reason: format!(
                    "Spotify album lookup returned HTTP {}",
                    resp.status().as_u16()
                ),
            });
        }

        let album: SpotifyAlbumResponse =
            resp.json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "spotify".into(),
                    reason: err.to_string(),
                })?;

        let album_title = sanitize_display_text(&album.name, 160);
        let cover_art = album.images.first().map(|img| img.url.clone());
        let source_url = format!("https://open.spotify.com/album/{album_id}");
        let mut tracks = Vec::new();
        let mut truncated_by_limit = false;

        let mut page = album.tracks;
        loop {
            for item in page.items {
                if tracks.len() >= max_tracks {
                    truncated_by_limit = true;
                    break;
                }
                tracks.push(map_spotify_track(item, cover_art.as_deref(), requested_by));
            }
            if truncated_by_limit {
                break;
            }
            let Some(next_url) = page.next else {
                break;
            };
            let next_resp = self
                .http_client
                .get(&next_url)
                .bearer_auth(&token)
                .send()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "spotify".into(),
                    reason: err.to_string(),
                })?;
            if !next_resp.status().is_success() {
                break;
            }
            page = next_resp
                .json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "spotify".into(),
                    reason: err.to_string(),
                })?;
        }

        Ok(PlaylistImportResult {
            title: if album_title.is_empty() {
                "Spotify Album".to_owned()
            } else {
                album_title
            },
            provider: "spotify".to_owned(),
            source_url,
            tracks,
            unavailable_tracks: Vec::new(),
            truncated_by_limit,
            audio_playable_notice: Some(
                "Spotify audio is DRM-protected; MARIN BOT imports album metadata through Spotify's official API and matches playable tracks via authorized sources."
                    .to_owned(),
            ),
        })
    }
}

fn map_spotify_track(
    item: SpotifyTrack,
    fallback_thumb: Option<&str>,
    requested_by: UserId,
) -> Track {
    let title = sanitize_display_text(&item.name, 160);
    let artist = if item.artists.is_empty() {
        "Spotify Artist".to_owned()
    } else {
        sanitize_display_text(
            &item
                .artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            120,
        )
    };
    let thumb = item
        .album
        .and_then(|al| al.images.into_iter().next().map(|img| img.url))
        .or_else(|| fallback_thumb.map(str::to_owned));
    let source_url = item
        .external_urls
        .and_then(|eu| eu.spotify)
        .or_else(|| {
            item.id
                .as_deref()
                .map(|id| format!("https://open.spotify.com/track/{id}"))
        })
        .unwrap_or_else(|| "https://open.spotify.com".to_owned());

    Track {
        id: TrackId::new(),
        title,
        artist,
        duration_ms: item.duration_ms,
        thumbnail_url: thumb,
        source_url,
        stream_url: None,
        source_kind: TrackSourceKind::SpotifyMetadataOnly,
        playable: false,
        unavailability_reason: Some(
            "Spotify audio is DRM-protected and no authorized audio match was found.".to_owned(),
        ),
        requested_by,
        added_at: Utc::now(),
    }
}

#[derive(Debug, Deserialize)]
struct SpotifyTokenResponse {
    access_token: String,
    expires_in: u64,
}

#[derive(Debug, Deserialize)]
struct SpotifyPlaylistResponse {
    #[serde(default)]
    name: String,
    tracks: SpotifyPage<SpotifyPlaylistItem>,
}

#[derive(Debug, Deserialize)]
struct SpotifyAlbumResponse {
    #[serde(default)]
    name: String,
    #[serde(default)]
    images: Vec<SpotifyImage>,
    tracks: SpotifyPage<SpotifyTrack>,
}

#[derive(Debug, Deserialize)]
struct SpotifyPage<T> {
    #[serde(default)]
    items: Vec<T>,
    next: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SpotifyPlaylistItem {
    is_local: Option<bool>,
    track: Option<SpotifyTrack>,
}

#[derive(Debug, Default, Deserialize)]
struct SpotifyTrack {
    id: Option<String>,
    #[serde(default)]
    name: String,
    #[serde(rename = "type")]
    track_type: Option<String>,
    duration_ms: Option<u64>,
    #[serde(default)]
    artists: Vec<SpotifyArtist>,
    album: Option<SpotifyAlbumSummary>,
    external_urls: Option<SpotifyExternalUrls>,
}

#[derive(Debug, Deserialize)]
struct SpotifyArtist {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Deserialize)]
struct SpotifyAlbumSummary {
    #[serde(default)]
    images: Vec<SpotifyImage>,
}

#[derive(Debug, Deserialize)]
struct SpotifyImage {
    url: String,
}

#[derive(Debug, Deserialize)]
struct SpotifyExternalUrls {
    spotify: Option<String>,
}
