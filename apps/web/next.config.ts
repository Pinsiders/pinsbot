import { readdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import path from 'node:path';

import type { NextConfig } from 'next';

/** The Rust API (crates/api). The browser only ever talks to /api on this origin. */
const API_URL = (process.env.PINMAKER_API_URL ?? 'http://127.0.0.1:8787').replace(/\/$/, '');
const WALLETCONNECT = /^[0-9a-f]{32}$/i.test(process.env.NEXT_PUBLIC_WALLETCONNECT_PROJECT_ID?.trim() ?? '');
const DEV = process.env.NODE_ENV !== 'production';

/**
 * Content security policy. The page talks to its own origin (the /api proxy) and to
 * PopDEX's JSON-RPC, which accepts browser requests: the wallet's nonce is read there and
 * the wallet-signed setup transactions are submitted there. WalletConnect is allowed only
 * when a project id is set.
 */
const connect = [
  "'self'",
  'https://api.popdex.xyz',
  'https://testnet-api.popdex.xyz',
  ...(WALLETCONNECT ? ['https://*.walletconnect.com', 'wss://*.walletconnect.com', 'https://*.walletconnect.org', 'wss://*.walletconnect.org'] : []),
  ...(DEV ? ['ws://localhost:3100', 'ws://127.0.0.1:3100'] : []),
];
const csp = [
  "default-src 'self'",
  `script-src 'self' 'unsafe-inline'${DEV ? " 'unsafe-eval'" : ''}`,
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' data: blob:",
  "font-src 'self'",
  `connect-src ${connect.join(' ')}`,
  `frame-src ${WALLETCONNECT ? 'https://verify.walletconnect.com https://verify.walletconnect.org' : "'none'"}`,
  "frame-ancestors 'none'",
  "base-uri 'self'",
  "form-action 'self'",
].join('; ');

const securityHeaders = [
  { key: 'Content-Security-Policy', value: csp },
  { key: 'X-Content-Type-Options', value: 'nosniff' },
  { key: 'Referrer-Policy', value: 'strict-origin-when-cross-origin' },
  { key: 'X-Frame-Options', value: 'DENY' },
  { key: 'Permissions-Policy', value: 'camera=(), microphone=(), geolocation=()' },
];

const config: NextConfig = {
  reactStrictMode: true,
  poweredByHeader: false,
  // `next dev` would otherwise write an AGENTS.md into the app when it detects a coding agent.
  agentRules: false,
  // Same-origin API: the session cookie is HttpOnly and SameSite=Lax, so the browser never
  // holds the token in script.
  async rewrites() {
    return [{ source: '/api/:path*', destination: `${API_URL}/api/:path*` }];
  },
  // Vendored from PopDEX-Campaign/apps/creator-web/next.config.ts (2026-11-25): keeps the
  // connect dialog's unused wallet SDKs out of the bundle, fixes RainbowKit's QR codes
  // (lib/client/wallet/cuer-qr-code.mjs) and rewords RainbowKit's English strings
  // (lib/client/wallet/rainbowkit-en.mjs). See docs/DESIGN.md.
  webpack(
    cfg: { resolve: { alias?: Record<string, string | false | string[]> }; module: { rules: unknown[] } },
    { dir }: { dir: string },
  ) {
    const rainbowKit = createRequire(path.join(dir, 'package.json')).resolve('@rainbow-me/rainbowkit');
    const cuer = createRequire(rainbowKit).resolve('cuer');
    cfg.resolve.alias = {
      ...cfg.resolve.alias,
      '@base-org/account': false,
      '@reown/appkit/core$': false,
      '@react-native-async-storage/async-storage': false,
      'pino-pretty': false,
      [path.join(path.dirname(cuer), 'QrCode.js')]: path.join(dir, 'lib/client/wallet/cuer-qr-code.mjs'),
      qr$: createRequire(cuer).resolve('qr'),
    };
    const rainbowKitDist = path.dirname(rainbowKit);
    const english = readdirSync(rainbowKitDist)
      .filter((name) => name.endsWith('.js'))
      .map((name) => path.join(rainbowKitDist, name))
      .find((file) => readFileSync(file, 'utf8').includes('// src/locales/en_US.json'));
    if (!english) throw new Error(`RainbowKit's English strings were not found in ${rainbowKitDist}`);
    cfg.module.rules.push({ test: english, enforce: 'pre', use: [{ loader: path.join(dir, 'lib/client/wallet/rainbowkit-en.mjs') }] });
    return cfg;
  },
  async headers() {
    return [{ source: '/:path*', headers: securityHeaders }];
  },
};

export default config;
