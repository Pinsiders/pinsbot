'use client';

/*
 * Vendored from PopDEX-Campaign/apps/creator-web/components/client/use-mounted.ts (2026-11-25). See docs/DESIGN.md.
 */
import { useSyncExternalStore } from 'react';

const subscribe = (): (() => void) => () => {};

/**
 * False during server rendering and hydration, true afterwards. Portals and anything that
 * touches `document` wait for it, so the first client render matches the server's HTML.
 */
export function useMounted(): boolean {
  return useSyncExternalStore(
    subscribe,
    () => true,
    () => false,
  );
}
