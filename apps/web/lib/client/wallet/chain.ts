/*
 * Vendored from PopDEX-Campaign/apps/creator-web/lib/client/wallet/chain.ts (2026-11-25). See docs/DESIGN.md.
 */
import { defineChain } from 'viem';

/**
 * PopDEX's chain, the one the backend's sign-in message names (SIGN_IN_CHAIN_ID in
 * apps/creator-api/src/services/auth.ts).
 *
 * The wallet only signs a message, which needs no chain, so nothing here is ever sent to
 * this RPC: wagmi needs one chain and a transport to start, and that is all this is for.
 * The site never reads a balance, never asks a wallet to switch or add a network, and
 * never shows a network picker.
 *
 * The RPC answers eth_chainId with 0x888 (2184). The native currency is the one the
 * public chain registry (chainid.network) lists for chain 2184; it is never shown.
 */
export const POPDEX_CHAIN_ID = 2184;
export const POPDEX_RPC_URL = 'https://api.popdex.xyz/api/v1/web3/rpc';

export const popdexChain = defineChain({
  id: POPDEX_CHAIN_ID,
  name: 'PopDEX',
  nativeCurrency: { name: 'BGB', symbol: 'BGB', decimals: 18 },
  rpcUrls: { default: { http: [POPDEX_RPC_URL] } },
});
