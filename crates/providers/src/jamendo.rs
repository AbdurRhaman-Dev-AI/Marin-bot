use async_trait::async_trait;
use chrono::Utc;
use marin_common::{
    sanitize_display_text, MarinError, SecretString, Track, TrackId, TrackSourceKind, UserId,
};
use reqwest::Client;
use serde::Deserialize;

use crate::traits::AudioSourceProvider;

const DEFAULT_JAMENDO_API_BASE: &str = "https://api.jamendo.com/v3.0";

/// Authorized Creative Commons music provider backed by the official Jamendo API.
#[derive(Debug, Clone)]
pub struct JamendoProvider {
    http_client: Client,
    client_id: SecretString,
    api_base_url: String,
}

impl JamendoProvider {
    pub fn new(http_client: Client, client_id: SecretString) -> Self {
        Self::with_base_url(http_client, client_id, DEFAULT_JAMENDO_API_BASE)
    }

    pub fn with_base_url(
        http_client: Client,
        client_id: SecretString,
        api_base_url: impl Into<String>,
    ) -> Self {
        Self {
            http_client,
            client_id,
            api_base_url: api_base_url.into().trim_end_matches('/').to_owned(),
        }
    }

    fn map_track(item: JamendoTrack, requested_by: UserId) -> Option<Track> {
        let stream_url = item.audio?;
        if stream_url.is_empty() {
            return None;
        }
        Some(Track {
            id: TrackId::new(),
            title: sanitize_display_text(&item.name, 160),
            artist: sanitize_display_text(&item.artist_name, 100),
            duration_ms: item.duration.map(|s| s.saturating_mul(1_000)),
            thumbnail_url: item.image,
            source_url: item.shareurl.unwrap_or_else(|| stream_url.clone()),
            stream_url: Some(stream_url),
            source_kind: TrackSourceKind::Jamendo,
            playable: true,
            unavailability_reason: None,
            requested_by,
            added_at: Utc::now(),
        })
    }
}

#[async_trait]
impl AudioSourceProvider for JamendoProvider {
    fn name(&self) -> &'static str {
        "jamendo"
    }

    async fn search(
        &self,
        query: &str,
        limit: usize,
        requested_by: UserId,
    ) -> Result<Vec<Track>, MarinError> {
        let url = format!("{}/tracks/", self.api_base_url);
        let limit_str = limit.clamp(1, 50).to_string();
        let resp = self
            .http_client
            .get(&url)
            .query(&[
                ("client_id", self.client_id.expose_secret()),
                ("format", "json"),
                ("limit", limit_str.as_str()),
                ("search", query),
            ])
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "jamendo".into(),
                reason: err.to_string(),
            })?;
        if !resp.status().is_success() {
            return Err(MarinError::ProviderUnavailable {
                provider: "jamendo".into(),
                reason: format!("Jamendo search returned HTTP {}", resp.status()),
            });
        }
        let body: JamendoResponse =
            resp.json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "jamendo".into(),
                    reason: err.to_string(),
                })?;
        Ok(body
            .results
            .into_iter()
            .filter_map(|item| Self::map_track(item, requested_by))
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
struct JamendoResponse {
    #[serde(default)]
    results: Vec<JamendoTrack>,
}

#[derive(Debug, Deserialize)]
struct JamendoTrack {
    name: String,
    artist_name: String,
    duration: Option<u64>,
    audio: Option<String>,
    image: Option<String>,
    shareurl: Option<String>,
}
