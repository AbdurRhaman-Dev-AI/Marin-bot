use std::collections::HashMap;

use async_trait::async_trait;
use chrono::Utc;
use marin_common::{
    sanitize_display_text, MarinError, SecretString, Track, TrackId, TrackSourceKind, UserId,
};
use reqwest::Client;
use serde::Deserialize;
use tokio::sync::mpsc;

use crate::traits::{ImportProgress, MetadataProvider, PlaylistImportResult, UnavailableTrack};

const DEFAULT_YT_API_BASE: &str = "https://www.googleapis.com/youtube/v3";
const YT_PAGE_SIZE: usize = 50;
const YT_AUDIO_NOTICE: &str = "Playlist and track metadata were imported via the official YouTube Data API v3. Direct YouTube audio extraction is not permitted, so these entries cannot be streamed directly. Use an authorized audio URL, permitted local file (`local:<path>`), Audius, or Jamendo source for playback.";

/// Official YouTube Data API v3 **metadata-only** provider.
///
/// Never downloads or extracts YouTube audio streams.
#[derive(Debug, Clone)]
pub struct YouTubeMetadataProvider {
    http_client: Client,
    api_key: SecretString,
    api_base_url: String,
}

impl YouTubeMetadataProvider {
    pub fn new(http_client: Client, api_key: SecretString) -> Self {
        Self::with_base_url(http_client, api_key, DEFAULT_YT_API_BASE)
    }

    pub fn with_base_url(
        http_client: Client,
        api_key: SecretString,
        api_base_url: impl Into<String>,
    ) -> Self {
        Self {
            http_client,
            api_key,
            api_base_url: api_base_url.into().trim_end_matches('/').to_owned(),
        }
    }

    async fn fetch_playlist_title(&self, playlist_id: &str) -> Result<String, MarinError> {
        let url = format!("{}/playlists", self.api_base_url);
        let resp = self
            .http_client
            .get(&url)
            .query(&[
                ("part", "snippet"),
                ("id", playlist_id),
                ("key", self.api_key.expose_secret()),
            ])
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "youtube".into(),
                reason: err.to_string(),
            })?;

        if !resp.status().is_success() {
            return Err(MarinError::ProviderUnavailable {
                provider: "youtube".into(),
                reason: format!("playlists endpoint returned HTTP {}", resp.status()),
            });
        }

        let body: PlaylistListResponse =
            resp.json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "youtube".into(),
                    reason: err.to_string(),
                })?;

        let first =
            body.items.into_iter().next().ok_or_else(|| {
                MarinError::NotFound("YouTube playlist not found or private".into())
            })?;
        Ok(sanitize_display_text(&first.snippet.title, 120))
    }

    async fn fetch_playlist_page(
        &self,
        playlist_id: &str,
        page_token: Option<&str>,
    ) -> Result<PlaylistItemsResponse, MarinError> {
        let url = format!("{}/playlistItems", self.api_base_url);
        let mut req = self.http_client.get(&url).query(&[
            ("part", "snippet,status"),
            ("maxResults", "50"),
            ("playlistId", playlist_id),
            ("key", self.api_key.expose_secret()),
        ]);
        if let Some(token) = page_token {
            req = req.query(&[("pageToken", token)]);
        }

        let resp = req
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "youtube".into(),
                reason: err.to_string(),
            })?;

        if !resp.status().is_success() {
            return Err(MarinError::ProviderUnavailable {
                provider: "youtube".into(),
                reason: format!("playlistItems returned HTTP {}", resp.status()),
            });
        }

        resp.json()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "youtube".into(),
                reason: err.to_string(),
            })
    }

    async fn fetch_video_durations(&self, video_ids: &[String]) -> HashMap<String, Option<u64>> {
        let mut durations = HashMap::new();
        for chunk in video_ids.chunks(YT_PAGE_SIZE) {
            let joined = chunk.join(",");
            let url = format!("{}/videos", self.api_base_url);
            let Ok(resp) = self
                .http_client
                .get(&url)
                .query(&[
                    ("part", "contentDetails"),
                    ("id", joined.as_str()),
                    ("key", self.api_key.expose_secret()),
                ])
                .send()
                .await
            else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            if let Ok(parsed) = resp.json::<VideoListResponse>().await {
                for item in parsed.items {
                    let ms = item
                        .content_details
                        .and_then(|cd| cd.duration)
                        .and_then(|d| parse_iso8601_duration_ms(&d));
                    durations.insert(item.id, ms);
                }
            }
        }
        durations
    }
}

