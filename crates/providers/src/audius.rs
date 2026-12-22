use async_trait::async_trait;
use chrono::Utc;
use marin_common::{sanitize_display_text, MarinError, Track, TrackId, TrackSourceKind, UserId};
use reqwest::Client;
use serde::Deserialize;

use crate::traits::AudioSourceProvider;

const DEFAULT_AUDIUS_API_BASE: &str = "https://discoveryprovider.audius.co/v1";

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
struct AudiusArtwork {
    #[serde(rename = "150x150")]
    small: Option<String>,
}
