'use client';

import { useConnectModal } from '@rainbow-me/rainbowkit';
import { LogOut } from 'lucide-react';
import type { ReactNode } from 'react';

import { Button, Caption, FieldError } from '@/components/ui';
import { WALLET_LABELS } from '@/lib/client/wallet/copy';
import { useSession } from '@/lib/client/wallet/session';
import { shortAddress } from '@/lib/format';

/**
 * Connect, sign in, or who is signed in. One primary action at a time; sign out is ghost.
 * Signing in is a message, never a transaction.
 */
export function WalletBar({ compact = false }: { compact?: boolean }): ReactNode {
  const { me, connected, phase, error, signIn, signOut } = useSession();
  const { openConnectModal } = useConnectModal();

  if (me === undefined) return <Caption>{WALLET_LABELS.checkingSession}</Caption>;

  if (me) {
    const mismatch = connected !== null && connected !== me;
    return (
      <div className="flex flex-col gap-2">
        <div className="flex flex-wrap items-center gap-3">
          <div className="flex flex-col">
            <Caption>{WALLET_LABELS.signedInCaption}</Caption>
            <span className="pd-mono mt-1 text-[14px] text-text">{shortAddress(me)}</span>
          </div>
          <Button variant="ghost" size="sm" onClick={() => void signOut()}>
            {WALLET_LABELS.signOut}
            <LogOut size={14} strokeWidth={2.6} aria-hidden="true" />
          </Button>
        </div>
        {mismatch && !compact ? (
          <p className="pd-body text-[13px]">
            Your wallet is on {shortAddress(connected)}, but you signed in with {shortAddress(me)}. Switch back to it to sign setup steps.
          </p>
        ) : null}
      </div>
    );
  }

  if (!connected) {
    return (
      <div className="flex flex-col items-start gap-2">
        <Button onClick={() => openConnectModal?.()}>{WALLET_LABELS.connect}</Button>
        {compact ? null : <p className="pd-body text-[13px]">{WALLET_LABELS.hint}.</p>}
      </div>
    );
  }

  const busy = phase !== 'idle';
  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center gap-3">
        <Button onClick={() => void signIn()} disabled={busy}>
          {phase === 'signing' ? WALLET_LABELS.signing : phase === 'verifying' ? WALLET_LABELS.verifying : WALLET_LABELS.signIn}
        </Button>
        <span className="pd-mono text-[13px] text-muted">{shortAddress(connected)}</span>
      </div>
      {error ? <FieldError>{error}</FieldError> : null}
    </div>
  );
}
