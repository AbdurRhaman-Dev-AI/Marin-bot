# Installation Guide

## Requirements

- **Rust** (`stable`, MSRV `1.83+`, tested with `1.100.1`)
- **CMake** (`3.20+`, tested with `4.4.4`) — required to build `libopus`
- **C/C++ compiler toolchain** (GCC/MinGW-w64 on Windows, `build-essential` on Ubuntu/Debian)
- **FFmpeg** (optional, required only when audio filter presets are enabled)
- **MongoDB** (optional for local testing; bot automatically falls back to in-memory storage if unreachable)
- **Discord Bot Token** from the [Discord Developer Portal](https://discord.com/developers/applications)

## Ubuntu / Debian Linux

```bash
sudo apt-get update
sudo apt-get install -y build-essential cmake pkg-config libopus-dev libopus0 ffmpeg curl ca-certificates
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

## Windows (`D:\dev` Low-C-Drive Setup)

This project builds cleanly with `stable-x86_64-pc-windows-gnu`, portable CMake, and WinLibs MinGW-w64 on a secondary drive without requiring Visual Studio Build Tools on `C:`:

1. Set `RUSTUP_HOME=D:\dev\rustup` and `CARGO_HOME=D:\dev\cargo`.
2. Install Rust GNU toolchain with `rustfmt` and `clippy`.
3. Extract portable CMake to `D:\dev\cmake` and WinLibs MinGW-w64 to `D:\dev\mingw64`.
4. Add `D:\dev\cargo\bin`, `D:\dev\cmake\bin`, and `D:\dev\mingw64\bin` to `PATH`.

## Discord Application Setup

1. Create an application in the Discord Developer Portal.
2. Under **Bot**, generate and copy the token into `DISCORD_TOKEN` inside `.env`.
3. No privileged gateway intents are required — MARIN BOT uses only `GUILDS` and `GUILD_VOICE_STATES`.
4. Under **OAuth2 → URL Generator**, select scopes `bot` and `applications.commands`, and permissions:
   - `View Channels`, `Send Messages`, `Embed Links`, `Connect`, `Speak`, `Use Voice Activity`.
5. Invite the bot to your test server using the generated URL.

## Verify Installation

```bash
cp .env.example .env
cargo run --release -p marin-bot -- --check-config
cargo run --release -p marin-bot -- --demo
```
