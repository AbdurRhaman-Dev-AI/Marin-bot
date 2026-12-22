//! Typed environment configuration and validation for MARIN BOT.

use std::collections::HashMap;
use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;

use marin_common::{Locale, MarinError, SecretString};
use serde::{Deserialize, Serialize};

/// Structured log output format.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogFormat {
    #[default]
    Pretty,
    Compact,
    Json,
}

impl FromStr for LogFormat {
    type Err = MarinError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pretty" => Ok(Self::Pretty),
            "compact" => Ok(Self::Compact),
            "json" => Ok(Self::Json),
            other => Err(MarinError::Config(format!(
                "invalid LOG_FORMAT '{other}'; expected pretty, compact, or json"
            ))),
        }
    }
}

/// Discord integration configuration.
#[derive(Debug, Clone)]
pub struct DiscordConfig {
    pub token: SecretString,
    pub application_id: Option<u64>,
    pub dev_guild_id: Option<u64>,
}

/// MongoDB persistence configuration.
#[derive(Debug, Clone)]
pub struct DatabaseConfig {
    pub uri: SecretString,
    pub database_name: String,
}

/// Metadata and authorized audio provider configuration.
#[derive(Debug, Clone)]
pub struct ProvidersConfig {
    pub youtube_api_key: Option<SecretString>,
    pub spotify_client_id: Option<SecretString>,
    pub spotify_client_secret: Option<SecretString>,
    pub jamendo_client_id: Option<SecretString>,
    pub audius_app_name: String,
    pub allowed_local_audio_dir: Option<PathBuf>,
    pub ffmpeg_path: String,
}

/// Playback defaults and resource bounds.
#[derive(Debug, Clone)]
pub struct PlaybackConfig {
    pub default_volume: u8,
    pub max_queue_size: usize,
    pub max_playlist_import_tracks: usize,
    pub idle_disconnect_secs: u64,
    pub allow_24_7_mode: bool,
    pub enable_history: bool,
    pub enable_stats: bool,
    pub history_retention_days: u32,
    pub default_locale: Locale,
}

/// Abuse prevention and rate-limit settings.
#[derive(Debug, Clone)]
pub struct SecurityConfig {
    pub command_cooldown_secs: u64,
}

/// Logging and health-endpoint configuration.
#[derive(Debug, Clone)]
pub struct MonitoringConfig {
    pub log_filter: String,
    pub log_format: LogFormat,
    pub health_enabled: bool,
    pub health_bind_addr: SocketAddr,
}

/// Top-level validated application configuration.
#[derive(Debug, Clone)]
pub struct AppConfig {
    pub discord: DiscordConfig,
    pub database: DatabaseConfig,
    pub providers: ProvidersConfig,
    pub playback: PlaybackConfig,
    pub security: SecurityConfig,
    pub monitoring: MonitoringConfig,
}

impl AppConfig {
    /// Loads configuration from an optional `.env` file and process environment variables.
    pub fn from_env() -> Result<Self, MarinError> {
        let _ = dotenvy::dotenv();
        Self::from_lookup(|key| env::var(key).ok())
    }

    /// Loads configuration deterministically from a key-value map (ideal for unit tests).
    pub fn from_map<S: std::hash::BuildHasher>(
        map: &HashMap<String, String, S>,
    ) -> Result<Self, MarinError> {
        Self::from_lookup(|key| map.get(key).cloned())
    }

