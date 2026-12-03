/**
 * The Pinmaker API (crates/api), as the browser sees it: same origin, under /api, with the
 * session in an HttpOnly cookie. Types mirror the Rust handlers' JSON.
 */

export class ApiError extends Error {
  constructor(
    public status: number,
    message: string,
  ) {
    super(message);
  }
}

export async function api<T>(path: string, init?: { method?: 'GET' | 'POST'; body?: unknown; signal?: AbortSignal }): Promise<T> {
  const res = await fetch(`/api${path}`, {
    method: init?.method ?? 'GET',
    credentials: 'same-origin',
    headers: init?.body === undefined ? undefined : { 'content-type': 'application/json' },
    body: init?.body === undefined ? undefined : JSON.stringify(init.body),
    signal: init?.signal,
    cache: 'no-store',
  });
  const text = await res.text();
  let data: unknown = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = null;
  }
  if (!res.ok) {
    const msg = (data as { error?: string } | null)?.error ?? (res.status >= 500 ? 'The Pinmaker server could not be reached.' : `Request failed (${res.status}).`);
    throw new ApiError(res.status, msg);
  }
  return data as T;
}

// -- shapes -------------------------------------------------------------------------------

export type Network = 'mainnet' | 'testnet';
export type Mode = 'paper' | 'live';

export interface FeesInfo {
  pinmaker_fee_bps: number;
  referral_code: string;
  share_back: number;
  cashback_rate: number;
  live_referee_share: number | null;
  live_cashback_rate: number | null;
}

export interface FeedHealth {
  connected: boolean;
  last_ms: number | null;
  books: number;
  trades: number;
  resyncs: number;
  mid: number | null;
}

export interface Health {
  network: Network;
  heartbeat_ms: number;
  engine: { sessions: number; live_sessions: number; send_unlocked: boolean; live_enabled: boolean; feeds: Record<string, FeedHealth> };
  fees: FeesInfo;
  warnings: string[];
}

export interface MarketInfo {
  symbol: string;
  display: string;
  tick: number;
  lot: number;
  min_notional: number;
  max_leverage: number;
  session: string;
  open_now: boolean;
  mid: number | null;
  feed_connected: boolean;
}

export interface RiskDefaults {
  leverage: number;
  max_leverage: number;
  order_usd: number;
  daily_loss_limit_pct: number;
}

export interface MarketsResponse {
  markets: MarketInfo[];
  defaults: RiskDefaults;
}

export interface MarketEstimate {
  market: string;
  fills_per_hour: number;
  open_hours_per_day: number;
  volume_per_day_usd: number;
}

export interface Estimate {
  source: string;
  vip_level: number;
  maker_fee_bps: number;
  cashback_rate: number;
  volume_per_day_usd: number;
  fees_per_day_usd: number;
  cashback_per_day_usd: number;
  net_fees_per_day_usd: number;
  execution_cost_per_day_usd: [number, number];
  total_cost_per_day_usd: [number, number];
  cost_per_million_usd: [number, number];
  fees_per_million_usd: number;
  tickets_per_week: number;
  cost_per_ticket_usd: [number, number];
  ticket_ev_usd: number;
  markets: MarketEstimate[];
}

export interface Call {
  to: string;
  data: string;
}

export type AgentRole = 'trading' | 'safety';
export type AgentStatus = 'pending' | 'active' | 'revoked' | 'expired';

export interface AccountAgent {
  role: AgentRole;
  address: string;
  status: AgentStatus;
  expires_at_ms: number;
  on_popdex: boolean;
}

export interface Account {
  wallet: string;
  network: Network;
  balance: { available?: string; balance?: string; equity?: string; error?: string };
  settings: { vip_level?: string; position_mode?: string; fee_rates?: Record<string, { maker: string; taker: string }>; error?: string };
  referral: { bound_code?: string | null; status?: 'pinsider' | 'unbound' | 'other'; code?: string; cashback_rate?: number; error?: string };
  agents: AccountAgent[];
  agents_on_popdex: number | null;
  positions: { symbol: string; side: string; qty: string; upnl: string }[];
  open_orders: number | null;
  ready: { deposit: boolean; referral: boolean; trading_agent: boolean; safety_agent: boolean };
}

