// The redart API, through this site's /api proxy. Every write carries the x-redart
// header the server requires (a cross-site page cannot send it without CORS).

export interface Call {
  to: string;
  data: string;
}

export interface Step {
  kind: 'approve_agent' | 'replace_agent' | 'renew_agent' | 'authorize_fee' | 'revoke_agent' | 'revoke_fee';
  call: Call;
  agent?: string;
  expires_at_ms?: number;
  rate?: string;
}

  action: Record<string, unknown>;
  nonce: number;
  typed_data: unknown;
  exchange_url: string;
  agent?: string;
  expires_at_ms?: number;
  rate?: string;
}

export interface Fee {
  rate: string;
  builder: string;
}

export interface SiteConfig {
  bot: string;
  /** PopDEX's network, chain and RPC */
  network: 'mainnet' | 'testnet';
  chain_id: number;
  rpc: string;
  fee: Fee | null;
  /** where a post that names no exchange trades */
  min_trade_usd: number;
  max_trade_usd: number;
  max_leverage: number;
  agent_days: number;
  exec: 'paper' | 'live';
}

export interface XAccount {
  handle: string;
  user_id: string;
}

export interface Agent {
  address: string;
  status: 'pending' | 'active' | 'expired' | 'revoked';
  expires_at_ms: number;
}

/** One venue's setup for the signed-in wallet. */
export interface VenueStatus {
  agent: Agent | null;
  fee: (Fee & { authorized: boolean }) | null;
  ready: boolean;
  blocked: string | null;
}

export interface Me {
  wallet: string;
  x: XAccount | null;
  popdex: VenueStatus;
  /** true when at least one venue can trade */
  ready: boolean;
  blocked: string | null;
}

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}

export async function api<T>(path: string, body?: unknown): Promise<T> {
  const init: RequestInit = { credentials: 'same-origin', headers: { 'x-redart': '1' } };
  if (body !== undefined) {
    init.method = 'POST';
    init.headers = { 'x-redart': '1', 'content-type': 'application/json' };
    init.body = JSON.stringify(body);
  }
  const res = await fetch(`/api${path}`, init);
  const data: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    const msg = data && typeof data === 'object' && 'error' in data ? String((data as { error: unknown }).error) : `Request failed (${res.status})`;
    throw new ApiError(msg, res.status);
  }
  return data as T;
}
