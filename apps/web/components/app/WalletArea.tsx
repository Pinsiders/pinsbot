'use client';

import dynamic from 'next/dynamic';
import type { ReactNode } from 'react';

import { Loading } from '@/components/ui';

/**
 * The wallet modules load in the browser only, on the pages that need them (the wizard and
 * the cabinet), so the landing page ships none of them and the server never holds wallet
 * state (wagmi's config is created in the browser only).
 */
const AppProviders = dynamic(() => import('./AppProviders'), { ssr: false, loading: () => <Loading label="Loading" /> });

export function WalletArea({ children }: { children: ReactNode }): ReactNode {
  return <AppProviders>{children}</AppProviders>;
}
