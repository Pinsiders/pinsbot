// The PINS API, through this site's /api proxy. Every write carries the x-bot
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
  /** always PopDEX on PINS */
  /** the market codes the parser reads (the server's own table) */
  codes: Codes;
  /** commands the bot cannot read before an account is blocked */
  strikes_to_block: number;
  /** the X account blocked users message to be unblocked */
  admin: string;
  /** What is live on the server: its version, the app release it shipped in, its commit. */
  version?: { server: string; app: string; commit: string };
  min_trade_usd: number;
  agent_days: number;
  exec: 'paper' | 'live';
}

export interface Codes {
  /** [code, market] */
  ctc: [string, string][];
  /** [code, market, group] */
  ttc: [string, string, string][];
  /** [letter, what it is kept for] */
  reserved: [string, string][];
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
  /** commands the bot could not read, oldest first */
  strikes: Strike[];
  /** set when the account was blocked for them */
  blocked_ms: number | null;
}

export interface Strike {
  at_ms: number;
  text: string;
  reason: string;
}

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}

/**
 * The server is one process by design (one X stream per app, one store), so a deploy of it
 * leaves a gap of a few seconds while the new one takes over. The proxy answers 502, 503 or
 * 504 then, in plain text, before the request reaches the server, so asking again is safe; a
 * read also retries a dropped connection. About 10 s in all, then the error stands. An error
 * the server itself sends (JSON) is the answer and shows at once.
 */
const RETRY_MS = [400, 900, 1800, 3000, 4000];

const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

async function fetchRiding(url: string, init: RequestInit, read: boolean): Promise<Response> {
  for (let attempt = 0; ; attempt++) {
    const wait = RETRY_MS[attempt];
    try {
      const res = await fetch(url, init);
      if (wait === undefined || ![502, 503, 504].includes(res.status)) return res;
      if (res.headers.get('content-type')?.includes('application/json')) return res;
    } catch (e) {
      if (wait === undefined || !read) throw e;
    }
    await sleep(wait);
  }
}

export async function api<T>(path: string, body?: unknown): Promise<T> {
  const init: RequestInit = { credentials: 'same-origin', headers: { 'x-bot': '1' } };
  if (body !== undefined) {
    init.method = 'POST';
    init.headers = { 'x-bot': '1', 'content-type': 'application/json' };
    init.body = JSON.stringify(body);
  }
  const res = await fetchRiding(`/api${path}`, init, body === undefined);
  const data: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    const msg = data && typeof data === 'object' && 'error' in data ? String((data as { error: unknown }).error) : `Request failed (${res.status})`;
    throw new ApiError(msg, res.status);
  }
  return data as T;
}
