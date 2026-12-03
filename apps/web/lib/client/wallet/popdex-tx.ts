import { api, type Call, type Network } from '@/lib/api';

/**
 * The user's own wallet signs PopDEX setup actions (approve or revoke Pinmaker's agents,
 * bind the referral code) as EIP-712 "UserAction" transactions, which PopDEX accepts from a
 * wallet on any network: the signature carries the wallet's current chain, so the wallet
 * is never asked to switch or add one.
 *
 * Sequence: the wallet's nonce from PopDEX's RPC, the typed data from Pinmaker's API (the
 * same encoder the Rust tests check against PopDEX's sample code), the wallet's signature,
 * the 0x7f transaction from the API, then this page submits it to PopDEX's RPC itself.
 * Pinmaker's server never signs for the user's wallet and never submits these.
 */

export const POPDEX_RPC: Record<Network, string> = {
  mainnet: 'https://api.popdex.xyz/api/v1/web3/rpc',
  testnet: 'https://testnet-api.popdex.xyz/api/v1/web3/rpc',
};

export interface Eip1193 {
  request(args: { method: string; params?: unknown[] }): Promise<unknown>;
}

async function rpc<T>(network: Network, method: string, params: unknown[]): Promise<T> {
  const res = await fetch(POPDEX_RPC[network], {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
  });
  const body = (await res.json()) as { result?: T; error?: { message?: string } };
  if (body.error) throw new Error(`PopDEX: ${body.error.message ?? 'request failed'}`);
  return body.result as T;
}

export type SetupPhase = 'preparing' | 'signing' | 'submitting' | 'confirming';

export interface SetupResult {
  hash: string;
  /** True when the receipt says the transaction ran. A business result can still fail inside it. */
  executed: boolean;
}

export async function sendSetupCall(
  provider: Eip1193,
  wallet: string,
  call: Call,
  network: Network,
  onPhase?: (p: SetupPhase) => void,
): Promise<SetupResult> {
  onPhase?.('preparing');
  const chainHex = (await provider.request({ method: 'eth_chainId' })) as string;
  const signatureChainId = Number.parseInt(chainHex, 16);
  const nonce = Number.parseInt(await rpc<string>(network, 'eth_getTransactionCount', [wallet, 'pending']), 16);
  const typed = await api<unknown>('/tx/typed-data', { method: 'POST', body: { to: call.to, data: call.data, nonce, signature_chain_id: signatureChainId } });
  onPhase?.('signing');
  const signature = (await provider.request({ method: 'eth_signTypedData_v4', params: [wallet, JSON.stringify(typed)] })) as string;
  onPhase?.('submitting');
  const { raw, hash } = await api<{ raw: string; hash: string }>('/tx/encode', {
    method: 'POST',
    body: { to: call.to, data: call.data, nonce, signature_chain_id: signatureChainId, signature },
  });
  await rpc<string>(network, 'eth_sendRawTransaction', [raw]);
  onPhase?.('confirming');
  for (let i = 0; i < 40; i += 1) {
    const receipt = await rpc<{ status?: string } | null>(network, 'eth_getTransactionReceipt', [hash]);
    if (receipt) return { hash, executed: receipt.status === '0x1' };
    await new Promise((r) => setTimeout(r, 750));
  }
  return { hash, executed: false };
}
