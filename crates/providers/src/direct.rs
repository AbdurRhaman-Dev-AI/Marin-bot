use chrono::Utc;
use marin_common::{
    sanitize_display_text, validate_public_http_url, MarinError, Track, TrackId, TrackSourceKind,
    UserId,
};
use reqwest::Client;
use url::Url;

const ALLOWED_EXTENSIONS: [&str; 7] = ["mp3", "flac", "ogg", "opus", "wav", "aac", "m4a"];

/// Provider for direct public, authorized audio URLs (e.g., licensed streams or Discord CDN links).
#[derive(Debug, Clone)]
pub struct DirectAudioProvider {
    http_client: Client,
    verify_content_type: bool,
}

impl DirectAudioProvider {
    pub fn new(http_client: Client, verify_content_type: bool) -> Self {
        Self {
            http_client,
            verify_content_type,
        }
    }

    pub async fn resolve_url(&self, url: &Url, requested_by: UserId) -> Result<Track, MarinError> {
        let safe_url = validate_public_http_url(url.as_str())?;

        if let Some(service) = is_unsupported_streaming_webpage(&safe_url) {
            return Err(MarinError::AudioUnsupported(format!(
                "{service} web links cannot be streamed directly. Try searching by song name instead (for example `/mplay query: <song name>`), or paste a direct audio file link (.mp3, .ogg, .wav, .flac)."
            )));
        }

        if self.verify_content_type {
            self.check_remote_audio_header(&safe_url).await?;
        }

        let title = derive_title_from_url(&safe_url);
        let artist = safe_url.host_str().unwrap_or("Direct Stream").to_owned();

        Ok(Track {
            id: TrackId::new(),
            title,
            artist,
            duration_ms: None,
            thumbnail_url: None,
            source_url: safe_url.to_string(),
            stream_url: Some(safe_url.to_string()),
            source_kind: TrackSourceKind::DirectUrl,
            playable: true,
            unavailability_reason: None,
            requested_by,
            added_at: Utc::now(),
        })
    }

    async fn check_remote_audio_header(&self, url: &Url) -> Result<(), MarinError> {
        let resp = self
            .http_client
            .head(url.clone())
            .send()
            .await
            .map_err(|err| MarinError::ProviderUnavailable {
                provider: "direct".into(),
                reason: err.to_string(),
            })?;

        if !resp.status().is_success() {
            if matches!(
                resp.status(),
                reqwest::StatusCode::METHOD_NOT_ALLOWED | reqwest::StatusCode::FORBIDDEN
            ) && has_audio_extension(url)
            {
                return Ok(());
            }
            return Err(MarinError::AudioUnsupported(format!(
                "That link could not be loaded (HTTP {}). Try searching by song name with `/mplay query: <song name>` or paste a direct public audio file URL (.mp3, .ogg, .wav, .flac).",
                resp.status().as_u16()
            )));
        }

        if let Some(ct) = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
        {
            let lower = ct.to_ascii_lowercase();
            let is_audio = lower.starts_with("audio/")
                || lower.starts_with("application/ogg")
                || lower.starts_with("application/octet-stream");
            if !is_audio && !has_audio_extension(url) {
                return Err(MarinError::AudioUnsupported(
                    "That link points to a web page rather than a direct audio stream. Try searching by song name (for example `/mplay query: <song name>`) or paste a direct audio file URL (.mp3, .ogg, .wav, .flac).".into(),
                ));
            }
        }
        Ok(())
    }
}

fn is_unsupported_streaming_webpage(url: &Url) -> Option<&'static str> {
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    match host.as_str() {
        "spotify.com" | "open.spotify.com" | "play.spotify.com" => Some("Spotify"),
        "soundcloud.com" | "m.soundcloud.com" | "on.soundcloud.com" => Some("SoundCloud"),
        "music.apple.com" | "podcasts.apple.com" => Some("Apple Music"),
        "deezer.com" | "www.deezer.com" => Some("Deezer"),
        "tidal.com" | "listen.tidal.com" => Some("TIDAL"),
        _ => None,
    }
}

fn has_audio_extension(url: &Url) -> bool {
    let path = url.path();
    std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ALLOWED_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        })
}

fn derive_title_from_url(url: &Url) -> String {
    let segment = url
        .path_segments()
        .and_then(|mut segs| segs.rfind(|s| !s.is_empty()))
        .unwrap_or("Direct Audio Stream");
    let cleaned = sanitize_display_text(segment, 120);
    if cleaned.is_empty() {
        "Direct Audio Stream".to_owned()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_streaming_service_webpages_with_clear_message() {
        let provider = DirectAudioProvider::new(Client::new(), true);
        let spotify = Url::parse("https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC")
            .expect("spotify url");
        let err = provider
            .resolve_url(&spotify, UserId::from(1))
            .await
            .expect_err("spotify should fail");
        assert!(matches!(err, MarinError::AudioUnsupported(_)));
        assert!(err.user_message().contains("Spotify"));
        assert!(err.user_message().contains("/mplay query:"));

        let soundcloud = Url::parse("https://soundcloud.com/artist/track").expect("soundcloud url");
        let err = provider
            .resolve_url(&soundcloud, UserId::from(1))
            .await
            .expect_err("soundcloud should fail");
        assert!(matches!(err, MarinError::AudioUnsupported(_)));
        assert!(err.user_message().contains("SoundCloud"));
        assert!(err.user_message().contains("/mplay query:"));
    }
}
