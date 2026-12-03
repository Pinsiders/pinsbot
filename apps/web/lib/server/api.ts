import type { Health } from '@/lib/api';

/** The Rust API as the Next.js server reaches it (never the browser). */
const API_URL = (process.env.PINMAKER_API_URL ?? 'http://127.0.0.1:8787').replace(/\/$/, '');

/** Figures from config/fees.toml, used when the API cannot be read at render time. */
export const FALLBACK_FEES = {
  makerFeeBps: 1.0,
  takerFeeBps: 3.2,
  referralCode: 'PINSIDER',
  shareBack: 0.8,
  rebateRate: 0.5,
  megapopShare: 0.4,
} as const;

export interface FeeTerms {
  network: string | null;
  /** Live sessions open on this server (both gates). */
  liveOpen: boolean;
  code: string;
  /** Planned cashback (config/fees.toml). */
  plannedRate: number;
  /** What PopDEX shows for the code right now, when it could be read. */
  liveRate: number | null;
  /** What users get today: the live rate when known, the planned one otherwise. */
  rate: number;
  pinmakerFeeBps: number;
}

export async function feeTerms(): Promise<FeeTerms> {
  const planned = FALLBACK_FEES.shareBack * FALLBACK_FEES.rebateRate * (1 - FALLBACK_FEES.megapopShare);
  try {
    const res = await fetch(`${API_URL}/api/health`, { next: { revalidate: 60 }, signal: AbortSignal.timeout(2500) });
    if (!res.ok) throw new Error(String(res.status));
    const h = (await res.json()) as Health;
    const live = h.fees.live_cashback_rate;
    return {
      network: h.network,
      liveOpen: Boolean(h.engine.live_enabled && h.engine.send_unlocked),
      code: h.fees.referral_code,
      plannedRate: h.fees.cashback_rate,
      liveRate: live,
      rate: live ?? h.fees.cashback_rate,
      pinmakerFeeBps: h.fees.pinmaker_fee_bps,
    };
  } catch {
    return { network: null, liveOpen: false, code: FALLBACK_FEES.referralCode, plannedRate: planned, liveRate: null, rate: planned, pinmakerFeeBps: 0 };
  }
}