#[async_trait]
impl MetadataProvider for YouTubeMetadataProvider {
    fn name(&self) -> &'static str {
        "youtube_metadata"
    }

    async fn fetch_track_metadata(
        &self,
        item_id: &str,
        requested_by: UserId,
    ) -> Result<Track, MarinError> {
        let url = format!("{}/videos", self.api_base_url);
        let resp = self
            .http_client
            .get(&url)
            .query(&[
                ("part", "snippet,contentDetails"),
                ("id", item_id),
                ("key", self.api_key.expose_secret()),
            ])
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "youtube".into(),
                reason: err.to_string(),
            })?;

        if !resp.status().is_success() {
            return Err(MarinError::ProviderUnavailable {
                provider: "youtube".into(),
                reason: format!("videos endpoint returned HTTP {}", resp.status()),
            });
        }

        let body: VideoListResponse =
            resp.json()
                .await
                .map_err(|err| MarinError::ProviderUnavailable {
                    provider: "youtube".into(),
                    reason: err.to_string(),
                })?;
        let item = body
            .items
            .into_iter()
            .next()
            .ok_or_else(|| MarinError::NotFound("YouTube video not found or private".into()))?;
        let snippet = item
            .snippet
            .ok_or_else(|| MarinError::NotFound("YouTube video metadata unavailable".into()))?;
        let duration_ms = item
            .content_details
            .and_then(|cd| cd.duration)
            .and_then(|d| parse_iso8601_duration_ms(&d));

        Ok(build_yt_metadata_track(
            &item.id,
            &snippet.title,
            snippet.channel_title.as_deref().unwrap_or("YouTube"),
            duration_ms,
            snippet.thumbnails.and_then(best_thumbnail),
            requested_by,
        ))
    }

    async fn import_playlist(
        &self,
        playlist_id: &str,
        requested_by: UserId,
        max_tracks: usize,
        progress: Option<mpsc::Sender<ImportProgress>>,
    ) -> Result<PlaylistImportResult, MarinError> {
        let title = self.fetch_playlist_title(playlist_id).await?;
        let mut tracks = Vec::new();
        let mut unavailable_tracks = Vec::new();
        let mut page_token: Option<String> = None;
        let mut total_estimated = None;
        let mut position = 0usize;
        let mut truncated_by_limit = false;

        loop {
            let page = self
                .fetch_playlist_page(playlist_id, page_token.as_deref())
                .await?;

            if total_estimated.is_none() {
                total_estimated = page.page_info.map(|info| info.total_results);
            }

            for item in page.items {
                position += 1;
                if let Some(reason) = classify_unavailable_item(&item) {
                    unavailable_tracks.push(UnavailableTrack {
                        position,
                        title: Some(item.snippet.title.clone()),
                        source_id: item
                            .snippet
                            .resource_id
                            .as_ref()
                            .map(|r| r.video_id.clone()),
                        reason,
                    });
                    continue;
                }

                if tracks.len() >= max_tracks {
                    truncated_by_limit = true;
                    break;
                }

                tracks.push(build_playlist_entry(item, requested_by));
            }

            emit_progress(
                progress.as_ref(),
                self.name(),
                tracks.len(),
                unavailable_tracks.len(),
                total_estimated,
                false,
            );

            if truncated_by_limit {
                break;
            }
            match page.next_page_token {
                Some(next) if !next.is_empty() => page_token = Some(next),
                _ => break,
            }
        }

        let ids: Vec<String> = tracks.iter().map(|(id, _)| id.clone()).collect();
        let durations = self.fetch_video_durations(&ids).await;
        let final_tracks: Vec<Track> = tracks
            .into_iter()
            .map(|(id, mut track)| {
                if let Some(Some(ms)) = durations.get(&id) {
                    track.duration_ms = Some(*ms);
                }
                track
            })
            .collect();

        emit_progress(
            progress.as_ref(),
            self.name(),
            final_tracks.len(),
            unavailable_tracks.len(),
            total_estimated,
            true,
        );

        Ok(PlaylistImportResult {
            title,
            provider: self.name().to_owned(),
            source_url: format!("https://www.youtube.com/playlist?list={playlist_id}"),
            tracks: final_tracks,
            unavailable_tracks,
            truncated_by_limit,
            audio_playable_notice: Some(YT_AUDIO_NOTICE.to_owned()),
        })
    }
}

