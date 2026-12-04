// Which release the site is: its own version, the whole app's version it shipped in and its
// commit, stamped by CI at build time (scripts/release.mjs plans them; the web Dockerfile
// passes them in as NEXT_PUBLIC_PINS_*). A local build reports "dev".

export type Release = { version: string; app: string; commit: string };

export const WEB: Release = {
  version: process.env.NEXT_PUBLIC_PINS_WEB_VERSION || 'dev',
  app: process.env.NEXT_PUBLIC_PINS_APP_VERSION || 'dev',
  commit: process.env.NEXT_PUBLIC_PINS_COMMIT || 'dev',
};

/** Compares two x.y.z versions; anything that is not one sorts first. */
export function compareVersions(a: string, b: string): number {
  const parse = (v: string) => (/^\d+\.\d+\.\d+$/.test(v) ? v.split('.').map(Number) : null);
  const x = parse(a);
  const y = parse(b);
  if (!x || !y) return x ? 1 : y ? -1 : 0;
  for (let i = 0; i < 3; i++) if (x[i] !== y[i]) return (x[i] ?? 0) - (y[i] ?? 0);
  return 0;
}

/**
 * The app release that is live: the newer of the two the parts shipped in. Each deploy ships
 * only the parts that changed, stamped with the new app version, so the most recently shipped
 * part always carries the current one.
 */
export function liveApp(webApp: string, serverApp: string | undefined): string {
  if (!serverApp) return webApp;
  return compareVersions(webApp, serverApp) >= 0 ? webApp : serverApp;
}
