# Architecture

MARIN BOT is a modular monolith built in Rust. Pure domain crates (`common`, `config`, `queue`) compile fast without Discord or database dependencies, while I/O subsystems (`audio`, `providers`, `database`, `bot`) sit behind clean traits for deterministic testing.

```mermaid
flowchart TD
    Discord["Discord Gateway & Voice (DAVE/E2EE)"]
    Bot["marin-bot (Serenity EventHandler + CLI + Health)"]
    Commands["marin-commands (MarinApp, Player UI, Voting, Cooldowns, i18n)"]
    Music["marin-music (Per-Guild MusicManager)"]
    Queue["marin-queue (Bounded GuildQueue + History)"]
    Audio["marin-audio (Songbird + Symphonia + Optional FFmpeg)"]
    Providers["marin-providers (Metadata vs Authorized Audio)"]
    Playlists["marin-playlists (Ownership & Privacy)"]
    DB["marin-database (MongoDB 3.x / InMemoryStore)"]
    Mon["marin-monitoring (Tracing, Metrics, Axum /health /ready /metrics)"]

    Discord --> Bot
    Bot --> Commands
    Bot --> Mon
    Commands --> Music
    Commands --> Providers
    Commands --> Playlists
    Commands --> DB
    Music --> Queue
    Music --> Audio
    Playlists --> DB
    Audio --> Discord
```

## Legal Separation: Metadata vs Authorized Audio

- **`MetadataProvider`** (e.g., `YouTubeMetadataProvider` via YouTube Data API v3) imports playlist/video titles, artists, thumbnails, and durations with full pagination and unavailable-item reporting. Every entry is marked `TrackSourceKind::YouTubeMetadataOnly` with `playable: false`.
- **`AudioSourceProvider`** (`AudiusProvider`, `JamendoProvider`), `DirectAudioProvider`, and `LocalAudioProvider` supply authorized, playable audio streams.
- `MusicManager` enforces this boundary at playback time, returning `MarinError::AudioUnsupported` for non-playable metadata-only entries.

## Multi-Server Isolation

Each Discord server is keyed by `GuildId` inside a `DashMap<GuildId, Arc<Mutex<GuildSession>>>`. Guild A's queue, voice connection, volume, repeat mode, shuffle state, filters, DJ role, votes, and tracked player message are strictly isolated from Guild B.

## Audio Pipeline Efficiency

- When audio filters are `Off` (default), Songbird decodes directly via Symphonia with zero external processes.
- Only when a guild explicitly enables a filter preset (`BassBoost`, `TrebleBoost`, `Nightcore`, `Slowed`, `Normalize`, or custom EQ) does `AudioPipeline` spawn a bounded FFmpeg process wrapped in `songbird::input::ChildContainer`, which automatically kills and reaps the child process on drop.

## Future Optional Web Dashboard

The existing `MarinApp`, `MusicManager`, `PlaylistService`, and `DataStore` crates are already decoupled from Serenity interactions. A future lightweight Axum + OAuth2 web dashboard can mount directly against `MarinApp` without rewriting the music engine.
