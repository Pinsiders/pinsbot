'use client';

/*
 * Vendored from PopDEX-Campaign/apps/creator-web/components/client/CopyButton.tsx (2026-11-25). See docs/DESIGN.md.
 */
import { Check, Copy } from 'lucide-react';
import { useEffect, useState, type ReactNode } from 'react';

import { Button } from '../ui';

const CONFIRM_MS = 1600;

/**
 * Copies a value, such as a referral code or a wallet, and confirms in place. A ghost
 * small button, since copying is never the page's main action.
 */
export function CopyButton({
  value,
  label = 'Copy',
  className,
}: {
  value: string;
  label?: string;
  className?: string;
}): ReactNode {
  const [state, setState] = useState<'idle' | 'copied' | 'failed'>('idle');

  useEffect(() => {
    if (state === 'idle') return;
    const timer = setTimeout(() => setState('idle'), CONFIRM_MS);
    return () => clearTimeout(timer);
  }, [state]);

  const copy = async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(value);
      setState('copied');
    } catch {
      // No clipboard permission, or not a secure context: the value stays on screen.
      setState('failed');
    }
  };

  return (
    <Button variant="ghost" size="sm" className={className} onClick={() => void copy()}>
      <span aria-live="polite">
        {state === 'copied' ? 'Copied' : state === 'failed' ? 'Copy it by hand' : label}
      </span>
      {state === 'copied' ? (
        <Check size={14} strokeWidth={2.6} aria-hidden="true" />
      ) : (
        <Copy size={14} strokeWidth={2.6} aria-hidden="true" />
      )}
    </Button>
  );
}