    fn from_lookup<F>(lookup: F) -> Result<Self, MarinError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let get = |key: &str| {
            lookup(key).and_then(|value| {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_owned())
                }
            })
        };

        let discord = DiscordConfig {
            token: SecretString::new(get("DISCORD_TOKEN").unwrap_or_default()),
            application_id: parse_opt(&get, "DISCORD_APPLICATION_ID")?,
            dev_guild_id: parse_opt(&get, "DISCORD_DEV_GUILD_ID")?,
        };

        let database = DatabaseConfig {
            uri: SecretString::new(
                get("MONGODB_URI").unwrap_or_else(|| "mongodb://127.0.0.1:27017".to_owned()),
            ),
            database_name: get("MONGODB_DATABASE").unwrap_or_else(|| "marin_bot".to_owned()),
        };

        let providers = ProvidersConfig {
            youtube_api_key: get("YOUTUBE_API_KEY").map(SecretString::new),
            spotify_client_id: get("SPOTIFY_CLIENT_ID").map(SecretString::new),
            spotify_client_secret: get("SPOTIFY_CLIENT_SECRET").map(SecretString::new),
            jamendo_client_id: get("JAMENDO_CLIENT_ID").map(SecretString::new),
            audius_app_name: get("AUDIUS_APP_NAME").unwrap_or_else(|| "marin-bot".to_owned()),
            allowed_local_audio_dir: get("ALLOWED_LOCAL_AUDIO_DIR").map(PathBuf::from),
            ffmpeg_path: get("FFMPEG_PATH").unwrap_or_else(|| "ffmpeg".to_owned()),
        };

        let playback = PlaybackConfig {
            default_volume: parse_or_default(&get, "DEFAULT_VOLUME", 80)?,
            max_queue_size: parse_or_default(&get, "MAX_QUEUE_SIZE", 1_000)?,
            max_playlist_import_tracks: parse_or_default(&get, "MAX_PLAYLIST_IMPORT_TRACKS", 500)?,
            idle_disconnect_secs: parse_or_default(&get, "IDLE_DISCONNECT_SECS", 300)?,
            allow_24_7_mode: parse_bool_or_default(&get, "ALLOW_24_7_MODE", false)?,
            enable_history: parse_bool_or_default(&get, "ENABLE_HISTORY", true)?,
            enable_stats: parse_bool_or_default(&get, "ENABLE_STATS", true)?,
            history_retention_days: parse_or_default(&get, "HISTORY_RETENTION_DAYS", 30)?,
            default_locale: parse_or_default(&get, "DEFAULT_LOCALE", Locale::En)?,
        };

        let security = SecurityConfig {
            command_cooldown_secs: parse_or_default(&get, "COMMAND_COOLDOWN_SECS", 2)?,
        };

        let health_bind_raw =
            get("HEALTH_BIND_ADDR").unwrap_or_else(|| "127.0.0.1:8080".to_owned());
        let health_bind_addr = health_bind_raw.parse::<SocketAddr>().map_err(|err| {
            MarinError::Config(format!(
                "invalid HEALTH_BIND_ADDR '{health_bind_raw}': {err}"
            ))
        })?;

        let monitoring = MonitoringConfig {
            log_filter: get("RUST_LOG")
                .unwrap_or_else(|| "info,marin_bot=debug,marin_monitoring=info".to_owned()),
            log_format: parse_or_default(&get, "LOG_FORMAT", LogFormat::Pretty)?,
            health_enabled: parse_bool_or_default(&get, "HEALTH_ENABLED", true)?,
            health_bind_addr,
        };

        Ok(Self {
            discord,
            database,
            providers,
            playback,
            security,
            monitoring,
        })
    }

    /// Validates all configuration bounds and optional requirements.
    pub fn validate(&self, require_discord_token: bool) -> Result<(), MarinError> {
        if require_discord_token && self.discord.token.is_empty() {
            return Err(MarinError::Config(
                "DISCORD_TOKEN is required to connect to Discord".into(),
            ));
        }

        if self.database.database_name.trim().is_empty() {
            return Err(MarinError::Config(
                "MONGODB_DATABASE cannot be empty".into(),
            ));
        }

        if self.playback.default_volume > 200 {
            return Err(MarinError::Config(
                "DEFAULT_VOLUME must be between 0 and 200".into(),
            ));
        }

        if !(1..=10_000).contains(&self.playback.max_queue_size) {
            return Err(MarinError::Config(
                "MAX_QUEUE_SIZE must be between 1 and 10000".into(),
            ));
        }

        if !(1..=5_000).contains(&self.playback.max_playlist_import_tracks) {
            return Err(MarinError::Config(
                "MAX_PLAYLIST_IMPORT_TRACKS must be between 1 and 5000".into(),
            ));
        }

        if self.playback.idle_disconnect_secs < 10 {
            return Err(MarinError::Config(
                "IDLE_DISCONNECT_SECS must be at least 10 seconds".into(),
            ));
        }

        if !(1..=365).contains(&self.playback.history_retention_days) {
            return Err(MarinError::Config(
                "HISTORY_RETENTION_DAYS must be between 1 and 365".into(),
            ));
        }

        if self.security.command_cooldown_secs > 300 {
            return Err(MarinError::Config(
                "COMMAND_COOLDOWN_SECS must be between 0 and 300".into(),
            ));
        }

        if self.providers.audius_app_name.trim().is_empty() {
            return Err(MarinError::Config("AUDIUS_APP_NAME cannot be empty".into()));
        }

        if self.providers.ffmpeg_path.trim().is_empty() {
            return Err(MarinError::Config("FFMPEG_PATH cannot be empty".into()));
        }

        Ok(())
    }

    /// Returns a human-readable, secret-free summary of active configuration.
    pub fn sanitized_summary(&self) -> String {
        format!(
            "discord_token_set={}, app_id={:?}, dev_guild_id={:?}, db_name={}, \
             youtube_meta_enabled={}, spotify_meta_enabled={}, jamendo_enabled={}, audius_app={}, \
             default_volume={}, max_queue_size={}, max_playlist_import={}, \
             idle_disconnect_secs={}, allow_24_7={}, cooldown_secs={}, \
             history={}, stats={}, retention_days={}, locale={}, \
             log_format={:?}, health_enabled={}, health_bind_addr={}",
            !self.discord.token.is_empty(),
            self.discord.application_id,
            self.discord.dev_guild_id,
            self.database.database_name,
            self.providers.youtube_api_key.is_some(),
            self.providers.spotify_client_id.is_some()
                && self.providers.spotify_client_secret.is_some(),
            self.providers.jamendo_client_id.is_some(),
            self.providers.audius_app_name,
            self.playback.default_volume,
            self.playback.max_queue_size,
            self.playback.max_playlist_import_tracks,
            self.playback.idle_disconnect_secs,
            self.playback.allow_24_7_mode,
            self.security.command_cooldown_secs,
            self.playback.enable_history,
            self.playback.enable_stats,
            self.playback.history_retention_days,
            self.playback.default_locale,
            self.monitoring.log_format,
            self.monitoring.health_enabled,
            self.monitoring.health_bind_addr,
        )
    }
}

