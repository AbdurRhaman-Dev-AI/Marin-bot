# syntax=docker/dockerfile:1

FROM rust:1.88-slim-bookworm AS builder

RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    ca-certificates \
    cmake \
    libopus-dev \
    pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY Cargo.toml Cargo.lock rustfmt.toml ./
COPY crates ./crates
COPY migrations ./migrations

RUN cargo build --release --locked -p marin-bot

FROM debian:bookworm-slim AS runtime

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    ffmpeg \
    libopus0 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --home-dir /opt/marin-bot --shell /usr/sbin/nologin marin

WORKDIR /opt/marin-bot
COPY --from=builder /app/target/release/marin-bot /usr/local/bin/marin-bot

USER marin
ENV HEALTH_BIND_ADDR=0.0.0.0:8080
EXPOSE 8080

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/health || exit 1

ENTRYPOINT ["/usr/local/bin/marin-bot"]
