// The two addresses of the site: the landing and the app. Plain values, safe to import from a
// server component; the one hook that reads the browser's address is in lib/app-host.ts.

/** The landing's main address: where the app's pages send people back to. */
export const SITE_URL = 'https://pinsider.bot';

/**
 * The app's address, with no trailing slash: https://app.pinsider.bot. A local build sets
 * NEXT_PUBLIC_PINS_APP_URL to where the app's pages are (http://127.0.0.1:3100/app), since
 * there they sit under /app.
 */
export const APP_URL = (process.env.NEXT_PUBLIC_PINS_APP_URL || 'https://app.pinsider.bot').replace(/\/+$/, '');

/** A page of the app: appUrl('/guide'). */
export const appUrl = (path = '/') => `${APP_URL}${path === '/' ? '' : path.startsWith('/') ? path : `/${path}`}`;
