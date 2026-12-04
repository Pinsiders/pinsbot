# syntax=docker/dockerfile:1
# The redart server: the bot (mentions -> trades -> replies) and the site's API.

FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --locked -p redart

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /app --shell /usr/sbin/nologin redart \
 && mkdir -p /data \
 && chown redart:redart /data
WORKDIR /app
COPY --from=build /src/target/release/redart /usr/local/bin/redart
COPY config/markets.toml /app/config/markets.toml
USER redart
# Reachable only on the compose network: the reverse proxy is the one way in.
ENV REDART_BIND=0.0.0.0:8080 \
    REDART_TRUST_PROXY=on \
    REDART_USERS_FILE=/data/users.json \
    REDART_AUDIT_FILE=/data/audit.log \
    REDART_STATE_FILE=/data/state.log \
    REDART_MARKETS_FILE=/app/config/markets.toml \
    RUST_LOG=info
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s --start-period=60s --retries=3 CMD curl -fs http://127.0.0.1:8080/health || exit 1
ENTRYPOINT ["redart"]
