// The Pinmaker site. It talks to the Rust server only through /api, proxied below, so the
// session cookie, the same-origin check and the wallet sign-in all live on this site's own
// address (MVP_PUBLIC_URL on the server). The wallet's setup transactions go straight from
// the browser to PopDEX's RPC.

const api = process.env.PINMAKER_API_URL ?? 'http://127.0.0.1:8080';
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
