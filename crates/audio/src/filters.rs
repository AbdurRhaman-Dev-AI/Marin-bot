use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use marin_common::{AudioFilterPreset, MarinError};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

const MAX_EQ_DB: f32 = 12.0;
const FFMPEG_FILTER_TIMEOUT: Duration = Duration::from_secs(30);

/// Three-band equalizer gain adjustments in decibels (clamped to `-12.0..=12.0`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct EqualizerBands {
    pub bass_db: f32,
    pub mid_db: f32,
    pub treble_db: f32,
}

impl EqualizerBands {
    pub fn new(bass_db: f32, mid_db: f32, treble_db: f32) -> Self {
        Self {
            bass_db: clamp_db(bass_db),
            mid_db: clamp_db(mid_db),
            treble_db: clamp_db(treble_db),
        }
    }

    pub fn is_flat(self) -> bool {
        self.bass_db.abs() < 0.05 && self.mid_db.abs() < 0.05 && self.treble_db.abs() < 0.05
    }
}

fn clamp_db(val: f32) -> f32 {
    if val.is_finite() {
        val.clamp(-MAX_EQ_DB, MAX_EQ_DB)
    } else {
        0.0
    }
}

/// Active audio filter configuration for a guild session.
///
/// When `preset == Off` and no non-flat custom EQ is set, playback bypasses FFmpeg
/// completely for zero extra CPU and memory overhead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioFilterConfig {
    pub preset: AudioFilterPreset,
    pub custom_eq: Option<EqualizerBands>,
}

impl AudioFilterConfig {
    pub const fn off() -> Self {
        Self {
            preset: AudioFilterPreset::Off,
            custom_eq: None,
        }
    }

    pub const fn with_preset(preset: AudioFilterPreset) -> Self {
        Self {
            preset,
            custom_eq: None,
        }
    }

    pub fn is_active(self) -> bool {
        self.preset != AudioFilterPreset::Off || self.custom_eq.is_some_and(|eq| !eq.is_flat())
    }

    /// Returns the validated FFmpeg `-af` filter graph, or `None` when no filter is active.
    pub fn ffmpeg_filter_graph(self) -> Option<String> {
        let mut stages: Vec<String> = Vec::new();

        match self.preset {
            AudioFilterPreset::Off => {}
            AudioFilterPreset::BassBoost => {
                stages.push("equalizer=f=100:width_type=h:width=200:g=6".to_owned());
            }
            AudioFilterPreset::TrebleBoost => {
                stages.push("equalizer=f=8000:width_type=h:width=4000:g=6".to_owned());
            }
            AudioFilterPreset::Nightcore => {
                stages.push("asetrate=48000*1.25,aresample=48000,atempo=1.0".to_owned());
            }
            AudioFilterPreset::Slowed => {
                stages.push("asetrate=48000*0.85,aresample=48000,atempo=1.0".to_owned());
            }
            AudioFilterPreset::Normalize => {
                stages.push("dynaudnorm=f=150:g=15".to_owned());
            }
        }

        if let Some(eq) = self.custom_eq {
            let bass = clamp_db(eq.bass_db);
            let mid = clamp_db(eq.mid_db);
            let treble = clamp_db(eq.treble_db);
            if bass.abs() >= 0.05 {
                stages.push(format!(
                    "equalizer=f=100:width_type=h:width=200:g={bass:.1}"
                ));
            }
            if mid.abs() >= 0.05 {
                stages.push(format!(
                    "equalizer=f=1000:width_type=h:width=800:g={mid:.1}"
                ));
            }
            if treble.abs() >= 0.05 {
                stages.push(format!(
                    "equalizer=f=8000:width_type=h:width=4000:g={treble:.1}"
                ));
            }
        }

        if stages.is_empty() {
            None
        } else {
            Some(stages.join(","))
        }
    }
}

