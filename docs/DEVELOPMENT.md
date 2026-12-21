# Development Guide

## Workspace Layout

```text
marin-bot/
├── Cargo.toml                 # Workspace root, strict lints, pinned dep specs
├── Cargo.lock                 # Reproducible lockfile (committed)
├── Dockerfile                 # Multi-stage Linux production image
├── .github/workflows/ci.yml   # Ubuntu CI (fmt, clippy, test, release, demo)
├── migrations/                # Versioned MongoDB index specifications
├── scripts/                   # systemd unit & VPS deploy/rollback script
├── benchmarks/                # Benchmark documentation
├── docs/                      # Complete project documentation
└── crates/
    ├── common/                # IDs, models, SecretString, MarinError, SSRF/URL security
    ├── config/                # Typed .env/map config loading & bounds validation
    ├── monitoring/            # Structured tracing, atomic metrics, Axum health server
    ├── audio/                 # Symphonia probing, optional FFmpeg filters, Songbird/mock voice
    ├── queue/                 # Bounded GuildQueue, shuffle, repeat, pagination, history
    ├── music/                 # Per-guild MusicManager & session orchestration
    ├── providers/             # URL parser, YouTube metadata, Direct, Local, Audius, Jamendo
    ├── database/              # MongoDB 3.x (rustls/ring) + InMemoryStore + migrations
    ├── playlists/             # Personal & server saved playlists with ownership/privacy
    ├── commands/              # Slash registry, UI embeds/buttons, voting, cooldowns, MarinApp
    └── bot/                   # Binary entrypoint, Serenity gateway handler, --demo, --check-config
```

## Coding Standards

- `#![forbid(unsafe_code)]` is enforced workspace-wide.
- Strict Clippy pedantic lints (`-D warnings`) must pass on all targets and features.
- Formatting is governed by `rustfmt.toml` (`max_width = 100`, Unix newlines).
- Every public user-facing error MUST go through `MarinError::user_message()` to avoid leaking secrets or internal paths.

## Standard Build & Test Loop

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo bench -p marin-queue -p marin-providers
cargo build --release -p marin-bot
```
