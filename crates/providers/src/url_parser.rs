use marin_common::{sanitize_display_text, validate_public_http_url, MarinError};
use url::Url;

const MAX_SEARCH_QUERY_LEN: usize = 256;
const MAX_ID_LEN: usize = 128;

/// Classified user input submitted to `/play`, `/search`, or `/playnext`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedQuery {
    YouTubeVideo { video_id: String, url: Url },
    YouTubePlaylist { playlist_id: String, url: Url },
    SpotifyTrack { track_id: String, url: Url },
    SpotifyPlaylist { playlist_id: String, url: Url },
    SpotifyAlbum { album_id: String, url: Url },
    AudiusUrl { url: Url },
    DirectAudioUrl { url: Url },
    LocalAudioPath { relative_path: String },
    SearchQuery(String),
}

/// Parses and validates a raw user query string.
///
/// - Enforces SSRF validation on all HTTP(S) URLs.
/// - Strictly validates YouTube video and playlist IDs.
/// - Blocks path traversal and absolute paths on `local:` references.
pub fn parse_user_query(raw: &str) -> Result<ParsedQuery, MarinError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MarinError::InvalidInput("query cannot be empty".into()));
    }

    if let Some(rel) = trimmed.strip_prefix("local:") {
        return parse_local_reference(rel);
    }

    if looks_like_url(trimmed) {
        let url = validate_public_http_url(trimmed)?;
        if let Some(parsed) = parse_youtube_url(&url)? {
            return Ok(parsed);
        }
        if let Some(parsed) = parse_spotify_url(&url)? {
            return Ok(parsed);
        }
        if is_audius_url(&url) {
            return Ok(ParsedQuery::AudiusUrl { url });
        }
        return Ok(ParsedQuery::DirectAudioUrl { url });
    }

    let cleaned = sanitize_display_text(trimmed, MAX_SEARCH_QUERY_LEN);
    if cleaned.is_empty() {
        return Err(MarinError::InvalidInput(
            "search query contained no valid characters".into(),
        ));
    }
    Ok(ParsedQuery::SearchQuery(cleaned))
}

fn looks_like_url(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("file://")
        || lower.starts_with("ftp://")
        || lower.starts_with("javascript:")
}

fn parse_local_reference(raw_rel: &str) -> Result<ParsedQuery, MarinError> {
    let rel = raw_rel.trim();
    if rel.is_empty() {
        return Err(MarinError::InvalidInput(
            "local audio path cannot be empty".into(),
        ));
    }
    if rel.starts_with('/')
        || rel.starts_with('\\')
        || rel.contains(':')
        || rel.contains('\0')
        || rel.split(['/', '\\']).any(|seg| seg == "..")
    {
        return Err(MarinError::InvalidInput(
            "local audio path must be a relative path without traversal".into(),
        ));
    }
    Ok(ParsedQuery::LocalAudioPath {
        relative_path: rel.to_owned(),
    })
}

fn parse_spotify_url(url: &Url) -> Result<Option<ParsedQuery>, MarinError> {
    let Some(host) = url.host_str() else {
        return Ok(None);
    };
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if !matches!(
        lower.as_str(),
        "spotify.com" | "open.spotify.com" | "play.spotify.com"
    ) {
        return Ok(None);
    }

    let mut segs: Vec<&str> = url
        .path_segments()
        .map(|it| it.filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    if segs
        .first()
        .is_some_and(|s| s.to_ascii_lowercase().starts_with("intl-"))
    {
        segs.remove(0);
    }

    if segs.len() < 2 {
        return Ok(None);
    }
    let kind = segs[0].to_ascii_lowercase();
    let id = segs[1];
    let is_valid_id =
        !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric());

    match kind.as_str() {
        "track" => {
            if !is_valid_id {
                return Err(MarinError::InvalidInput("invalid Spotify track ID".into()));
            }
            Ok(Some(ParsedQuery::SpotifyTrack {
                track_id: id.to_owned(),
                url: url.clone(),
            }))
        }
        "playlist" => {
            if !is_valid_id {
                return Err(MarinError::InvalidInput(
                    "invalid Spotify playlist ID".into(),
                ));
            }
            Ok(Some(ParsedQuery::SpotifyPlaylist {
                playlist_id: id.to_owned(),
                url: url.clone(),
            }))
        }
        "album" => {
            if !is_valid_id {
                return Err(MarinError::InvalidInput("invalid Spotify album ID".into()));
            }
            Ok(Some(ParsedQuery::SpotifyAlbum {
                album_id: id.to_owned(),
                url: url.clone(),
            }))
        }
        _ => Ok(None),
    }
}

