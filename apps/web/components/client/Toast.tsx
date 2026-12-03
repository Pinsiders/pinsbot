'use client';

/*
 * Vendored from PopDEX-Campaign/apps/creator-web/components/client/Toast.tsx (2026-11-25). See docs/DESIGN.md.
 */
import { useEffect, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

import { useMounted } from './use-mounted';

const DEFAULT_DURATION_MS = 5000;

/**
 * A transient notice: the pack's toast, top centre, 72px down. Controlled: the parent
 * holds the message and clears it in onDismiss. Portalled to document.body so no card can
 * trap or clip it, and announced politely without taking focus.
 */
export function Toast({
  message,
  onDismiss,
  action,
  durationMs = DEFAULT_DURATION_MS,
}: {
  /** Null hides the toast. */
  message: string | null;
  onDismiss: () => void;
  action?: { label: string; onClick: () => void };
  /** Null keeps it up until dismissed. */
  durationMs?: number | null;
}): ReactNode {
  const mounted = useMounted();
  const dismiss = useRef(onDismiss);
  useEffect(() => {
    dismiss.current = onDismiss;
  }, [onDismiss]);

  useEffect(() => {
    if (message === null || durationMs === null) return;
    const timer = setTimeout(() => dismiss.current(), durationMs);
    return () => clearTimeout(timer);
  }, [message, durationMs]);

  if (!mounted) return null;

  return createPortal(
    <div className="pd-toast-host" role="status" aria-live="polite">
      {message === null ? null : (
        <div className="pd-toast">
          <span>{message}</span>
          {action ? (
            <button type="button" onClick={action.onClick}>
              {action.label}
            </button>
          ) : null}
        </div>
      )}
    </div>,
    document.body,
  );
}
