# Testing & Benchmarks

## Automated Test Suite Breakdown

All checks run with `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, and `cargo test --workspace --all-features`:

- **`marin-common` (14 tests):** IDs, `SecretString` redaction, safe error messages, SSRF URL blocking, UTF-8 sanitization, durations, locales, repeat cycling.
- **`marin-config` (3 tests):** Defaults, custom map parsing, bounds validation, debug/summary secret redaction.
- **`marin-monitoring` (2 tests):** Atomic counters & saturating decrements, live Axum `/health`, `/ready`, `/metrics` endpoints.
- **`marin-audio` (9 tests):** Pure-Rust WAV generator, **real Symphonia duration probing**, **real FFmpeg execution of all 6 filter configs**, bounded reconnect backoff, mock voice lifecycle & transient failure recovery.
- **`marin-queue` (5 tests):** Ordering, bounds, `playnext`, remove/move/jump/clear, repeat modes, history cap (50), shuffle, random, dedup, pagination, 1,000-track queue.
- **`marin-music` (7 tests):** Playback lifecycle, continuous queue + repeat + `previous`, metadata-only rejection, transient retry recovery, idle cleanup vs 24/7 mode, 20-task 4-guild concurrent stress test, and **10-guild soak & cleanup test**.
- **`marin-providers` (5 unit + 4 integration = 9 tests):** URL/local parser, ISO-8601 durations, **real local WAV fixture + traversal block**, **3-page Axum mock YouTube pagination** (60 items, private/deleted reporting, order preservation, progress events, limit truncation), Audius & Jamendo search + recommendations, direct URL SSRF blocking.
- **`marin-database` (2 tests):** Guild settings & user prefs roundtrip, playlist uniqueness, history, top-tracks stats, retention purge.
- **`marin-playlists` (1 test):** Personal vs server playlist privacy & ownership enforcement.
- **`marin-commands` (14 unit + 2 integration = 16 tests):** Command registry validity (27 unique commands), permissions, cooldowns, EN/BN i18n, button IDs & embeds, voting thresholds, full end-to-end slash/button/playlist/vote/privacy test, 6-guild concurrent isolation test.

## Real Measured Benchmark Results

Measured with `cargo bench -p marin-queue -p marin-providers` on Windows (`stable-x86_64-pc-windows-gnu`, `rustc 1.100.1`, release-optimized bench profile):

| Benchmark | Measured Result |
| :--- | :--- |
| `providers/parse_5_mixed_queries` | **2.38 µs / batch** (1,000 batches, 2.38 ms total) |
| `providers/parse_5_iso8601_durations` | **0.04 µs / batch** (1,000 batches, 44.4 µs total) |
| `security/validate_5_urls` | **2.15 µs / batch** (1,000 batches, 2.15 ms total) |
| `queue/push_1000_tracks` | **316.60 µs / iter** (100 iters, 31.66 ms total) |
| `queue/shuffle_1000_tracks` | **17.61 µs / iter** (200 iters, 3.52 ms total) |
| `queue/paginate_and_dedup_1000_tracks` | **418.68 µs / iter** (100 iters, 41.87 ms total) |

## Live vs Mock Verification Status

- **Verified locally (real binaries/code):** Compilation, release build, Clippy, all unit/integration/soak tests, real Symphonia WAV probing, real FFmpeg filter execution, live loopback Axum health server, `--check-config`, and `--demo`.
- **Requires external credentials to verify live:** Discord Gateway/voice connection (`DISCORD_TOKEN`), live MongoDB Atlas/self-hosted cluster (`MONGODB_URI`), and live YouTube Data API v3 quota (`YOUTUBE_API_KEY`).
