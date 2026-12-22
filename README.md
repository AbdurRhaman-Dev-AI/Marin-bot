# MARIN BOT

Production-grade, lightweight, open-source Discord music bot written in **Rust**.

MARIN BOT is engineered as a fast, modular, multi-server Discord music application featuring strict separation between **metadata providers** and **authorized audio playback providers**, Discord DAVE/E2EE voice encryption via Songbird, isolated per-guild queues and sessions, interactive button controls, MongoDB persistence with safe in-memory fallback, and Linux VPS deployment readiness.

## Key Features

- **11-Crate Modular Rust Workspace:** `#![forbid(unsafe_code)]`, strict Clippy pedantic linting (`-D warnings`), Tokio async runtime.
- **Legal & Provider Separation:** Metadata-only imports (YouTube Data API v3 playlists & videos with full pagination, unavailable/private tracking, and progress events) are cleanly separated from authorized audio playback (direct public audio URLs, confined local permitted audio files, Audius, and Jamendo).
- **Voice Reliability & Discord E2EE:** `songbird 0.6.1` with native `davey` DAVE/MLS encryption, `opus2`, Symphonia native decoding (zero FFmpeg overhead when filters are off), and bounded exponential-backoff reconnection.
- **Optional FFmpeg Audio Filters:** `Bass Boost`, `Treble Boost`, `Nightcore`, `Slowed`, `Volume Normalize`, and custom 3-band EQ — spawned only when enabled and reaped automatically on drop.
- **28 Clash-Free `/m...` Slash Commands & Interactive Player UI:** Short, unique commands (`/mplay`, `/mskip`, `/mnow`, `/mhelp`, etc.) with reactive deferred responses so other bots never steal commands or cause timeouts. Now Playing embeds with 7 live buttons (`Previous`, `Pause`/`Resume`, `Skip`, `Stop`, `Shuffle`, `Repeat`, `Queue`), paginated queues, `/mnext`, shuffle, repeat modes, autoplay via authorized recommendations, `/mdj`, `/mvoteskip`, `/mvotestop`, saved personal & server playlists, history, and stats.
- **Security by Default:** `SecretString` redaction (`[REDACTED]`), SSRF-blocking URL validation, path-traversal blocking for local files, safe user-facing errors, privacy opt-out for playback history, and bounded queues/imports/cooldowns.
- **English & Bengali Localization Foundation:** Ready for English (`en`) and Bengali (`bn`) locales.

## Quick Start

```bash
cp .env.example .env
# Add your DISCORD_TOKEN (and optional MONGODB_URI, YOUTUBE_API_KEY, etc.)

# Validate configuration without connecting to Discord
cargo run --release -p marin-bot -- --check-config

# Run the self-contained live end-to-end demo (health server, Symphonia, FFmpeg, 2 guilds)
cargo run --release -p marin-bot -- --demo

# Start the live Discord bot
cargo run --release -p marin-bot
```

## Documentation

| Document | Description |
| :--- | :--- |
| [INSTALLATION.md](docs/INSTALLATION.md) | Prerequisites for Windows & Linux, Discord app setup |
| [DEVELOPMENT.md](docs/DEVELOPMENT.md) | Workspace layout, workflow, coding conventions |
| [ARCHITECTURE.md](docs/ARCHITECTURE.md) | System diagram, crate responsibilities, future dashboard design |
| [COMMANDS.md](docs/COMMANDS.md) | All 27 slash commands, subcommands, permissions, buttons |
| [CONFIGURATION.md](docs/CONFIGURATION.md) | Complete `.env` reference & validation rules |
| [DEPLOYMENT.md](docs/DEPLOYMENT.md) | Hostinger Linux VPS, Docker, `systemd`, Minecraft co-hosting, backups |
| [SECURITY.md](docs/SECURITY.md) | Secret handling, SSRF/path protection, privacy & auditing |
| [TESTING.md](docs/TESTING.md) | Test breakdown, real benchmark numbers, live vs mock verification |
| [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) | Common issues & fixes |

## Milestone Progress

- [x] **Milestone 1 — Project Foundation** (`a12ddf5`)
- [x] **Milestone 2 — Discord Foundation** (`06ce451`)
- [x] **Milestone 3 — Music Engine** (`a80a902`)
- [x] **Milestone 4 — Providers & Paginated Playlist Import** (`db8b471`)
- [x] **Milestone 5 — Bounded Queue & Continuous Playback Controls** (`71e6e09`)
- [x] **Milestone 7 — MongoDB Persistence & Saved Playlists** (`3a91eef`)
- [x] **Milestones 6, 8 & 9 — Interactive Player UI, Multi-Server Isolation, DJ/Voting/Autoplay & Demo** (`af4261b`)
- [x] **Milestone 10 — Optimization, Benchmarks & 10-Guild Soak Tests** (`826662a`)
- [x] **Milestone 11 — Hostinger VPS Deployment, CI & Full Documentation**

## License

Open source under the [MIT License](LICENSE).