fn parse_opt<T, F>(get: &F, key: &str) -> Result<Option<T>, MarinError>
where
    T: FromStr,
    T::Err: std::fmt::Display,
    F: Fn(&str) -> Option<String>,
{
    match get(key) {
        Some(raw) => raw
            .parse::<T>()
            .map(Some)
            .map_err(|err| MarinError::Config(format!("invalid {key}='{raw}': {err}"))),
        None => Ok(None),
    }
}

fn parse_or_default<T, F>(get: &F, key: &str, default: T) -> Result<T, MarinError>
where
    T: FromStr,
    T::Err: std::fmt::Display,
    F: Fn(&str) -> Option<String>,
{
    match get(key) {
        Some(raw) => raw
            .parse::<T>()
            .map_err(|err| MarinError::Config(format!("invalid {key}='{raw}': {err}"))),
        None => Ok(default),
    }
}

fn parse_bool_or_default<F>(get: &F, key: &str, default: bool) -> Result<bool, MarinError>
where
    F: Fn(&str) -> Option<String>,
{
    match get(key) {
        Some(raw) => match raw.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => Err(MarinError::Config(format!(
                "invalid boolean for {key}='{raw}'"
            ))),
        },
        None => Ok(default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_map() -> HashMap<String, String> {
        HashMap::from([
            ("DISCORD_TOKEN".to_owned(), "fake-discord-secret".to_owned()),
            ("DISCORD_APPLICATION_ID".to_owned(), "111222333".to_owned()),
            ("DISCORD_DEV_GUILD_ID".to_owned(), "444555666".to_owned()),
            (
                "MONGODB_URI".to_owned(),
                "mongodb+srv://user:dbpass@cluster.example.net".to_owned(),
            ),
            ("MONGODB_DATABASE".to_owned(), "marin_prod".to_owned()),
            ("YOUTUBE_API_KEY".to_owned(), "yt-secret-key".to_owned()),
            ("JAMENDO_CLIENT_ID".to_owned(), "jamendo-secret".to_owned()),
            ("DEFAULT_VOLUME".to_owned(), "65".to_owned()),
            ("MAX_QUEUE_SIZE".to_owned(), "500".to_owned()),
            ("MAX_PLAYLIST_IMPORT_TRACKS".to_owned(), "250".to_owned()),
            ("IDLE_DISCONNECT_SECS".to_owned(), "180".to_owned()),
            ("ALLOW_24_7_MODE".to_owned(), "true".to_owned()),
            ("ENABLE_HISTORY".to_owned(), "false".to_owned()),
            ("ENABLE_STATS".to_owned(), "true".to_owned()),
            ("HISTORY_RETENTION_DAYS".to_owned(), "90".to_owned()),
            ("DEFAULT_LOCALE".to_owned(), "bn".to_owned()),
            ("COMMAND_COOLDOWN_SECS".to_owned(), "5".to_owned()),
            ("LOG_FORMAT".to_owned(), "json".to_owned()),
            ("HEALTH_ENABLED".to_owned(), "false".to_owned()),
            ("HEALTH_BIND_ADDR".to_owned(), "0.0.0.0:9090".to_owned()),
        ])
    }

    #[test]
    fn loads_defaults_when_empty() {
        let cfg = AppConfig::from_map(&HashMap::new()).expect("defaults should parse");
        cfg.validate(false).expect("valid without token");
        assert!(cfg.validate(true).is_err());
        assert_eq!(cfg.playback.default_volume, 80);
        assert_eq!(cfg.playback.max_queue_size, 1_000);
        assert_eq!(cfg.playback.max_playlist_import_tracks, 500);
        assert_eq!(cfg.playback.default_locale, Locale::En);
        assert_eq!(cfg.database.database_name, "marin_bot");
        assert_eq!(cfg.monitoring.log_format, LogFormat::Pretty);
        assert_eq!(
            cfg.monitoring.health_bind_addr,
            "127.0.0.1:8080".parse::<SocketAddr>().expect("addr")
        );
    }

    #[test]
    fn loads_custom_map_and_redacts_secrets_in_debug() {
        let cfg = AppConfig::from_map(&sample_map()).expect("custom map should parse");
        cfg.validate(true).expect("custom config should validate");

        assert_eq!(cfg.discord.application_id, Some(111_222_333));
        assert_eq!(cfg.discord.dev_guild_id, Some(444_555_666));
        assert_eq!(cfg.playback.default_volume, 65);
        assert_eq!(cfg.playback.default_locale, Locale::Bn);
        assert!(cfg.playback.allow_24_7_mode);
        assert!(!cfg.playback.enable_history);
        assert_eq!(cfg.monitoring.log_format, LogFormat::Json);
        assert!(!cfg.monitoring.health_enabled);

        let debug = format!("{cfg:?}");
        assert!(debug.contains("[REDACTED]"));
        for secret in [
            "fake-discord-secret",
            "dbpass",
            "yt-secret-key",
            "jamendo-secret",
        ] {
            assert!(
                !debug.contains(secret),
                "debug output leaked secret: {secret}"
            );
            assert!(
                !cfg.sanitized_summary().contains(secret),
                "summary leaked secret: {secret}"
            );
        }
    }

    #[test]
    fn rejects_invalid_bounds_and_addresses() {
        let mut bad_vol = sample_map();
        bad_vol.insert("DEFAULT_VOLUME".to_owned(), "201".to_owned());
        assert!(AppConfig::from_map(&bad_vol)
            .expect("parse")
            .validate(true)
            .is_err());

        let mut bad_queue = sample_map();
        bad_queue.insert("MAX_QUEUE_SIZE".to_owned(), "0".to_owned());
        assert!(AppConfig::from_map(&bad_queue)
            .expect("parse")
            .validate(true)
            .is_err());

        let mut bad_playlist = sample_map();
        bad_playlist.insert("MAX_PLAYLIST_IMPORT_TRACKS".to_owned(), "5001".to_owned());
        assert!(AppConfig::from_map(&bad_playlist)
            .expect("parse")
            .validate(true)
            .is_err());

        let mut bad_idle = sample_map();
        bad_idle.insert("IDLE_DISCONNECT_SECS".to_owned(), "5".to_owned());
        assert!(AppConfig::from_map(&bad_idle)
            .expect("parse")
            .validate(true)
            .is_err());

        let mut bad_cooldown = sample_map();
        bad_cooldown.insert("COMMAND_COOLDOWN_SECS".to_owned(), "301".to_owned());
        assert!(AppConfig::from_map(&bad_cooldown)
            .expect("parse")
            .validate(true)
            .is_err());

        let mut bad_addr = sample_map();
        bad_addr.insert("HEALTH_BIND_ADDR".to_owned(), "not-an-addr".to_owned());
        assert!(AppConfig::from_map(&bad_addr).is_err());
    }
}
