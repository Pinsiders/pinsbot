// The redart site. It talks to the Rust server only through /api, proxied below, so the
// session cookie, the same-origin check and the wallet sign-in all live on this site's own
// address (REDART_PUBLIC_URL on the server). The wallet's setup transactions go straight from
// the browser to PopDEX's RPC.

import path from 'node:path';
import { fileURLToPath } from 'node:url';

// In production the reverse proxy (deploy/Caddyfile) sends /api straight to the server; this
// rewrite serves development and setups without it. It is fixed at build time.
const api = process.env.REDART_API_URL ?? 'http://127.0.0.1:8080';
const repoRoot = path.join(path.dirname(fileURLToPath(import.meta.url)), '../..');
const dev = process.env.NODE_ENV !== 'production';
const popdexRpc = ['https://api.popdex.xyz', 'https://testnet-api.popdex.xyz'];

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
  async rewrites() {
    return [{ source: '/api/:path*', destination: `${api}/api/:path*` }];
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