export interface PreparedAgent {
  role: AgentRole;
  agent: string;
  name: string;
  status: AgentStatus;
  expires_at_ms: number;
  call: Call | null;
}

export interface SessionConfig {
  markets: string[];
  margin_usd: number;
  leverage: number;
  order_usd: number;
  daily_loss_limit_pct: number;
  mode: Mode;
  /** Volume sessions started by post stop themselves here. */
  target_volume_usd?: number | null;
  origin?: 'web' | 'x';
  /** `trades`: long, short and close by post; quotes nothing. */
  kind?: 'volume' | 'trades';
}

export type SessionState = 'starting' | 'quoting' | 'stopping' | 'flattening' | 'verifying' | 'stopped' | 'needs_attention';

export interface MarketView {
  market: string;
  status: 'quoting' | 'manual' | 'closed_session' | 'reference_down' | 'feed_down' | 'waiting_for_book' | 'stopped';
  mid: number | null;
  position: number;
  position_usd: number;
  bid: [number, number] | null;
  ask: [number, number] | null;
  fills: number;
  volume_usd: number;
  fees_usd: number;
}

export interface Totals {
  fills: number;
  volume_usd: number;
  maker_share: number;
  fees_usd: number;
  cashback_usd: number;
  net_fees_usd: number;
  pnl_usd: number;
  pnl_with_cashback_usd: number;
  cost_per_million_usd: number | null;
  markout_cost_per_million_usd: number | null;
  tickets_est: number;
  cost_per_ticket_usd: number | null;
}

export interface Snapshot {
  id: number;
  wallet: string;
  mode: Mode;
  state: SessionState;
  reason: string;
  started_ms: number;
  updated_ms: number;
  config: SessionConfig;
  markets: MarketView[];
  totals: Totals;
  risk: { max_loss_usd: number; loss_used_pct: number; max_position_usd: number; tripped: string | null };
  open_orders: number;
  txs: number;
  flat_verified: boolean;
}

export interface SessionRecord {
  id: number;
  wallet: string;
  mode: Mode;
  state: string;
  started_ms: number;
  stopped_ms: number | null;
  stop_reason: string | null;
  stats: Snapshot | null;
}

export interface Fill {
  session_id: number;
  exec_id: string;
  market: string;
  side: 1 | -1;
  px: number;
  qty: number;
  fee: number;
  maker: boolean;
  ts_ms: number;
  mid: number | null;
  markout_5s: number | null;
}

export interface AuditEntry {
  seq: number;
  ts_ms: number;
  kind: string;
  detail: string;
}

export interface MegaPop {
  epoch: number;
  status: number;
  start_ms: number;
  end_ms: number;
  draw_ms: number;
  ticket_threshold_usd: number;
  ticket_cap: number;
  pool_usd: number;
  tickets?: number;
}

export function isFinal(s: SessionState): boolean {
  return s === 'stopped' || s === 'needs_attention';
}

// -- X ----------------------------------------------------------------------------------

export interface XSettings {
  mode: Mode;
  margin_usd: number;
  leverage: number;
  loss_limit_pct: number;
  order_usd: number;
  max_target_usd: number;
  daily_cap_usd: number;
  trades_enabled: boolean;
  max_trade_usd: number;
  muted: boolean;
  dm_reports: boolean;
}

export interface XLinkStatus {
  link: { handle: string; linked_ms: number } | null;
  bot_handle: string;
}

export interface XLinkCode {
  code: string;
  post: string;
  intent_url: string;
  expires_ms: number;
  bot_handle: string;
}

export interface XCommand {
  tweet_id: string;
  text: string;
  command: string | null;
  outcome: 'done' | 'refused' | 'error' | 'ignored' | 'not_linked' | 'muted' | 'rate_limited' | 'processing' | 'stale' | 'dry_run';
  reply: string | null;
  card: string | null;
  received_ms: number;
}
