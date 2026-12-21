# Deployment Guide (Hostinger Linux VPS & Docker)

## VPS vs Game Panel Hosting

- **Linux VPS (Recommended — e.g. Hostinger KVM VPS):** Full support for running MARIN BOT as an independent `systemd` service or Docker container with strict CPU/RAM caps so it never interferes with a co-hosted Minecraft server.
- **Restricted Minecraft Game Panel Hosting:** Most game panels only allow the single Minecraft Java/Bedrock process and do **not** permit arbitrary Rust background binaries, `systemd`, or FFmpeg. Run MARIN BOT on a separate Linux VPS or inside a VPS alongside Minecraft, not inside a restricted game-only slot.

> A Windows `.exe` cannot run on Linux. Build on Linux (via `scripts/deploy-vps.sh`, Docker, or GitHub Actions CI).

## Option 1: Direct Ubuntu/Debian VPS (`systemd`)

```bash
git clone https://github.com/AbdurRhaman-Dev-AI/Marin-bot.git
cd Marin-bot
sudo bash scripts/deploy-vps.sh
sudo nano /opt/marin-bot/.env   # Fill in DISCORD_TOKEN and MONGODB_URI
sudo systemctl restart marin-bot
```

The included `scripts/marin-bot.service` sets:
- `Restart=on-failure`, `RestartSec=5`, `KillSignal=SIGTERM`, `TimeoutStopSec=20`
- `MemoryMax=256M`, `CPUQuota=50%`, `TasksMax=128` (protects co-hosted Minecraft servers)
- Hardening: `NoNewPrivileges=true`, `ProtectSystem=strict`, `ProtectHome=true`, `PrivateTmp=true`

### Upgrades & Rollback

```bash
# Upgrade
git pull origin main
sudo bash scripts/deploy-vps.sh

# Rollback to previous binary if an upgrade fails
sudo bash scripts/deploy-vps.sh --rollback
```

### Logs & Health Check

```bash
journalctl -u marin-bot -f
curl -fsS http://127.0.0.1:8080/health
curl -fsS http://127.0.0.1:8080/ready
curl -fsS http://127.0.0.1:8080/metrics
```

## Option 2: Docker

```bash
docker build -t marin-bot:latest .
docker run -d --name marin-bot \
  --restart unless-stopped \
  --memory=256m --cpus=0.5 \
  --env-file .env \
  -p 127.0.0.1:8080:8080 \
  marin-bot:latest
```

## MongoDB Backup & Restore

```bash
# Backup
mongodump --uri="$MONGODB_URI" --db=marin_bot --out=/backups/marin-$(date +%F)

# Restore
mongorestore --uri="$MONGODB_URI" --db=marin_bot /backups/marin-YYYY-MM-DD/marin_bot
```
