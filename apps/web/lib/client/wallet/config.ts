/*
 * Vendored from PopDEX-Campaign/apps/creator-web/lib/client/wallet/config.ts (2026-11-25). See docs/DESIGN.md.
 */
import { connectorsForWallets } from '@rainbow-me/rainbowkit';
import { createConfig, http, type Config } from 'wagmi';

import { siteOrigin } from '@/lib/public-env';

import { POPDEX_RPC_URL, popdexChain } from './chain';
import { APP_NAME } from './copy';
import { announcedWallets, walletGroups } from './wallets';

/**
 * The wagmi config behind the connect dialog. Browser only: the apply page and the admin
 * panel load their wallet modules in the browser only (components/apply/SignInStep.tsx,
 * components/admin/AdminSignIn.tsx), so this never runs on the server and the server
 * render never holds wallet state.
 *
 * wagmi's `ssr` flag is on all the same, because it decides when wagmi restores the last
 * wallet, not where the page renders. With it off, WagmiProvider restores (reconnects)
 * in its render, on every render, and the provider re-renders with the whole apply flow
 * or admin panel (each session change, toast and refresh): the wallet would blink from connected to
 * reconnecting and back each time, and a restore could overtake the page's own
 * disconnect on sign out and leave wagmi half connected. With it on, wagmi restores
 * once (the wallet it used last first), in an effect after the step first mounts; until
 * then the step shows no wallet, and a wallet restored that way is never asked to sign.
 *
 * - One chain, PopDEX, which nothing reads from (lib/client/wallet/chain.ts).
 * - Only the wallets in wallets.ts. wagmi's own discovery of the browser's wallets
 *   (EIP-6963) is off, since its connectors would ask a wallet to switch network;
 *   wallets.ts runs the same discovery itself (announcedWallets) and lists every wallet
 *   that announces, named or not, behind connectors that never ask.
 */
export function createWalletConfig(projectId: string | null): Config {
  if (typeof window === 'undefined') throw new Error('The wallet config is created in the browser only.');
  const connectors = connectorsForWallets(walletGroups({ projectId, announced: announcedWallets(window) }), {
    appName: APP_NAME,
    // Shown by a wallet app connected through WalletConnect. Unused without a project id.
    appUrl: siteOrigin,
    // The Pinsider mark (app/icon.png, which Next serves at this path).
    appIcon: `${siteOrigin}/icon.png`,
    projectId: projectId ?? '',
  });
  return createConfig({
    chains: [popdexChain],
    transports: { [popdexChain.id]: http(POPDEX_RPC_URL) },
    connectors,
    multiInjectedProviderDiscovery: false,
    ssr: true,
  });
}
