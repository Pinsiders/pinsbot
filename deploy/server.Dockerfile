# syntax=docker/dockerfile:1
# The PINS server: the bot (mentions -> trades -> replies) and the site's API.
#
# Dependencies build in a layer of their own (cargo-chef), so a change to PINS's own code
# rebuilds only PINS. CI stamps the release into the image (PINS_VERSION, PINS_APP_VERSION,
# PINS_COMMIT, from scripts/release.mjs); the server reports it on /health and /api/config.

FROM rust:1-bookworm AS chef
RUN cargo install cargo-chef --locked --version ^0.1
WORKDIR /src

FROM chef AS plan
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
COPY --from=plan /src/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json --package bot
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --locked -p bot

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /app --shell /usr/sbin/nologin bot \
 && mkdir -p /data \
 && chown bot:bot /data
WORKDIR /app
COPY --from=build /src/target/release/bot /usr/local/bin/bot
USER bot
# Reachable only through the reverse proxy: the ingress (or Caddy) is the one way in.
ENV BOT_BIND=0.0.0.0:8080 \
    BOT_TRUST_PROXY=on \
    BOT_USERS_FILE=/data/users.redb \
    BOT_AUDIT_FILE=/data/audit.log \
    BOT_STATE_FILE=/data/state.log \
    RUST_LOG=info
ARG PINS_VERSION=
ARG PINS_APP_VERSION=
ARG PINS_COMMIT=
ENV PINS_VERSION=$PINS_VERSION \
    PINS_APP_VERSION=$PINS_APP_VERSION \
    PINS_COMMIT=$PINS_COMMIT
LABEL org.opencontainers.image.title="pins-server" \
      org.opencontainers.image.version=$PINS_VERSION \
      org.opencontainers.image.revision=$PINS_COMMIT
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s --start-period=60s --retries=3 CMD curl -fs http://127.0.0.1:8080/health || exit 1
ENTRYPOINT ["bot"]
