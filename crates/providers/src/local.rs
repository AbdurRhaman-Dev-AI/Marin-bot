use std::path::{Path, PathBuf};

use chrono::Utc;
use marin_audio::probe_audio_duration_ms;
use marin_common::{sanitize_display_text, MarinError, Track, TrackId, TrackSourceKind, UserId};

const ALLOWED_LOCAL_EXTENSIONS: [&str; 7] = ["wav", "mp3", "flac", "ogg", "opus", "m4a", "aac"];

/// Provider for user-permitted local audio files inside a strictly confined directory.
#[derive(Debug, Clone)]
pub struct LocalAudioProvider {
    allowed_dir: PathBuf,
}

impl LocalAudioProvider {
    pub fn new(allowed_dir: PathBuf) -> Self {
        Self { allowed_dir }
    }

    pub fn resolve_relative(
        &self,
        relative_path: &str,
        requested_by: UserId,
    ) -> Result<Track, MarinError> {
        if relative_path.is_empty()
            || relative_path.starts_with('/')
            || relative_path.starts_with('\\')
            || relative_path.contains(':')
            || relative_path.contains('\0')
            || relative_path.split(['/', '\\']).any(|seg| seg == "..")
        {
            return Err(MarinError::InvalidInput(
                "local path must stay inside the configured audio directory".into(),
            ));
        }

        let canonical_base = self.allowed_dir.canonicalize().map_err(|err| {
            MarinError::Config(format!("allowed local audio directory unavailable: {err}"))
        })?;
        let candidate = canonical_base.join(relative_path);
        let canonical_target = candidate
            .canonicalize()
            .map_err(|_| MarinError::NotFound("local audio file not found".into()))?;

        if !canonical_target.starts_with(&canonical_base) || !canonical_target.is_file() {
            return Err(MarinError::Forbidden(
                "access outside configured local audio directory is denied".into(),
            ));
        }

        validate_extension(&canonical_target)?;
        let duration_ms = probe_audio_duration_ms(&canonical_target)?;
        let title = canonical_target
            .file_stem()
            .and_then(|s| s.to_str())
            .map_or_else(
                || "Local Track".to_owned(),
                |s| sanitize_display_text(s, 120),
            );

        let path_string = canonical_target.to_string_lossy().into_owned();
        Ok(Track {
            id: TrackId::new(),
            title,
            artist: "Local Audio".to_owned(),
            duration_ms,
            thumbnail_url: None,
            source_url: path_string.clone(),
            stream_url: Some(path_string),
            source_kind: TrackSourceKind::LocalFile,
            playable: true,
            unavailability_reason: None,
            requested_by,
            added_at: Utc::now(),
        })
    }
}

fn validate_extension(path: &Path) -> Result<(), MarinError> {
    let valid = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ALLOWED_LOCAL_EXTENSIONS
                .iter()
                .any(|allowed| ext.eq_ignore_ascii_case(allowed))
        });
    if valid {
        Ok(())
    } else {
        Err(MarinError::AudioUnsupported(
            "unsupported local audio file extension".into(),
        ))
    }
}
