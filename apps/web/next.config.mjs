// The PINS site: two addresses in one app. The landing is pinsider.bot (and bot.pinsider.org);
// the app is app.pinsider.bot: set up there, and the guides. Each address talks to the Rust
// server only through /api, proxied below, so the session cookie, the same-origin check and the
// wallet sign-in all live on the address in use (BOT_PUBLIC_URL on the server). The wallet's
// setup actions go straight from the browser to PopDEX's RPC.

import path from 'node:path';
import { fileURLToPath } from 'node:url';

// In production the ingress (deploy/k3s/pins.yaml) sends /api straight to the server; this
// rewrite serves development and setups without it. It is fixed at build time.
const api = process.env.BOT_API_URL ?? 'http://127.0.0.1:8080';
const repoRoot = path.join(path.dirname(fileURLToPath(import.meta.url)), '../..');
const dev = process.env.NODE_ENV !== 'production';
const popdexRpc = ['https://api.popdex.xyz', 'https://testnet-api.popdex.xyz'];

// The app's own address. Its pages live under /app: there the address is stripped, so its root
// is the set-up page and app.pinsider.bot/guide is the guide. On the landing's addresses (and
// locally) the same pages sit under /app.
const APP_HOST = 'app.pinsider.bot';
const SITE_HOSTS = ['pinsider.bot', 'bot.pinsider.org'];

const csp = [
  "default-src 'self'",
  // Next's own bootstrap scripts are inline; nothing on the page renders user HTML
  `script-src 'self' 'unsafe-inline'${dev ? " 'unsafe-eval'" : ''}`,
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' data:",
  "font-src 'self'",
  `connect-src 'self' ${popdexRpc.join(' ')}${dev ? ' ws: wss:' : ''}`,
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
  "frame-ancestors 'none'",
].join('; ');

/** @type {import('next').NextConfig} */
const config = {
  reactStrictMode: true,
  poweredByHeader: false,
  // a self-contained server for the Docker image (deploy/web.Dockerfile)
  output: 'standalone',
  outputFileTracingRoot: repoRoot,
  // development only: the local address may also be reached through a browser pane, whose
  // requests the dev server would otherwise keep out (and the page would never come alive)
  allowedDevOrigins: ['127.0.0.1', 'localhost'],
  async rewrites() {
    return {
      beforeFiles: [
        // the app's address: / and /guide become /app and /app/guide. Next's own files, /api
        // and anything with a file name (the icon, the social card) stay where they are.
        { source: '/:path((?!_next/|api/|[^/]+\\.[^/]+$).*)', has: [{ type: 'host', value: APP_HOST }], destination: '/app/:path' },
      ],
      afterFiles: [{ source: '/api/:path*', destination: `${api}/api/:path*` }],
    };
  },
  async redirects() {
    // the landing's addresses hand /app over to the app's own; locally /app is the app itself
    const app = SITE_HOSTS.map((host) => ({
      source: '/app/:path*',
      destination: `https://${APP_HOST}/:path*`,
      permanent: false,
      has: [{ type: 'host', value: host }],
    }));
    // the pitch deck is not made yet: until it is, its address gives the litepaper (the owner's
    // call, 2026-12-07). Redirects come before the site's own files, so the deck's file replaces this
    return [...app, { source: '/deck.pdf', destination: '/lite.pdf', permanent: false }];
  },
  async headers() {
    return [
      {
        source: '/:path*',
        headers: [
          { key: 'Content-Security-Policy', value: csp },
          { key: 'X-Content-Type-Options', value: 'nosniff' },
          { key: 'X-Frame-Options', value: 'DENY' },
          { key: 'Referrer-Policy', value: 'no-referrer' },
          { key: 'Permissions-Policy', value: 'camera=(), microphone=(), geolocation=(), payment=()' },
          { key: 'Cross-Origin-Opener-Policy', value: 'same-origin' },
        ],
      },
    ];
  },
};

export default config;
