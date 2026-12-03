/**
 * Number and text formats. Every figure the interface shows goes through one of these, set
 * in the mono face with tabular figures (Pinsider design system, section 14).
 */

const LOCALE = 'en-US';

/** $1,234.56 */
export function usd(value: number, digits = 2): string {
  if (!Number.isFinite(value)) return '$0.00';
  const s = Math.abs(value).toLocaleString(LOCALE, { minimumFractionDigits: digits, maximumFractionDigits: digits });
  return `${value < 0 ? '-' : ''}$${s}`;
}

/** $1,235 */
export function usdWhole(value: number): string {
  return usd(value, 0);
}

/** $1.5M, $120K, $940: chips, axes and dense cells only. */
export function usdCompact(value: number): string {
  const abs = Math.abs(value);
  const sign = value < 0 ? '-' : '';
  if (abs >= 1e9) return `${sign}$${trim(abs / 1e9)}B`;
  if (abs >= 1e6) return `${sign}$${trim(abs / 1e6)}M`;
  if (abs >= 1e3) return `${sign}$${trim(abs / 1e3)}K`;
  return `${sign}$${abs >= 10 ? abs.toFixed(0) : abs.toFixed(2)}`;
}

function trim(scaled: number): string {
  const digits = scaled >= 100 ? 0 : scaled >= 10 ? 1 : 2;
  return Number(scaled.toFixed(digits)).toString();
}

/** 1,234 */
export function count(value: number): string {
  return Math.round(value).toLocaleString(LOCALE);
}

/** 0.24 -> "24%" */
export function percent(fraction: number, digits = 0): string {
  return `${(fraction * 100).toFixed(digits)}%`;
}

/** Basis points of a fraction, e.g. 0.0001 -> "1.0 bps". */
export function bps(fraction: number, digits = 1): string {
  return `${(fraction * 1e4).toFixed(digits)} bps`;
}

/** 0x7099…79C8 */
export function shortAddress(address: string, lead = 6, tail = 4): string {
  if (!address) return '';
  if (address.length <= lead + tail + 1) return address;
  return `${address.slice(0, lead)}…${address.slice(-tail)}`;
}

/** 1 h 05 min, 12 min, 40 s */
export function duration(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  if (h < 48) return `${h} h ${String(m % 60).padStart(2, '0')} min`;
  return `${Math.floor(h / 24)} d ${h % 24} h`;
}

/** 14:05:09 UTC */
export function clockUtc(ms: number): string {
  return `${new Date(ms).toISOString().slice(11, 19)} UTC`;
}

/** Nov 24, 15:00 UTC */
export function shortMoment(ms: number): string {
  const d = new Date(ms);
  const month = d.toLocaleString(LOCALE, { month: 'short', timeZone: 'UTC' });
  return `${month} ${d.getUTCDate()}, ${d.toISOString().slice(11, 16)} UTC`;
}

/** Market symbol as people say it. */
export function marketName(symbol: string): string {
  if (symbol === 'TECH100USDT') return 'US100';
  return symbol.replace(/USDT$/, '');
}