/// Applies an FFmpeg `-af` filter graph to a local audio file and returns 48 kHz stereo
/// signed 16-bit PCM bytes (`s16le`).
///
/// Uses `kill_on_drop(true)` and a strict timeout so stuck child processes never leak.
pub async fn apply_ffmpeg_filter_to_pcm(
    ffmpeg_path: &str,
    input_path: &Path,
    filter_graph: &str,
) -> Result<Vec<u8>, MarinError> {
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(input_path)
        .args([
            "-af",
            filter_graph,
            "-f",
            "s16le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let output = tokio::time::timeout(FFMPEG_FILTER_TIMEOUT, cmd.output())
        .await
        .map_err(|_| MarinError::Internal("ffmpeg filter processing timed out".into()))?
        .map_err(|err| MarinError::Internal(format!("failed to invoke ffmpeg: {err}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(MarinError::Internal(format!(
            "ffmpeg filter failed ({}): {}",
            output.status,
            stderr.trim()
        )));
    }

    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture::generate_test_wav_bytes;

    #[test]
    fn inactive_filter_returns_none() {
        assert!(!AudioFilterConfig::off().is_active());
        assert_eq!(AudioFilterConfig::off().ffmpeg_filter_graph(), None);

        let flat_eq = AudioFilterConfig {
            preset: AudioFilterPreset::Off,
            custom_eq: Some(EqualizerBands::new(0.0, 0.0, 0.0)),
        };
        assert!(!flat_eq.is_active());
        assert_eq!(flat_eq.ffmpeg_filter_graph(), None);
    }

    #[test]
    fn clamps_eq_values_and_builds_graph() {
        let eq = EqualizerBands::new(50.0, -50.0, f32::NAN);
        assert!((eq.bass_db - 12.0).abs() < f32::EPSILON);
        assert!((eq.mid_db - (-12.0)).abs() < f32::EPSILON);
        assert!((eq.treble_db - 0.0).abs() < f32::EPSILON);

        let cfg = AudioFilterConfig {
            preset: AudioFilterPreset::BassBoost,
            custom_eq: Some(EqualizerBands::new(3.0, -2.0, 4.0)),
        };
        let graph = cfg.ffmpeg_filter_graph().expect("filter graph");
        assert!(graph.contains("g=6"));
        assert!(graph.contains("g=3.0"));
        assert!(graph.contains("g=-2.0"));
        assert!(graph.contains("g=4.0"));
    }

    #[tokio::test]
    async fn real_ffmpeg_executes_every_filter_preset() {
        let tmp_path =
            std::env::temp_dir().join(format!("marin_filter_test_{}.wav", std::process::id()));
        let wav = generate_test_wav_bytes(440.0, 250);
        tokio::fs::write(&tmp_path, &wav)
            .await
            .expect("write test wav");

        let configs = [
            AudioFilterConfig::with_preset(AudioFilterPreset::BassBoost),
            AudioFilterConfig::with_preset(AudioFilterPreset::TrebleBoost),
            AudioFilterConfig::with_preset(AudioFilterPreset::Nightcore),
            AudioFilterConfig::with_preset(AudioFilterPreset::Slowed),
            AudioFilterConfig::with_preset(AudioFilterPreset::Normalize),
            AudioFilterConfig {
                preset: AudioFilterPreset::Off,
                custom_eq: Some(EqualizerBands::new(4.0, -2.0, 3.0)),
            },
        ];

        for cfg in configs {
            let graph = cfg.ffmpeg_filter_graph().expect("active graph");
            let pcm = apply_ffmpeg_filter_to_pcm("ffmpeg", &tmp_path, &graph)
                .await
                .unwrap_or_else(|err| panic!("ffmpeg failed for {cfg:?}: {err}"));
            assert!(
                !pcm.is_empty(),
                "expected non-empty filtered PCM for {cfg:?}"
            );
        }

        let _ = tokio::fs::remove_file(&tmp_path).await;
    }
}
