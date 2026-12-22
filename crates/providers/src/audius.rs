use async_trait::async_trait;
use chrono::Utc;
use marin_common::{sanitize_display_text, MarinError, Track, TrackId, TrackSourceKind, UserId};
use reqwest::Client;
use serde::Deserialize;

use crate::traits::{AudioSourceProvider, PlaylistImportResult};

const DEFAULT_AUDIUS_API_BASE: &str = "https://discoveryprovider.audius.co/v1";

/// Result of resolving a public Audius track or playlist URL.
#[derive(Debug, Clone)]
pub enum ResolvedAudiusUrl {
    SingleTrack(Track),
    Playlist(PlaylistImportResult),
}

/// Authorized open-catalog audio provider backed by the public Audius API.
#[derive(Debug, Clone)]
pub struct AudiusProvider {
    http_client: Client,
    app_name: String,
    api_base_url: String,
}

impl AudiusProvider {
    pub fn new(http_client: Client, app_name: impl Into<String>) -> Self {
        Self::with_base_url(http_client, app_name, DEFAULT_AUDIUS_API_BASE)
    }

    pub fn with_base_url(
        http_client: Client,
        app_name: impl Into<String>,
        api_base_url: impl Into<String>,
    ) -> Self {
        Self {
            http_client,
            app_name: app_name.into(),
            api_base_url: api_base_url.into().trim_end_matches('/').to_owned(),
        }
    }

    fn map_track(&self, item: AudiusTrack, requested_by: UserId) -> Track {
        let stream_url = item
            .stream
            .and_then(|s| s.url)
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| {
                format!(
                    "{}/tracks/{}/stream?app_name={}",
                    self.api_base_url, item.id, self.app_name
                )
            });
        let source_url = item.permalink.map_or_else(
            || format!("https://audius.co/tracks/{}", item.id),
            |p| {
                if p.starts_with("http") {
                    p
                } else {
                    format!("https://audius.co{p}")
                }
            },
        );
        Track {
            id: TrackId::new(),
            title: sanitize_display_text(&item.title, 160),
            artist: item.user.map_or_else(
                || "Audius Artist".to_owned(),
                |u| sanitize_display_text(&u.name, 100),
            ),
            duration_ms: item.duration.map(|s| s.saturating_mul(1_000)),
            thumbnail_url: item.artwork.and_then(|a| a.small),
            source_url,
            stream_url: Some(stream_url),
            source_kind: TrackSourceKind::Audius,
            playable: true,
            unavailability_reason: None,
            requested_by,
            added_at: Utc::now(),
        }
    }

    /// Resolves a public Audius track or playlist URL via `/v1/resolve`.
    pub async fn resolve_url(
        &self,
        raw_url: &str,
        requested_by: UserId,
        max_tracks: usize,
    ) -> Result<ResolvedAudiusUrl, MarinError> {
        let endpoint = format!("{}/resolve", self.api_base_url);
        let resp = self
            .http_client
            .get(&endpoint)
            .query(&[("url", raw_url), ("app_name", self.app_name.as_str())])
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "audius".into(),
                reason: err.to_string(),
            })?;
        if !resp.status().is_success() {
            return Err(MarinError::NotFound(format!(
                "Audius could not resolve that URL (HTTP {})",
                resp.status().as_u16()
            )));
        }

        let value: serde_json::Value =
            resp.json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "audius".into(),
                    reason: err.to_string(),
                })?;

        let data = match value.get("data") {
            Some(serde_json::Value::Array(items)) => items.first().cloned(),
            Some(obj) if obj.is_object() => Some(obj.clone()),
            _ => None,
        }
        .ok_or_else(|| {
            MarinError::NotFound("Audius returned no matching track or playlist".into())
        })?;

        if data.get("tracks").is_some() || data.get("playlist_name").is_some() {
            let playlist: AudiusPlaylist =
                serde_json::from_value(data).map_err(|err| MarinError::ProviderUnavailable {
                    provider: "audius".into(),
                    reason: err.to_string(),
                })?;
            let title = sanitize_display_text(&playlist.playlist_name, 160);
            let mut tracks = Vec::new();
            let mut truncated_by_limit = false;
            for item in playlist.tracks {
                if item.is_streamable == Some(false) {
                    continue;
                }
                if tracks.len() >= max_tracks {
                    truncated_by_limit = true;
                    break;
                }
                tracks.push(self.map_track(item, requested_by));
            }
            return Ok(ResolvedAudiusUrl::Playlist(PlaylistImportResult {
                provider: "audius".to_owned(),
                source_url: raw_url.to_owned(),
                title: if title.is_empty() {
                    "Audius Playlist".to_owned()
                } else {
                    title
                },
                tracks,
                unavailable_tracks: Vec::new(),
                truncated_by_limit,
                audio_playable_notice: None,
            }));
        }

        let track: AudiusTrack =
            serde_json::from_value(data).map_err(|err| MarinError::ProviderUnavailable {
                provider: "audius".into(),
                reason: err.to_string(),
            })?;
        if track.is_streamable == Some(false) {
            return Err(MarinError::AudioUnsupported(
                "This Audius track is not available for streaming.".into(),
            ));
        }
        Ok(ResolvedAudiusUrl::SingleTrack(
            self.map_track(track, requested_by),
        ))
    }
}

