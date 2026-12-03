'use client';

import type { ReactNode } from 'react';

import { WalletProviders } from '@/components/wallet/WalletProviders';
import { SessionProvider } from '@/lib/client/wallet/session';

/** Wallet (RainbowKit, wagmi) and the signed-in session, for the wizard and the cabinet. */
export default function AppProviders({ children }: { children: ReactNode }): ReactNode {
  return (
    <WalletProviders>
      <SessionProvider>{children}</SessionProvider>
    </WalletProviders>
  );
}
