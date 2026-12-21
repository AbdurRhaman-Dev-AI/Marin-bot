# MARIN BOT

Production-grade, lightweight, open-source Discord music bot written in **Rust**.

MARIN BOT is designed as a reliable multi-server Discord music application with strict separation between **metadata providers** and **authorized audio playback providers**, per-guild session isolation, safe resource limits, and clean modular architecture.

## Design Principles

- **Rust Modular Monolith:** Fast, low memory footprint, safe concurrency via Tokio, strict Clippy linting, and `#![forbid(unsafe_code)]`.
- **Legal & Provider Separation:** Metadata providers (such as YouTube Data API v3 for playlists/videos) are strictly separated from authorized audio sources (direct permitted audio URLs, Discord attachments, local permitted audio files, and licensed/open catalogs). No unauthorized audio extraction or DRM circumvention is included.
- **Multi-Server Isolation:** Every Discord guild runs its own independent session, queue, settings, and voice state keyed by `GuildId`.
- **Security by Default:** Redacted secret wrappers, SSRF-safe URL validation, bounded queues and imports, and sanitized user-facing error messages.

## Workspace Layout (Milestone 1)

```text
marin-bot/
├── Cargo.toml
├── Cargo.lock
├── LICENSE
├── .env.example
├── rustfmt.toml
└── crates/
    ├── common/       # Shared IDs, domain models, SecretString, errors, URL security
    ├── config/       # Typed environment configuration & validation
    ├── monitoring/   # Structured tracing, atomic metrics, Axum health endpoints
    └── bot/          # Application entrypoint, CLI checks, graceful shutdown
```

Additional crates (`queue`, `providers`, `playlists`, `database`, `audio`, `music`, `commands`) are added incrementally in their respective milestones.

## Quick Start

1. Copy `.env.example` to `.env` and fill in your configuration values:
   ```powershell
   Copy-Item .env.example .env
   ```
2. Validate your configuration without connecting to Discord:
   ```powershell
   cargo run -p marin-bot -- --check-config
   ```
3. Run tests and checks:
   ```powershell
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --all-features -- -D warnings
   cargo test --workspace --all-features
   ```

## Milestone Progress

- [x] **Milestone 1 — Project Foundation:** Workspace, shared types, SSRF/secret security helpers, config validation, tracing, metrics, Axum health server, CLI `--check-config`, graceful shutdown.
- [x] **Milestone 2 — Discord Foundation:** Serenity gateway client, minimal intents, slash command registry, permission checks, cooldown enforcement, EN/BN i18n foundation, safe ephemeral error embeds.
- [x] **Milestone 3 — Music Engine:** Audio pipeline with Symphonia native decoding, optional FFmpeg filters (bass/treble/EQ/nightcore/slowed/normalize), Songbird DAVE/E2EE voice backend, bounded reconnect backoff, per-guild `MusicManager`, real WAV/FFmpeg tests, and multi-guild isolation tests.
- [x] **Milestone 4 — Main Play Command & Playlist Metadata Import:** Modular `marin-providers` crate with URL/local path validator (SSRF & traversal protection), paginated YouTube Data API v3 metadata importer (with private/deleted tracking, progress events, truncation limits, and legal metadata-only separation), direct public audio URLs, permitted local audio library, Audius & Jamendo authorized catalogs, and full mock-server integration tests.
- [x] **Milestone 5 — Queue & Playback Controls:** Bounded `marin-queue` crate (ordering, `playnext`, remove, clear, move, jump, Fisher-Yates shuffle, random pick, duplicate removal, pagination, history cap, repeat modes) integrated into `marin-music` with continuous playback and 20-task concurrent multi-guild stress tests.
- [x] **Milestone 6 — Interactive Discord Player UI:** Branded Now Playing embeds, live button controls (`Previous`, `Pause`/`Resume`, `Skip`, `Stop`, `Shuffle`, `Repeat`, `Queue`), paginated queue embeds, and playlist import summaries.
- [x] **Milestone 7 — MongoDB Persistence & Saved Playlists:** `marin-database` (`mongodb 3.10.2` with `rustls/ring`, connection pooling, indexes, TTL history retention, versioned migrations + `InMemoryStore`) and `marin-playlists` (personal & server playlists with strict privacy/ownership checks).
- [x] **Milestone 8 — Multi-Server Isolation:** Per-guild `MusicManager`, `VoteManager`, `CooldownManager`, settings, and tracked player messages verified under concurrent multi-guild stress tests.
- [x] **Milestone 9 — Advanced Features (DJ, Vote Skip, Autoplay, Effects, 24/7):** All 27 slash commands & 7 buttons wired in unified `MarinApp` + Serenity handler, MongoDB fallback to in-memory, voice disconnect cleanup, periodic idle reaper, and self-contained `--demo` mode.
- [x] **Milestone 10 — Optimization & Benchmarks:** Pure-Rust benchmarks for 1,000-track queue operations, URL/ISO-8601 parsing, and SSRF validation, plus 10-guild soak & cleanup verification.
- [ ] **Milestone 11 — Production Preparation & Linux VPS Deployment**

## License

Open source under the [MIT License](LICENSE).