fn build_playlist_entry(item: PlaylistItem, requested_by: UserId) -> (String, Track) {
    let video_id = item
        .snippet
        .resource_id
        .map(|r| r.video_id)
        .unwrap_or_default();
    let artist = item
        .snippet
        .video_owner_channel_title
        .or(item.snippet.channel_title)
        .unwrap_or_else(|| "YouTube".to_owned());
    let track = build_yt_metadata_track(
        &video_id,
        &item.snippet.title,
        &artist,
        None,
        item.snippet.thumbnails.and_then(best_thumbnail),
        requested_by,
    );
    (video_id, track)
}

fn emit_progress(
    progress: Option<&mpsc::Sender<ImportProgress>>,
    provider: &str,
    imported: usize,
    unavailable: usize,
    total_estimated: Option<usize>,
    done: bool,
) {
    if let Some(tx) = progress {
        let _ = tx.try_send(ImportProgress {
            provider: provider.to_owned(),
            imported,
            unavailable,
            total_estimated,
            done,
        });
    }
}

fn build_yt_metadata_track(
    video_id: &str,
    raw_title: &str,
    raw_artist: &str,
    duration_ms: Option<u64>,
    thumbnail_url: Option<String>,
    requested_by: UserId,
) -> Track {
    Track {
        id: TrackId::new(),
        title: sanitize_display_text(raw_title, 160),
        artist: sanitize_display_text(raw_artist, 100),
        duration_ms,
        thumbnail_url,
        source_url: format!("https://www.youtube.com/watch?v={video_id}"),
        stream_url: None,
        source_kind: TrackSourceKind::YouTubeMetadataOnly,
        playable: false,
        unavailability_reason: Some(
            "YouTube metadata only; direct YouTube audio extraction is not permitted.".to_owned(),
        ),
        requested_by,
        added_at: Utc::now(),
    }
}

fn classify_unavailable_item(item: &PlaylistItem) -> Option<String> {
    let title = item.snippet.title.trim();
    if title.eq_ignore_ascii_case("Private video") {
        return Some("private video".to_owned());
    }
    if title.eq_ignore_ascii_case("Deleted video") {
        return Some("deleted video".to_owned());
    }
    if let Some(status) = item
        .status
        .as_ref()
        .and_then(|s| s.privacy_status.as_deref())
    {
        if status.eq_ignore_ascii_case("private")
            || status.eq_ignore_ascii_case("privacyStatusUnspecified")
        {
            return Some(format!("unavailable ({status})"));
        }
    }
    let has_video_id = item
        .snippet
        .resource_id
        .as_ref()
        .is_some_and(|r| !r.video_id.is_empty());
    if !has_video_id {
        return Some("missing video identifier".to_owned());
    }
    None
}

