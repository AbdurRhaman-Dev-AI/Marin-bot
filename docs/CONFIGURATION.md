# Configuration Reference

Copy `.env.example` to `.env` and customize values. Never commit `.env` to git.

| Variable | Default | Validation / Notes |
| :--- | :--- | :--- |
| `DISCORD_TOKEN` | *(required)* | Required to connect to Discord; optional for `--check-config` / `--demo`. |
| `DISCORD_APPLICATION_ID` | unset | Optional Discord application ID (`u64`). |
| `DISCORD_DEV_GUILD_ID` | unset | Optional guild ID for instant slash-command sync during development. |
| `MONGODB_URI` | `mongodb://127.0.0.1:27017` | Connection string (Atlas or self-hosted). Redacted in logs/debug. |
| `MONGODB_DATABASE` | `marin_bot` | Non-empty MongoDB database name. |
| `YOUTUBE_API_KEY` | unset | Optional YouTube Data API v3 key (metadata & playlist import only). |
| `JAMENDO_CLIENT_ID` | unset | Optional Jamendo API client ID for Creative Commons audio & autoplay. |
| `AUDIUS_APP_NAME` | `marin-bot` | Non-empty app identifier for Audius open catalog API. |
| `ALLOWED_LOCAL_AUDIO_DIR` | unset | Optional directory confining `local:<path>` audio files. |
| `FFMPEG_PATH` | `ffmpeg` | Non-empty path/name for FFmpeg binary (used only when filters are active). |
| `DEFAULT_VOLUME` | `80` | `0..=200`. |
| `MAX_QUEUE_SIZE` | `1000` | `1..=10000`. |
| `MAX_PLAYLIST_IMPORT_TRACKS` | `500` | `1..=5000`. |
| `IDLE_DISCONNECT_SECS` | `300` | `>= 10`. |
| `ALLOW_24_7_MODE` | `false` | Allows guild sessions to disable idle disconnect. |
| `COMMAND_COOLDOWN_SECS` | `2` | `0..=300`. |
| `ENABLE_HISTORY` | `true` | Toggle playback history persistence. |
| `ENABLE_STATS` | `true` | Toggle server statistics aggregation. |
| `HISTORY_RETENTION_DAYS` | `30` | `1..=365` (applied via MongoDB TTL index). |
| `DEFAULT_LOCALE` | `en` | `en` (English) or `bn` (Bengali). |
| `RUST_LOG` | `info,marin_bot=debug,marin_monitoring=info` | Standard tracing `EnvFilter`. |
| `LOG_FORMAT` | `pretty` | `pretty`, `compact`, or `json`. |
| `HEALTH_ENABLED` | `true` | Enable Axum `/health`, `/ready`, and `/metrics` server. |
| `HEALTH_BIND_ADDR` | `127.0.0.1:8080` | Valid `SocketAddr`. Keep `127.0.0.1` unless behind a reverse proxy. |
