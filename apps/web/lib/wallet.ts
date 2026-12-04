// The user's own wallet, through the injected EIP-1193 provider. It signs the sign-in
// PopDEX's RPC. makrtakr's server never signs or sends for the user's wallet.


export interface Eip1193 {
  request(args: { method: string; params?: unknown[] }): Promise<unknown>;
  on?(event: string, listener: (...args: unknown[]) => void): void;
  removeListener?(event: string, listener: (...args: unknown[]) => void): void;
}

declare global {
  interface Window {
    ethereum?: Eip1193;
  }
}

export function provider(): Eip1193 | undefined {
  return typeof window === 'undefined' ? undefined : window.ethereum;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const toHex = (s: string) => `0x${Array.from(new TextEncoder().encode(s), (b) => b.toString(16).padStart(2, '0')).join('')}`;

/** True when the wallet reported that the user declined. */
export function declined(e: unknown): boolean {
  const code = e && typeof e === 'object' && 'code' in e ? (e as { code: unknown }).code : undefined;
  return code === 4001 || code === 'ACTION_REJECTED';
}

async function rpc<T>(url: string, method: string, params: unknown[]): Promise<T> {
  const res = await fetch(url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }),
  });
  const body = (await res.json()) as { result?: T; error?: { message?: string } };
  if (body.error) throw new Error(`PopDEX: ${body.error.message ?? 'request failed'}`);
  return body.result as T;
}

async function chainId(eth: Eip1193): Promise<number> {
  return Number.parseInt((await eth.request({ method: 'eth_chainId' })) as string, 16);
}

/** Sign-In with Ethereum (EIP-4361). */
export async function signIn(eth: Eip1193): Promise<Me> {
  const accounts = (await eth.request({ method: 'eth_requestAccounts' })) as string[];
  const account = accounts[0];
  if (!account) throw new Error('The wallet shared no account.');
  const n = await api<{ nonce: string; domain: string; uri: string; address: string }>(`/auth/nonce?address=${encodeURIComponent(account)}`);
  const message = [
    `${n.domain} wants you to sign in with your Ethereum account:`,
    n.address,
    '',
    'Sign in to makrtakr to link your X account and your wallet.',
    '',
    `URI: ${n.uri}`,
    'Version: 1',
    `Chain ID: ${await chainId(eth)}`,
    `Nonce: ${n.nonce}`,
    `Issued At: ${new Date().toISOString()}`,
  ].join('\n');
  const signature = (await eth.request({ method: 'personal_sign', params: [toHex(message), account] })) as string;
  return api<Me>('/auth/sign-in', { message, signature });
}

/**
 * One PopDEX setup action as an EIP-712 "UserAction" transaction: the wallet's nonce from
 * PopDEX's RPC, the typed data from makrtakr (only for a call it prepared for this wallet),
 * the wallet's signature, the 0x7f transaction from makrtakr, then PopDEX's RPC. The wallet
 * signs on whatever network it is on; it is never asked to add or switch one.
 */
export async function sendSetupCall(eth: Eip1193, rpcUrl: string, wallet: string, call: Call, onPhase: (p: string) => void): Promise<void> {
  onPhase('Preparing');
  const signature_chain_id = await chainId(eth);
  const nonce = Number.parseInt(await rpc<string>(rpcUrl, 'eth_getTransactionCount', [wallet, 'pending']), 16);
  const body = { to: call.to, data: call.data, nonce, signature_chain_id };
  const typed = await api<unknown>('/tx/typed-data', body);
  onPhase('Confirm it in your wallet');
  const signature = (await eth.request({ method: 'eth_signTypedData_v4', params: [wallet, JSON.stringify(typed)] })) as string;
  const { raw, hash } = await api<{ raw: string; hash: string }>('/tx/encode', { ...body, signature });
  onPhase('Sending to PopDEX');
  await rpc<string>(rpcUrl, 'eth_sendRawTransaction', [raw]);
  for (let i = 0; i < 40; i += 1) {
    const receipt = await rpc<{ status?: string } | null>(rpcUrl, 'eth_getTransactionReceipt', [hash]);
    if (receipt) {
      if (receipt.status !== '0x1') throw new Error(`PopDEX did not accept it (transaction ${hash}).`);
      return;
    }
    await sleep(750);
  }
  throw new Error('PopDEX has not confirmed it yet. Check again in a minute.');
}

/** Asks makrtakr to read the venue until `done` holds (a venue's API can lag a moment).
export async function confirmUntil(done: (m: Me) => boolean, path = '/confirm'): Promise<{ me: Me; ok: boolean }> {
  let me = await api<Me>(path, {});
  for (let i = 0; i < 9 && !done(me); i += 1) {
    await sleep(1500);
    me = await api<Me>(path, {});
  }
  return { me, ok: done(me) };
}

  return api<T>(path, { chain_id: await chainId(eth) });
}

/**
 * API itself.
 */
  onPhase('Confirm it in your wallet');
  const sig = (await eth.request({ method: 'eth_signTypedData_v4', params: [wallet, JSON.stringify(step.typed_data)] })) as string;
  const hex = sig.startsWith('0x') ? sig.slice(2) : sig;
  if (hex.length !== 130) throw new Error('The wallet returned an unexpected signature.');
  let v = Number.parseInt(hex.slice(128, 130), 16);
  if (v < 27) v += 27;
  const signature = { r: `0x${hex.slice(0, 64)}`, s: `0x${hex.slice(64, 128)}`, v };
  const res = await fetch(step.exchange_url, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ action: step.action, nonce: step.nonce, signature, vaultAddress: null }),
  });
  const body = (await res.json().catch(() => null)) as { status?: string; response?: unknown } | null;
  if (!res.ok || body?.status !== 'ok') {
    const why = typeof body?.response === 'string' ? body.response : `request failed (${res.status})`;
  }
}