/// Parses an ISO-8601 duration string (`PT#H#M#S`, `PT#M#S`, `PT#S`) into milliseconds.
pub fn parse_iso8601_duration_ms(input: &str) -> Option<u64> {
    let rest = input.trim().strip_prefix("PT")?;
    if rest.is_empty() {
        return None;
    }

    let mut total_secs: u64 = 0;
    let mut num: u64 = 0;
    let mut saw_digit = false;
    let mut saw_unit = false;

    for ch in rest.chars() {
        if let Some(d) = ch.to_digit(10) {
            saw_digit = true;
            num = num.checked_mul(10)?.checked_add(u64::from(d))?;
        } else {
            if !saw_digit {
                return None;
            }
            let multiplier = match ch {
                'H' => 3_600,
                'M' => 60,
                'S' => 1,
                _ => return None,
            };
            total_secs = total_secs.checked_add(num.checked_mul(multiplier)?)?;
            num = 0;
            saw_digit = false;
            saw_unit = true;
        }
    }

    if saw_digit || !saw_unit {
        return None;
    }
    total_secs.checked_mul(1_000)
}

fn best_thumbnail(thumbs: Thumbnails) -> Option<String> {
    thumbs
        .high
        .or(thumbs.medium)
        .or(thumbs.default)
        .map(|t| t.url)
}

#[derive(Debug, Deserialize)]
struct PlaylistListResponse {
    items: Vec<PlaylistResource>,
}

#[derive(Debug, Deserialize)]
struct PlaylistResource {
    snippet: PlaylistSnippet,
}

#[derive(Debug, Deserialize)]
struct PlaylistSnippet {
    title: String,
}

#[derive(Debug, Deserialize)]
struct PlaylistItemsResponse {
    #[serde(default)]
    items: Vec<PlaylistItem>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
    #[serde(rename = "pageInfo")]
    page_info: Option<PageInfo>,
}

#[derive(Debug, Deserialize)]
struct PageInfo {
    #[serde(rename = "totalResults")]
    total_results: usize,
}

#[derive(Debug, Deserialize)]
struct PlaylistItem {
    snippet: PlaylistItemSnippet,
    status: Option<PlaylistItemStatus>,
}

#[derive(Debug, Deserialize)]
struct PlaylistItemSnippet {
    title: String,
    #[serde(rename = "channelTitle")]
    channel_title: Option<String>,
    #[serde(rename = "videoOwnerChannelTitle")]
    video_owner_channel_title: Option<String>,
    #[serde(rename = "resourceId")]
    resource_id: Option<ResourceId>,
    thumbnails: Option<Thumbnails>,
}

#[derive(Debug, Deserialize)]
struct PlaylistItemStatus {
    #[serde(rename = "privacyStatus")]
    privacy_status: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ResourceId {
    #[serde(rename = "videoId")]
    video_id: String,
}

#[derive(Debug, Deserialize)]
struct VideoListResponse {
    #[serde(default)]
    items: Vec<VideoResource>,
}

#[derive(Debug, Deserialize)]
struct VideoResource {
    id: String,
    snippet: Option<VideoSnippet>,
    #[serde(rename = "contentDetails")]
    content_details: Option<ContentDetails>,
}

#[derive(Debug, Deserialize)]
struct VideoSnippet {
    title: String,
    #[serde(rename = "channelTitle")]
    channel_title: Option<String>,
    thumbnails: Option<Thumbnails>,
}

#[derive(Debug, Deserialize)]
struct ContentDetails {
    duration: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Thumbnails {
    high: Option<ThumbnailUrl>,
    medium: Option<ThumbnailUrl>,
    default: Option<ThumbnailUrl>,
}

#[derive(Debug, Deserialize)]
struct ThumbnailUrl {
    url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso8601_durations() {
        assert_eq!(parse_iso8601_duration_ms("PT45S"), Some(45_000));
        assert_eq!(parse_iso8601_duration_ms("PT3M5S"), Some(185_000));
        assert_eq!(parse_iso8601_duration_ms("PT1H2M3S"), Some(3_723_000));
        assert_eq!(parse_iso8601_duration_ms("PT0S"), Some(0));
        assert_eq!(parse_iso8601_duration_ms("BAD"), None);
        assert_eq!(parse_iso8601_duration_ms("PT"), None);
        assert_eq!(parse_iso8601_duration_ms("PT10"), None);
    }
}
