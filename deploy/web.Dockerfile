# syntax=docker/dockerfile:1
# The redart site (apps/web, Next.js), as a standalone Node server.

FROM node:22-bookworm-slim AS build
ENV NEXT_TELEMETRY_DISABLED=1
RUN corepack enable
WORKDIR /src
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY apps/web/package.json apps/web/
COPY tools/xcheck/package.json tools/xcheck/
RUN pnpm install --frozen-lockfile --filter @redart/web...
COPY apps/web apps/web
# /api goes to the server through the reverse proxy; this is only the site's own fallback
ARG REDART_API_URL=http://server:8080
ENV REDART_API_URL=$REDART_API_URL
# the site's own address, for the absolute links in its social card
ARG REDART_SITE_URL=https://redart.bot
ENV REDART_SITE_URL=$REDART_SITE_URL
RUN pnpm --filter @redart/web build

FROM node:22-bookworm-slim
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
