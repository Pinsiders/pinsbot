# syntax=docker/dockerfile:1
# The PINS site (apps/web, Next.js), as a standalone Node server.
#
# CI stamps the release into the build (PINS_WEB_VERSION, PINS_APP_VERSION, PINS_COMMIT, from
# scripts/release.mjs); the page shows it in its footer.

FROM node:22-bookworm-slim AS build
ENV NEXT_TELEMETRY_DISABLED=1
RUN corepack enable
WORKDIR /src
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY apps/web/package.json apps/web/
COPY tools/xcheck/package.json tools/xcheck/
RUN pnpm install --frozen-lockfile --filter @bot/web...
COPY apps/web apps/web
# /api goes to the server through the reverse proxy; this is only the site's own fallback
ARG BOT_API_URL=http://server:8080
ENV BOT_API_URL=$BOT_API_URL
# the site's own address, for the absolute links in its social card
ARG BOT_SITE_URL=https://bot.pinsider.org
ENV BOT_SITE_URL=$BOT_SITE_URL
ARG PINS_WEB_VERSION=
ARG PINS_APP_VERSION=
ARG PINS_COMMIT=
ENV NEXT_PUBLIC_PINS_WEB_VERSION=$PINS_WEB_VERSION \
    NEXT_PUBLIC_PINS_APP_VERSION=$PINS_APP_VERSION \
    NEXT_PUBLIC_PINS_COMMIT=$PINS_COMMIT
RUN pnpm --filter @bot/web build

FROM node:22-bookworm-slim
ARG PINS_WEB_VERSION=
ARG PINS_COMMIT=
LABEL org.opencontainers.image.title="pins-web" \
      org.opencontainers.image.version=$PINS_WEB_VERSION \
      org.opencontainers.image.revision=$PINS_COMMIT
ENV NODE_ENV=production \
    NEXT_TELEMETRY_DISABLED=1 \
    PORT=3100 \
    HOSTNAME=0.0.0.0
WORKDIR /app
RUN useradd --system --uid 10001 --home-dir /app --shell /usr/sbin/nologin web
COPY --from=build --chown=web:web /src/apps/web/.next/standalone ./
COPY --from=build --chown=web:web /src/apps/web/.next/static ./apps/web/.next/static
COPY --from=build --chown=web:web /src/apps/web/public ./apps/web/public
USER web
EXPOSE 3100
HEALTHCHECK --interval=30s --timeout=3s --start-period=20s --retries=3 \
  CMD node -e "fetch('http://127.0.0.1:3100/').then(r=>process.exit(r.ok?0:1)).catch(()=>process.exit(1))"
CMD ["node", "apps/web/server.js"]
