#!/usr/bin/env bash
set -euo pipefail

# MARIN BOT deployment, upgrade, and rollback helper for Ubuntu/Debian Linux VPS (e.g. Hostinger VPS).
# Usage:
#   sudo ./scripts/deploy-vps.sh            # install deps, build release, deploy & health-check
#   sudo ./scripts/deploy-vps.sh --rollback # restore previous binary and restart service

APP_DIR="/opt/marin-bot"
BIN_DIR="${APP_DIR}/bin"
BIN_PATH="${BIN_DIR}/marin-bot"
PREV_PATH="${BIN_DIR}/marin-bot.prev"
SERVICE_NAME="marin-bot"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

if [[ "${1:-}" == "--rollback" ]]; then
  if [[ ! -f "${PREV_PATH}" ]]; then
    echo "ERROR: No backup binary found at ${PREV_PATH}"
    exit 1
  fi
  echo "Rolling back ${SERVICE_NAME} to ${PREV_PATH}..."
  systemctl stop "${SERVICE_NAME}" || true
  cp -f "${PREV_PATH}" "${BIN_PATH}"
  chmod 0755 "${BIN_PATH}"
  systemctl start "${SERVICE_NAME}"
  sleep 3
  curl -fsS http://127.0.0.1:8080/health && echo ""
  echo "Rollback completed successfully."
  exit 0
fi

echo "[1/5] Installing Linux build & runtime dependencies..."
apt-get update
apt-get install -y --no-install-recommends \
  build-essential \
  ca-certificates \
  cmake \
  curl \
  ffmpeg \
  libopus-dev \
  libopus0 \
  pkg-config

if ! id -u marin >/dev/null 2>&1; then
  useradd --system --create-home --home-dir "${APP_DIR}" --shell /usr/sbin/nologin marin
fi
mkdir -p "${BIN_DIR}" "${APP_DIR}/audio"
chown -R marin:marin "${APP_DIR}"

echo "[2/5] Building release executable on Linux..."
cd "${REPO_DIR}"
cargo build --release --locked -p marin-bot

echo "[3/5] Installing binary (backing up previous version if present)..."
if [[ -f "${BIN_PATH}" ]]; then
  cp -f "${BIN_PATH}" "${PREV_PATH}"
fi
cp -f "${REPO_DIR}/target/release/marin-bot" "${BIN_PATH}"
chmod 0755 "${BIN_PATH}"
chown marin:marin "${BIN_PATH}"

if [[ ! -f "${APP_DIR}/.env" ]]; then
  cp "${REPO_DIR}/.env.example" "${APP_DIR}/.env"
  chown marin:marin "${APP_DIR}/.env"
  chmod 0600 "${APP_DIR}/.env"
  echo "WARNING: Created ${APP_DIR}/.env from .env.example — fill in DISCORD_TOKEN before starting!"
fi

echo "[4/5] Installing systemd unit..."
cp -f "${SCRIPT_DIR}/marin-bot.service" "/etc/systemd/system/${SERVICE_NAME}.service"
systemctl daemon-reload
systemctl enable "${SERVICE_NAME}"

echo "[5/5] Restarting service & verifying health..."
systemctl restart "${SERVICE_NAME}"
sleep 3
if curl -fsS http://127.0.0.1:8080/health; then
  echo ""
  echo "MARIN BOT deployed and healthy!"
else
  echo "Health check failed; inspect logs with: journalctl -u ${SERVICE_NAME} -n 100 --no-pager"
  exit 1
fi
