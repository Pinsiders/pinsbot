'use client';

// Where the app's pages are, seen from the browser.

import { useEffect, useState } from 'react';

/** True on the app's own address, where its pages are reached without /app. */
const onAppHost = () => window.location.hostname === 'app.pinsider.bot';

/**
 * The path of a page of the app, for a link rendered inside the app itself: `/guide` on the
 * app's own address, `/app/guide` elsewhere (locally). Empty on the server and until the page
 * has mounted, so the first render never differs from the server's.
 */
export function useAppPrefix(): string {
  const [prefix, setPrefix] = useState('');
  useEffect(() => {
    if (!onAppHost()) setPrefix('/app');
  }, []);
  return prefix;
}
