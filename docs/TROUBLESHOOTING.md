# Troubleshooting

## Bot fails on startup: `DISCORD_TOKEN is required`
Copy `.env.example` to `.env` and add a valid bot token from the Discord Developer Portal. Verify with `cargo run --release -p marin-bot -- --check-config`.

## YouTube playlist imports but does not play audio
This is intentional and required for legal compliance: the YouTube Data API v3 provides metadata only and does not authorize audio extraction. Play tracks via direct authorized audio URLs, confined local audio files (`local:<path>`), Audius, or Jamendo.

## MongoDB unavailable warning at startup
If `MONGODB_URI` is unreachable, MARIN BOT logs a warning, increments `db_errors` in `/metrics`, and automatically falls back to `InMemoryStore` so playback stays online. Check network access, IP allowlists (Atlas), and URI syntax when persistence is desired.

## Audio filters fail or return error
Ensure `ffmpeg` is installed and accessible on `PATH`, or set `FFMPEG_PATH=/full/path/to/ffmpeg` in `.env`. Standard unfiltered playback uses Symphonia directly and does not require FFmpeg.

## Bot cannot join or speak in a voice channel
Verify the bot has **View Channel**, **Connect**, and **Speak** permissions in the target voice channel, and ensure the bot binary was built with Songbird `0.6.1+` (required for Discord's mandatory DAVE/E2EE voice protocol).

## Low disk space on Windows (`C:`)
Keep `RUSTUP_HOME`, `CARGO_HOME`, `TEMP`, and `TMP` pointed at a secondary drive (e.g., `D:\dev\...`).
