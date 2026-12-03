/*
 * Vendored from PopDEX-Campaign/apps/creator-web/lib/client/wallet/sign-in.ts (2026-11-25,
 * the wallet-error part only). See docs/DESIGN.md.
 */
import { WALLET_ERRORS } from './copy';

// EIP-1193 and JSON-RPC codes a person can cause from their wallet.
const USER_REJECTED = 4001;
const UNAUTHORIZED = 4100;
const REQUEST_PENDING = -32002;
const UNRECOGNIZED_CHAIN = 4902;

const NETWORK_SWITCH = new Set(['SwitchChainError', 'ChainNotConfiguredError']);
const NOT_CONNECTED = new Set(['ConnectorNotConnectedError', 'ConnectorAccountNotFoundError', 'ConnectorUnavailableReconnectingError', 'ProviderNotFoundError']);

function causes(error: unknown): { code?: unknown; name?: unknown }[] {
  const chain: { code?: unknown; name?: unknown }[] = [];
  let current: unknown = error;
  for (let depth = 0; depth < 8 && typeof current === 'object' && current !== null; depth += 1) {
    chain.push(current as { code?: unknown; name?: unknown });
    current = (current as { cause?: unknown }).cause;
  }
  return chain;
}

/** Plain words for a wallet-side failure, or null when the error did not come from the wallet. */
export function walletErrorMessage(error: unknown): string | null {
  for (const cause of causes(error)) {
    if (cause.code === USER_REJECTED || cause.name === 'UserRejectedRequestError') return WALLET_ERRORS.rejected;
    if (cause.code === REQUEST_PENDING) return WALLET_ERRORS.pending;
    if (cause.code === UNAUTHORIZED) return WALLET_ERRORS.unauthorized;
    if (typeof cause.name === 'string' && NOT_CONNECTED.has(cause.name)) return WALLET_ERRORS.notConnected;
    if (cause.code === UNRECOGNIZED_CHAIN || (typeof cause.name === 'string' && NETWORK_SWITCH.has(cause.name))) return WALLET_ERRORS.network;
  }
  return null;
}
