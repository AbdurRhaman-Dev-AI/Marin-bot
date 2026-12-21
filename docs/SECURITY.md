# Security Policy & Controls

## Secret Management

- All secrets (`DISCORD_TOKEN`, `MONGODB_URI`, `YOUTUBE_API_KEY`, `JAMENDO_CLIENT_ID`) are wrapped in `marin_common::SecretString`, which always prints `[REDACTED]` in both `Debug` and `Display`.
- Discord tokens and credentials are **never** stored in MongoDB documents or logged.
- `.env` is ignored by `.gitignore`; `.env.example` contains placeholders only.

## SSRF & URL Validation

`validate_public_http_url` blocks:
- Non-HTTP(S) schemes (`file://`, `ftp://`, `javascript:`).
- Embedded credentials (`user:pass@host`).
- `localhost`, `.local`, `.internal` hostnames.
- IPv4 loopback, RFC1918 private, link-local / cloud metadata (`169.254.169.254`), unspecified, broadcast, multicast, documentation, and CGNAT (`100.64.0.0/10`) ranges.
- IPv6 loopback, unspecified, multicast, ULA (`fc00::/7`), link-local (`fe80::/10`), and IPv4-mapped IPv6 addresses (`::ffff:127.0.0.1`).
- Overly long URLs (> 2,048 characters).

## Local File Confinement

`LocalAudioProvider` canonicalizes both `ALLOWED_LOCAL_AUDIO_DIR` and the requested path, rejecting `..` traversal, absolute paths, drive letters, symlink escapes outside the configured directory, and non-audio extensions.

## Authorization & Privacy

- Admin-only commands (`/djrole`), DJ-gated controls (`/stop`, `/volume`, `/filter`, `/repeat`, `/shuffle`, `/queue clear/move/jump`, `/leave`), and requester privileges are enforced server-side per guild.
- Private personal playlists cannot be read, modified, or deleted by other users — not even server DJs.
- Users may set `history_opt_out` in `user_preferences` to prevent playback history recording.
- `HISTORY_RETENTION_DAYS` enforces automatic TTL expiration in MongoDB.

## Safe Error Handling & Memory Safety

- `#![forbid(unsafe_code)]` is enabled workspace-wide.
- Ordinary Discord users receive only `MarinError::user_message()`, never raw stack traces, URIs, or API keys.
- Run `cargo audit` periodically to inspect dependencies for advisories.
