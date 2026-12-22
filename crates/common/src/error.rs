use thiserror::Error;

/// Unified application error type for MARIN BOT.
///
/// Internal variants may contain diagnostic context for server logs.
/// Always send [`Self::user_message`] to ordinary Discord users so internal
/// details, credentials, and stack traces are never exposed.
#[derive(Debug, Error)]
pub enum MarinError {
    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("unauthorized: {0}")]
    Unauthorized(String),

    #[error("forbidden: {0}")]
    Forbidden(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error("rate limited; retry after {retry_after_secs}s")]
    RateLimited { retry_after_secs: u64 },

    #[error("queue is full (max {max_size} tracks)")]
    QueueFull { max_size: usize },

    #[error("provider unavailable ({provider}): {reason}")]
    ProviderUnavailable { provider: String, reason: String },

    #[error("audio playback unsupported: {0}")]
    AudioUnsupported(String),

    #[error("voice connection error: {0}")]
    VoiceConnection(String),

    #[error("database error: {0}")]
    Database(String),

    #[error("configuration error: {0}")]
    Config(String),

    #[error("internal error: {0}")]
    Internal(String),
}

impl MarinError {
    /// Returns a safe, actionable message suitable for displaying to Discord users.
    /// Never includes raw internal error strings, credentials, or stack traces.
    pub fn user_message(&self) -> String {
        match self {
            Self::InvalidInput(_) => {
                "That request could not be processed because the input was invalid. Please check your command arguments and try again.".to_owned()
            }
            Self::Unauthorized(_) => {
                "You need to be authenticated or in the right voice channel to perform this action.".to_owned()
            }
            Self::Forbidden(_) => {
                "You do not have permission to perform this action in this server.".to_owned()
            }
            Self::NotFound(_) => {
                "The requested track, playlist, or resource could not be found.".to_owned()
            }
            Self::RateLimited { retry_after_secs } => {
                format!("You are doing that too fast. Please wait {retry_after_secs} second(s) and try again.")
            }
            Self::QueueFull { max_size } => {
                format!("The queue is full (maximum {max_size} tracks). Remove some tracks or wait for playback to continue.")
            }
            Self::ProviderUnavailable { .. } => {
                "The music provider is temporarily unavailable. Please try again in a moment.".to_owned()
            }
            Self::AudioUnsupported(reason) => {
                if reason.trim().is_empty() {
                    "This track's metadata is available, but its audio cannot be streamed directly through an authorized audio source.".to_owned()
                } else {
                    reason.clone()
                }
            }
            Self::VoiceConnection(_) => {
                "MARIN BOT could not connect to the voice channel. Please verify voice permissions and try again.".to_owned()
            }
            Self::Database(_) => {
                "Storage is temporarily unavailable. Please try again shortly.".to_owned()
            }
            Self::Config(_) | Self::Internal(_) => {
                "An unexpected internal error occurred. Please try again later.".to_owned()
            }
        }
    }

    /// Returns `true` when retrying the operation after a short backoff may succeed.
    pub const fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. }
                | Self::ProviderUnavailable { .. }
                | Self::VoiceConnection(_)
                | Self::Database(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_message_never_leaks_internal_details() {
        let db_err = MarinError::Database("mongodb://admin:s3cr3t@10.0.0.5:27017 timeout".into());
        let msg = db_err.user_message();
        assert!(!msg.contains("s3cr3t"));
        assert!(!msg.contains("10.0.0.5"));
        assert!(!msg.contains("mongodb://"));

        let internal_err = MarinError::Internal("panic at secret_module.rs:42 token=xyz".into());
        let msg = internal_err.user_message();
        assert!(!msg.contains("secret_module"));
        assert!(!msg.contains("token=xyz"));

        let provider_err = MarinError::ProviderUnavailable {
            provider: "youtube".into(),
            reason: "API key AIzaSySecretKey quota exceeded".into(),
        };
        assert!(!provider_err.user_message().contains("AIzaSySecretKey"));
    }

    #[test]
    fn retryable_classification() {
        assert!(MarinError::RateLimited {
            retry_after_secs: 3
        }
        .is_retryable());
        assert!(MarinError::Database("conn reset".into()).is_retryable());
        assert!(MarinError::VoiceConnection("udp drop".into()).is_retryable());
        assert!(MarinError::ProviderUnavailable {
            provider: "jamendo".into(),
            reason: "503".into()
        }
        .is_retryable());

        assert!(!MarinError::InvalidInput("bad url".into()).is_retryable());
        assert!(!MarinError::Forbidden("missing dj role".into()).is_retryable());
        assert!(!MarinError::QueueFull { max_size: 100 }.is_retryable());
        assert!(!MarinError::AudioUnsupported("metadata only".into()).is_retryable());
    }

    #[test]
    fn audio_unsupported_preserves_safe_message() {
        let specific = MarinError::AudioUnsupported(
            "YouTube audio playback is not permitted. Try searching by song name instead.".into(),
        );
        assert_eq!(
            specific.user_message(),
            "YouTube audio playback is not permitted. Try searching by song name instead."
        );

        let empty = MarinError::AudioUnsupported("   ".into());
        assert_eq!(
            empty.user_message(),
            "This track's metadata is available, but its audio cannot be streamed directly through an authorized audio source."
        );
    }
}