#[async_trait]
impl AudioSourceProvider for AudiusProvider {
    fn name(&self) -> &'static str {
        "audius"
    }

    async fn search(
        &self,
        query: &str,
        limit: usize,
        requested_by: UserId,
    ) -> Result<Vec<Track>, MarinError> {
        let url = format!("{}/tracks/search", self.api_base_url);
        let resp = self
            .http_client
            .get(&url)
            .query(&[("query", query), ("app_name", self.app_name.as_str())])
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "audius".into(),
                reason: err.to_string(),
            })?;
        if !resp.status().is_success() {
            return Err(MarinError::ProviderUnavailable {
                provider: "audius".into(),
                reason: format!("Audius search returned HTTP {}", resp.status()),
            });
        }
        let body: AudiusResponse =
            resp.json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "audius".into(),
                    reason: err.to_string(),
                })?;
        Ok(body
            .data
            .into_iter()
            .filter(|t| t.is_streamable != Some(false))
            .take(limit)
            .map(|t| self.map_track(t, requested_by))
            .collect())
    }

    async fn recommend(
        &self,
        seed_track: &Track,
        limit: usize,
        requested_by: UserId,
    ) -> Result<Vec<Track>, MarinError> {
        let query = if seed_track.artist.trim().is_empty() {
            seed_track.title.as_str()
        } else {
            seed_track.artist.as_str()
        };
        let results = self.search(query, limit + 1, requested_by).await?;
        Ok(results
            .into_iter()
            .filter(|t| t.source_url != seed_track.source_url)
            .take(limit)
            .collect())
    }
}

#[derive(Debug, Deserialize)]
struct AudiusResponse {
    #[serde(default)]
    data: Vec<AudiusTrack>,
}

#[derive(Debug, Deserialize)]
struct AudiusTrack {
    id: String,
    title: String,
    duration: Option<u64>,
    permalink: Option<String>,
    is_streamable: Option<bool>,
    stream: Option<AudiusStream>,
    user: Option<AudiusUser>,
    artwork: Option<AudiusArtwork>,
}

#[derive(Debug, Deserialize)]
struct AudiusStream {
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AudiusUser {
    name: String,
}

#[derive(Debug, Deserialize)]
struct AudiusPlaylist {
    #[serde(default)]
    playlist_name: String,
    #[serde(default)]
    tracks: Vec<AudiusTrack>,
}

#[derive(Debug, Deserialize)]
struct AudiusArtwork {
    #[serde(rename = "150x150")]
    small: Option<String>,
}