fn is_audius_url(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(lower.as_str(), "audius.co" | "www.audius.co")
}

fn parse_youtube_url(url: &Url) -> Result<Option<ParsedQuery>, MarinError> {
    let Some(host) = url.host_str() else {
        return Ok(None);
    };
    let host_lower = host.trim_end_matches('.').to_ascii_lowercase();
    let is_yt_host = matches!(
        host_lower.as_str(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"
    );
    let is_short_host = host_lower == "youtu.be";

    if !is_yt_host && !is_short_host {
        return Ok(None);
    }

    if is_short_host {
        let id = url.path().trim_matches('/').split('/').next().unwrap_or("");
        if id.is_empty() {
            return Err(MarinError::InvalidInput("missing YouTube video ID".into()));
        }
        validate_yt_id(id, "video")?;
        return Ok(Some(ParsedQuery::YouTubeVideo {
            video_id: id.to_owned(),
            url: url.clone(),
        }));
    }

    let path = url.path();
    let list_id = query_param(url, "list");
    let video_id = query_param(url, "v");

    if path == "/playlist" {
        let playlist_id = list_id
            .ok_or_else(|| MarinError::InvalidInput("missing YouTube playlist ID".into()))?;
        validate_yt_id(&playlist_id, "playlist")?;
        return Ok(Some(ParsedQuery::YouTubePlaylist {
            playlist_id,
            url: url.clone(),
        }));
    }

    if let Some(playlist_id) = list_id {
        if is_valid_yt_id(&playlist_id) {
            return Ok(Some(ParsedQuery::YouTubePlaylist {
                playlist_id,
                url: url.clone(),
            }));
        }
    }

    if let Some(vid) = video_id {
        validate_yt_id(&vid, "video")?;
        return Ok(Some(ParsedQuery::YouTubeVideo {
            video_id: vid,
            url: url.clone(),
        }));
    }

    if let Some(short_id) = path.strip_prefix("/shorts/") {
        let id = short_id.trim_matches('/').split('/').next().unwrap_or("");
        validate_yt_id(id, "video")?;
        return Ok(Some(ParsedQuery::YouTubeVideo {
            video_id: id.to_owned(),
            url: url.clone(),
        }));
    }

    Err(MarinError::InvalidInput(
        "unrecognized YouTube URL format".into(),
    ))
}

fn query_param(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn is_valid_yt_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn validate_yt_id(id: &str, kind: &str) -> Result<(), MarinError> {
    if is_valid_yt_id(id) {
        Ok(())
    } else {
        Err(MarinError::InvalidInput(format!(
            "invalid YouTube {kind} ID"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_youtube_videos_and_playlists() {
        assert!(matches!(
            parse_user_query("https://www.youtube.com/watch?v=dQw4w9WgXcQ").expect("video"),
            ParsedQuery::YouTubeVideo { video_id, .. } if video_id == "dQw4w9WgXcQ"
        ));
        assert!(matches!(
            parse_user_query("https://youtu.be/abcDEF_123-").expect("short"),
            ParsedQuery::YouTubeVideo { video_id, .. } if video_id == "abcDEF_123-"
        ));
        assert!(matches!(
            parse_user_query("https://www.youtube.com/shorts/xyz789").expect("shorts"),
            ParsedQuery::YouTubeVideo { video_id, .. } if video_id == "xyz789"
        ));
        assert!(matches!(
            parse_user_query("https://music.youtube.com/playlist?list=PL12345_abc")
                .expect("yt music playlist"),
            ParsedQuery::YouTubePlaylist { playlist_id, .. } if playlist_id == "PL12345_abc"
        ));
        assert!(matches!(
            parse_user_query("https://www.youtube.com/watch?v=abc&list=PL999").expect("watch+list"),
            ParsedQuery::YouTubePlaylist { playlist_id, .. } if playlist_id == "PL999"
        ));
        assert!(parse_user_query("https://www.youtube.com/playlist?list=bad!id").is_err());
        assert!(parse_user_query("https://www.youtube.com/watch").is_err());
    }

    #[test]
    fn parses_direct_urls_and_blocks_ssrf() {
        assert!(matches!(
            parse_user_query("https://example.com/music/track.mp3").expect("direct"),
            ParsedQuery::DirectAudioUrl { .. }
        ));
        assert!(parse_user_query("http://127.0.0.1/secret.mp3").is_err());
        assert!(parse_user_query("file:///etc/passwd").is_err());
        assert!(parse_user_query("http://169.254.169.254/latest/meta-data/").is_err());
    }

    #[test]
    fn parses_local_paths_and_blocks_traversal() {
        assert!(matches!(
            parse_user_query("local:fixtures/sample.wav").expect("local"),
            ParsedQuery::LocalAudioPath { relative_path } if relative_path == "fixtures/sample.wav"
        ));
        for bad in [
            "local:",
            "local:../secret.wav",
            "local:sub/../../etc.wav",
            "local:/abs/path.wav",
            "local:C:\\Windows\\sound.wav",
        ] {
            assert!(parse_user_query(bad).is_err(), "expected block for {bad}");
        }
    }

    #[test]
    fn parses_spotify_urls_and_rejects_bad_ids() {
        assert!(matches!(
            parse_user_query("https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT")
                .expect("spotify track"),
            ParsedQuery::SpotifyTrack { track_id, .. } if track_id == "4cOdK2wGLETKBW3PvgPWqT"
        ));
        assert!(matches!(
            parse_user_query("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=abc123")
                .expect("spotify playlist"),
            ParsedQuery::SpotifyPlaylist { playlist_id, .. }
                if playlist_id == "37i9dQZF1DXcBWIGoYBM5M"
        ));
        assert!(matches!(
            parse_user_query("https://open.spotify.com/intl-en/playlist/4uLU6hMCjMI75M1A2tKUQC")
                .expect("spotify intl playlist"),
            ParsedQuery::SpotifyPlaylist { playlist_id, .. }
                if playlist_id == "4uLU6hMCjMI75M1A2tKUQC"
        ));
        assert!(matches!(
            parse_user_query("https://open.spotify.com/album/1DFixLWuPkv3KT3TnV35m3")
                .expect("spotify album"),
            ParsedQuery::SpotifyAlbum { album_id, .. } if album_id == "1DFixLWuPkv3KT3TnV35m3"
        ));
        assert!(parse_user_query("https://open.spotify.com/playlist/bad!id").is_err());
        assert!(parse_user_query("https://open.spotify.com/track/bad_id!").is_err());
    }

    #[test]
    fn parses_audius_urls() {
        assert!(matches!(
            parse_user_query("https://audius.co/gnouniverse/playlist/gnos-rotation")
                .expect("audius playlist"),
            ParsedQuery::AudiusUrl { .. }
        ));
        assert!(matches!(
            parse_user_query("https://www.audius.co/artist/my-song").expect("audius track"),
            ParsedQuery::AudiusUrl { .. }
        ));
    }

    #[test]
    fn parses_search_queries() {
        assert!(matches!(
            parse_user_query("  lofi beats to study  ").expect("search"),
            ParsedQuery::SearchQuery(q) if q == "lofi beats to study"
        ));
        assert!(parse_user_query("   ").is_err());
    }
}
