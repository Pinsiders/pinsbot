'use client';

/*
 * Vendored from PopDEX-Campaign/apps/creator-web/components/wallet/WalletProviders.tsx (2026-11-25). See docs/DESIGN.md.
 */
import '@rainbow-me/rainbowkit/styles.css';
import '@/app/styles/rainbowkit.css';

import { RainbowKitProvider, type DisclaimerComponent } from '@rainbow-me/rainbowkit';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { WagmiProvider, type Config } from 'wagmi';

import { createWalletConfig } from '@/lib/client/wallet/config';
import { APP_NAME, LEARN_MORE_URL, MODAL_DISCLAIMER } from '@/lib/client/wallet/copy';
import { pinsiderTheme } from '@/lib/client/wallet/theme';
import { publicEnv } from '@/lib/public-env';

const Disclaimer: DisclaimerComponent = ({ Text }) => <Text>{MODAL_DISCLAIMER}</Text>;

let pageWallet: { config: Config; queryClient: QueryClient } | undefined;

/**
 * One wagmi config and query client for the page's life. React may render a wallet module
 * more than once before it commits (a render that suspends is thrown away with its state).
 * Each config sets up every connector, and wagmi restores the last wallet for one config
 * at a time, so a second config would stay disconnected while the first one's ran.
 */
function walletForPage(): { config: Config; queryClient: QueryClient } {
  pageWallet ??= { config: createWalletConfig(publicEnv.walletConnectProjectId), queryClient: new QueryClient() };
  return pageWallet;
}

/**
 * wagmi, TanStack Query and RainbowKit's connect dialog, themed from the pack, with
 * RainbowKit's stylesheet and the site's overrides. Shared by the two wallet modules: step
 * 1 of /apply (components/apply/wallet/WalletSignIn.tsx) and the admin panel's sign-in
 * (components/admin/wallet/AdminWallet.tsx). Each is loaded in the browser only, on its own
 * page only, so this ships nowhere else.
 */
export function WalletProviders({ children }: { children: ReactNode }): ReactNode {
  const { config, queryClient } = walletForPage();

  return (
    <WagmiProvider config={config}>
      <QueryClientProvider client={queryClient}>
        <RainbowKitProvider
          theme={pinsiderTheme}
          modalSize="compact"
          // English only, whatever the browser's language.
          locale="en-US"
          appInfo={{ appName: APP_NAME, learnMoreUrl: LEARN_MORE_URL, disclaimer: Disclaimer }}
          showRecentTransactions={false}
        >
          {children}
        </RainbowKitProvider>
      </QueryClientProvider>
    </WagmiProvider>
  );
}
