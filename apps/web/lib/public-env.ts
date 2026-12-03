/**
 * Public settings, inlined into every bundle at build time. Safe in client components.
 * Each variable is read by its literal name, because Next.js only inlines
 * `process.env.NEXT_PUBLIC_*` written out in full. A malformed value falls back to the
 * default instead of throwing, since a throw here would take the page down.
 */

function url(value: string | undefined, fallback: string): string {
  try {
    const parsed = new URL(value ?? fallback);
    return parsed.protocol === 'http:' || parsed.protocol === 'https:' ? parsed.href.replace(/\/$/, '') : fallback;
  } catch {
    return fallback;
  }
}

/** A WalletConnect Cloud project id: 32 hexadecimal characters; anything else counts as unset. */
export const WALLETCONNECT_PROJECT_ID = /^[0-9a-f]{32}$/i;

function projectId(value: string | undefined): string | null {
  const trimmed = value?.trim() ?? '';
  return WALLETCONNECT_PROJECT_ID.test(trimmed) ? trimmed : null;
}

export const publicEnv = {
  siteUrl: url(process.env.NEXT_PUBLIC_SITE_URL, 'http://localhost:3100'),
  popdexAppUrl: url(process.env.NEXT_PUBLIC_POPDEX_APP_URL, 'https://app.popdex.xyz'),
  /** Optional: lets the connect dialog reach wallet apps on a phone through WalletConnect. */
  walletConnectProjectId: projectId(process.env.NEXT_PUBLIC_WALLETCONNECT_PROJECT_ID),
} as const;

export const siteOrigin = publicEnv.siteUrl;
