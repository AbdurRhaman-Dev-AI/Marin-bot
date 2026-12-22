use std::fs::File as StdFile;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use marin_common::{validate_public_http_url, MarinError};
use reqwest::Client;
use songbird::input::{ChildContainer, File, HttpRequest, Input};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use url::Url;

use crate::filters::AudioFilterConfig;

const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Authorized playable audio input source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayableSource {
    LocalFile(PathBuf),
    HttpUrl(Url),
}

impl PlayableSource {
    /// Parses a public HTTP(S) URL with SSRF validation.
    pub fn from_public_url(raw: &str) -> Result<Self, MarinError> {
        let url = validate_public_http_url(raw)?;
        Ok(Self::HttpUrl(url))
    }
}

/// Converts a `0..=200` volume percentage into Songbird's linear gain (`0.0..=2.0`).
pub fn clamp_volume_gain(volume_percent: u8) -> f32 {
    f32::from(volume_percent.min(200)) / 100.0
}

/// Builds a shared HTTP client with bounded connect & read timeouts for uninterrupted
/// audio streaming (no total-request timeout that would cut off tracks after 30s).
pub fn build_streaming_http_client() -> Result<Client, MarinError> {
    Client::builder()
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .read_timeout(HTTP_READ_TIMEOUT)
        .user_agent(concat!("MARIN-BOT/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|err| MarinError::Internal(format!("failed to build HTTP client: {err}")))
}

/// Builds a shared HTTP client with bounded connect and total timeouts for API requests.
pub fn build_api_http_client() -> Result<Client, MarinError> {
    Client::builder()
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .timeout(Duration::from_secs(20))
        .user_agent(concat!("MARIN-BOT/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|err| MarinError::Internal(format!("failed to build API HTTP client: {err}")))
}

/// Resolves an authorized [`PlayableSource`] into a Songbird [`Input`].
///
/// - When `filter` is inactive, uses Symphonia-native decoding directly (zero FFmpeg process).
/// - When `filter` is active, spawns a bounded FFmpeg process outputting 48 kHz stereo `f32le` PCM.
#[derive(Debug, Clone)]
pub struct AudioPipeline {
    http_client: Client,
    ffmpeg_path: String,
}

impl AudioPipeline {
    pub fn new(http_client: Client, ffmpeg_path: impl Into<String>) -> Self {
        Self {
            http_client,
            ffmpeg_path: ffmpeg_path.into(),
        }
    }

    pub fn build_input(
        &self,
        source: &PlayableSource,
        filter: AudioFilterConfig,
    ) -> Result<Input, MarinError> {
        if let Some(graph) = filter.ffmpeg_filter_graph() {
            return self.build_filtered_input(source, &graph);
        }

        match source {
            PlayableSource::LocalFile(path) => {
                if !path.is_file() {
                    return Err(MarinError::NotFound(format!(
                        "audio file does not exist: {}",
                        path.display()
                    )));
                }
                Ok(File::new(path.clone()).into())
            }
            PlayableSource::HttpUrl(url) => {
                // Re-validate to ensure no unsafe URL ever reaches the streaming client.
                let safe_url = validate_public_http_url(url.as_str())?;
                Ok(HttpRequest::new(self.http_client.clone(), safe_url.to_string()).into())
            }
        }
    }

    pub fn build_input_at_offset(
        &self,
        source: &PlayableSource,
        filter: AudioFilterConfig,
        position_ms: u64,
    ) -> Result<Input, MarinError> {
        let mut cmd = std::process::Command::new(&self.ffmpeg_path);
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        if position_ms > 0 {
            let secs = position_ms / 1_000;
            let ms = position_ms % 1_000;
            cmd.args(["-ss", &format!("{secs}.{ms:03}")]);
        }
        cmd.arg("-i");
        match source {
            PlayableSource::LocalFile(path) => {
                if !path.is_file() {
                    return Err(MarinError::NotFound(format!(
                        "audio file does not exist: {}",
                        path.display()
                    )));
                }
                cmd.arg(path);
            }
            PlayableSource::HttpUrl(url) => {
                let safe_url = validate_public_http_url(url.as_str())?;
                cmd.arg(safe_url.as_str());
            }
        }
        if let Some(graph) = filter.ffmpeg_filter_graph() {
            cmd.args(["-af", &graph]);
        }
        cmd.args(["-f", "wav", "-ar", "48000", "-ac", "2", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let child = cmd
            .spawn()
            .map_err(|err| MarinError::Internal(format!("failed to start ffmpeg: {err}")))?;

        Ok(Input::from(ChildContainer::from(child)))
    }

    fn build_filtered_input(
        &self,
        source: &PlayableSource,
        filter_graph: &str,
    ) -> Result<Input, MarinError> {
        let mut cmd = std::process::Command::new(&self.ffmpeg_path);
        cmd.args(["-hide_banner", "-loglevel", "error", "-i"]);
        match source {
            PlayableSource::LocalFile(path) => {
                if !path.is_file() {
                    return Err(MarinError::NotFound(format!(
                        "audio file does not exist: {}",
                        path.display()
                    )));
                }
                cmd.arg(path);
            }
            PlayableSource::HttpUrl(url) => {
                let safe_url = validate_public_http_url(url.as_str())?;
                cmd.arg(safe_url.as_str());
            }
        }
        cmd.args([
            "-af",
            filter_graph,
            "-f",
            "wav",
            "-ar",
            "48000",
            "-ac",
            "2",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        let child = cmd
            .spawn()
            .map_err(|err| MarinError::Internal(format!("failed to start ffmpeg: {err}")))?;
        Ok(Input::from(ChildContainer::from(child)))
    }
}

/// Probes a local audio file via Symphonia and returns its duration in milliseconds if known.
pub fn probe_audio_duration_ms(path: &Path) -> Result<Option<u64>, MarinError> {
    let file = StdFile::open(path)
        .map_err(|err| MarinError::NotFound(format!("cannot open audio file: {err}")))?;
    let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|err| MarinError::AudioUnsupported(format!("unsupported audio format: {err}")))?;

    let Some(track) = probed.format.default_track() else {
        return Ok(None);
    };

    let params = &track.codec_params;
    let duration_ms = match (params.n_frames, params.sample_rate) {
        (Some(frames), Some(rate)) if rate > 0 => Some((frames * 1_000) / u64::from(rate)),
        _ => None,
    };

    Ok(duration_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::generate_test_wav_bytes;

    #[test]
    fn volume_gain_clamping() {
        assert!((clamp_volume_gain(0) - 0.0).abs() < f32::EPSILON);
        assert!((clamp_volume_gain(100) - 1.0).abs() < f32::EPSILON);
        assert!((clamp_volume_gain(200) - 2.0).abs() < f32::EPSILON);
        assert!((clamp_volume_gain(255) - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn symphonia_probes_generated_wav_duration() {
        let tmp_path =
            std::env::temp_dir().join(format!("marin_probe_test_{}.wav", std::process::id()));
        let wav = generate_test_wav_bytes(440.0, 750);
        std::fs::write(&tmp_path, wav).expect("write wav");

        let duration = probe_audio_duration_ms(&tmp_path).expect("probe wav");
        let _ = std::fs::remove_file(&tmp_path);

        assert_eq!(duration, Some(750));
    }

    #[test]
    fn source_url_validation_blocks_private_hosts() {
        assert!(PlayableSource::from_public_url("http://127.0.0.1/a.mp3").is_err());
        assert!(PlayableSource::from_public_url("https://example.com/a.mp3").is_ok());
    }
}
