// The landing's demo reads a post the way the bot does (`command.rs`): a one-word turbo token
// by position, or the long form, word by word. The code tables come from the server
// (`/api/config`, the parser's own table); the rest is kept in step with `codes.rs` and
// `command.rs` by hand, and checked against the bot's parser on a corpus of posts. What the
// demo then answers follows `resolve.rs`, `pipeline.rs`, `maker.rs` and the PopDEX venue, on a
// demo balance with sample prices. Nothing here reaches the bot, and no order is ever placed.

import type { Codes } from './api';
import { MARKETS } from './markets';

// -- tables kept in step with codes.rs by hand ------------------------------------------------

/** Long names people write for a market (`codes.rs`, ALIASES), to the market's name. */
const ALIASES: Record<string, string> = {
  bitcoin: 'BTC', xbt: 'BTC', ether: 'ETH', ethereum: 'ETH', solana: 'SOL', ripple: 'XRP', tron: 'TRX', dogecoin: 'DOGE', pepe: 'KPEPE', monero: 'XMR',
  zcash: 'ZEC', chainlink: 'LINK', uniswap: 'UNI', cardano: 'ADA', avalanche: 'AVAX', litecoin: 'LTC', stellar: 'XLM', arbitrum: 'ARB', optimism: 'OP',
  aptos: 'APT', bittensor: 'TAO', worldcoin: 'WLD', dogwifhat: 'WIF', ethena: 'ENA', starknet: 'STRK', layerzero: 'ZRO', polygon: 'POL',
  spx: 'US500', spy: 'US500', sp500: 'US500', 's&p': 'US500', 's&p500': 'US500', us100: 'TECH100', ndx: 'TECH100', nasdaq: 'TECH100', nas100: 'TECH100',
  nasdaq100: 'TECH100', nikkei: 'JP225', nikkei225: 'JP225', kospi: 'KR200', kospi200: 'KR200', gold: 'XAU', silver: 'XAG', oil: 'CL', wti: 'CL', crude: 'CL',
  brent: 'BZ', spacex: 'SPCX', nvidia: 'NVDA', tesla: 'TSLA', apple: 'AAPL', microsoft: 'MSFT', google: 'GOOGL', alphabet: 'GOOGL', amazon: 'AMZN',
  facebook: 'META', netflix: 'NFLX', intel: 'INTC', broadcom: 'AVGO', oracle: 'ORCL', microstrategy: 'MSTR', coinbase: 'COIN', robinhood: 'HOOD',
  gamestop: 'GME', visa: 'V', sandisk: 'SNDK', micron: 'MU', hynix: 'SKHYNIX', qualcomm: 'QCOM', lilly: 'LLY', exxon: 'XOM', walmart: 'WMT', jpmorgan: 'JPM',
  pfizer: 'PFE', unitedhealth: 'UNH', moderna: 'MRNA', nebius: 'NBIS', cerebras: 'CBRS', supermicro: 'SMCI',
};

/** Names of markets PopDEX does not list (`codes.rs`, NOT_LISTED): read, then refused. */
const NOT_LISTED = new Set(['kas', 'shib', 'icp', 'qnt', 'okb', 'jst', 'openai', 'tsm', 'pltr', 'iren', 'baba', 'copper', 'natgas', 'platinum']);

/** Tickers and long names that are also everyday words: weak in the long form (`codes.rs`, WORDLIKE). */
const WORDLIKE = new Set(['near', 'link', 'hype', 'gram', 'coin', 'hood', 'meta', 'lit', 'pump', 'mon', 'ant', 'pol', 'trump', 'uni', 'dram', 'tao', 'wif', 'gold', 'silver', 'oil', 'crude', 'apple', 'oracle', 'intel', 'visa', 'spy']);

/** Words that carry no value (`command.rs`, FILLER). */
const FILLER = new Set(['open', 'position', 'pos', 'a', 'an', 'the', 'my', 'on', 'at', 'with', 'for', 'of', 'to', 'please', 'pls', 'market', 'size', 'usd', 'usdt', 'lev', 'leverage', 'now', 'me', 'i', 'want', 'go', 'in', 'and', 'trade', 'order', 'all']);

/** A character that is a letter or a digit, as Rust counts it (`is_alphanumeric`). */
const ALNUM = /\p{Alphabetic}|\p{N}/u;
/** A letter that is not ASCII, a look-alike character: it makes a post unreadable rather than half-read (`is_alphabetic`). */
const foreignLetter = (w: string) => [...w].some((c) => c.charCodeAt(0) > 127 && /\p{Alphabetic}/u.test(c));

export type Action = 'long' | 'short' | 'close' | 'cancel' | 'make-start' | 'make-stop';
/** The venue: PopDEX, the only one. */
export type Exchange = 'popdex';
const exchangeWord = (w: string): Exchange | null => (w === 'pd' || w === 'popdex' || w === '*' ? 'popdex' : null);
const actionWord = (w: string): Action | null => (w === 'long' ? 'long' : w === 'short' ? 'short' : w === 'close' ? 'close' : w === 'cancel' ? 'cancel' : null);

/** What a word did in a post: for the demo's display only. */
export type Role = 'action' | 'leverage' | 'market' | 'size' | 'price' | 'limit' | 'make' | 'venue' | 'none';

/** What the parser could read (`command.rs`, `Parsed`); null is for the resolver to settle or refuse. */
export type Parsed = {
  action: Action | null;
  /** The market's name, in capitals, as the bot names it. */
  market: string | null;
  exchange: Exchange | null;
  /** USD, rounded to cents. */
  usd: number | null;
  /** A share of the available balance, in percent. */
  pct: number | null;
  leverage: number | null;
  /** A limit order's price; null is a market order. */
  limit: number | null;
  /** Conflicts and unreadable values, in the words a reply can quote. */
  problems: string[];
  turbo: boolean;
  /** The whole post was a turbo token the bot could not read: why. No reply; it counts toward the block. */
  mistake: string | null;
  extraWords: boolean;
  /** The words as they were written, and what each did: for the demo's display only. */
  written: { action: string; leverage: string; market: string; size: string; price: string };
  roles: [word: string, role: Role][];
};

/** A parse with nothing in it yet. A new one every time: nothing of one post may be left in the next. */
const blank = (): Parsed => ({
  action: null,
  market: null,
  exchange: null,
  usd: null,
  pct: null,
  leverage: null,
  limit: null,
  problems: [],
  turbo: false,
  mistake: null,
  extraWords: false,
  written: { action: '', leverage: '', market: '', size: '', price: '' },
  roles: [],
});

/** A parse with its words as they were written (`written`). */
const writtenUp = (written: Parsed['written']): Parsed => ({ ...blank(), written });

type Tables = { ctc: Map<string, string>; ttc: Map<string, string>; reserved: Set<string>; spelled: Map<string, string> };
let cached: { codes: Codes; t: Tables } | null = null;

/** The server's tables, keyed by code, with each market's own spelling kept (PopDEX writes kPEPE). */
function tables(codes: Codes): Tables {
  if (cached?.codes === codes) return cached.t;
  const t: Tables = { ctc: new Map(), ttc: new Map(), reserved: new Set(), spelled: new Map() };
  for (const [c, m] of codes.ctc) {
    t.ctc.set(c, m.toUpperCase());
    t.spelled.set(m.toUpperCase(), m);
  }
  for (const [c, m] of codes.ttc) {
    t.ttc.set(c, m.toUpperCase());
    t.spelled.set(m.toUpperCase(), m);
  }
  for (const [r] of codes.reserved) t.reserved.add(r);
  cached = { codes, t };
  return t;
}

// -- words (command.rs) ------------------------------------------------------------------------

/** Persian and Arabic digits and separators as ASCII, then NFKC and lowercase (`normalize`). */
function normalize(text: string): string {
  const ascii = [...text]
    .map((c) => {
      const cp = c.codePointAt(0) ?? 0;
      if (cp >= 0x6f0 && cp <= 0x6f9) return String(cp - 0x6f0);
      if (cp >= 0x660 && cp <= 0x669) return String(cp - 0x660);
      if (c === '\u066b') return '.';
      if (c === '\u066c') return ',';
      return c;
    })
    .join('');
  return ascii.normalize('NFKC').toLowerCase();
}

const PUNCT = /^[,.!?;:"'()[\]]+|[,.!?;:"'()[\]]+$/g;
/** Punctuation at either end dropped (`trim_punct`). */
const trimPunct = (w: string) => w.replace(PUNCT, '');
const whitespace = (text: string) => text.split(/\s+/).filter(Boolean);
/** A word's length in bytes, as Rust counts it. */
function byteLen(w: string): number {
  let n = 0;
  for (const c of w) {
    const cp = c.codePointAt(0)!;
    n += cp < 0x80 ? 1 : cp < 0x800 ? 2 : cp < 0x10000 ? 3 : 4;
  }
  return n;
}

/** A limit price: digits with an optional decimal part, thousands commas, `k` or `m`, and a `$` on either side (`price_value`). */
function priceValue(w: string): number | null {
  const s0 = w.replace(/^\$+|\$+$/g, '');
  const s = s0.endsWith('k') || s0.endsWith('m') ? s0.slice(0, -1) : s0;
  const mult = s0.endsWith('k') ? 1_000 : s0.endsWith('m') ? 1_000_000 : 1;
  if (!s || !/^[0-9]/.test(s) || !/^[0-9,.]*$/.test(s)) return null;
  const dot = s.indexOf('.');
  const [int = '', frac = ''] = dot < 0 ? [s, ''] : [s.slice(0, dot), s.slice(dot + 1)];
  if (frac.includes(',') || frac.includes('.')) return null;
  if (int.includes(',')) {
    const [head = '', ...rest] = int.split(',');
    if (head === '' || head.length > 3 || rest.some((g) => g.length !== 3)) return null;
  }
  const price = Number(`${int.replace(/,/g, '')}.${frac || '0'}`) * mult;
  return price > 0 && Number.isFinite(price) ? price : null;
}

/** An amount written as money, not a bare number: `$500`, `500$`, `500usd`, `2k`, `1.5m` (`marked_money`). */
const markedMoney = (w: string) => w.includes('$') || /usd(t)?$/.test(w) || /[km]$/.test(w);

const NONE = Symbol('not an amount');
const ERR = Symbol('unreadable');
/** `10`, `10$`, `$10`, `10usd`, `1.5k`, `50,000`, `12.5`, or null for a word that is not an amount (`amount`). */
function amount(w: string): number | typeof NONE | typeof ERR {
  let s = w.replace(/^\$+|\$+$/g, '').replace(/usdt$|usd$/, '');
  const mult = s.endsWith('k') ? 1_000 : s.endsWith('m') ? 1_000_000 : 1;
  if (mult !== 1) s = s.slice(0, -1);
  if (!s || !/^[0-9]/.test(s) || !/^[0-9,.]*$/.test(s)) return NONE;
  const dot = s.indexOf('.');
  const [int = '', frac = ''] = dot < 0 ? [s, ''] : [s.slice(0, dot), s.slice(dot + 1)];
  if (frac.includes(',') || frac.includes('.')) return ERR;
  // commas only as thousands separators, in groups of three
  if (int.includes(',')) {
    const [head = '', ...rest] = int.split(',');
    if (head === '' || head.length > 3 || rest.some((g) => g.length !== 3)) return ERR;
  }
  const usd = Math.round(Number(`${int.replace(/,/g, '')}.${frac || '0'}`) * mult * 100) / 100;
  return usd > 0 && Number.isFinite(usd) ? usd : ERR;
}

/** `50p` (and `50%` in the long form): a share of the balance, more than 0 and at most 100 (`percent`). */
function percent(w: string, signToo: boolean): number | typeof NONE | typeof ERR {
  const n = w.endsWith('p') ? w.slice(0, -1) : signToo && w.endsWith('%') ? w.slice(0, -1) : null;
  if (n === null) return NONE;
  if (!n || !/^[0-9]/.test(n) || !/^[0-9.]+$/.test(n)) return NONE;
  const v = Number(n);
  return Number.isNaN(v) ? ERR : v > 0 && v <= 100 ? v : ERR;
}

/** A bare whole number that can be a leverage: 1 to 3 digits (`whole_leverage`). */
const wholeLeverage = (n: string): number | null => (/^\d{1,3}$/.test(n) && Number(n) > 0 ? Number(n) : null);
/** `10x` or `x10` (`leverage`). */
const leverageWord = (w: string): number | null => (w.endsWith('x') ? wholeLeverage(w.slice(0, -1)) : w.startsWith('x') ? wholeLeverage(w.slice(1)) : null);

// -- markets (codes.rs) ------------------------------------------------------------------------

/** The market a turbo code names (`turbo_market`), or null: unknown or reserved. */
function turboMarket(code: string, t: Tables): string | null {
  const coded = t.ctc.get(code) ?? t.ttc.get(code);
  if (coded !== undefined) return coded;
  const alias = ALIASES[code];
  if (alias !== undefined) return alias;
  if (t.reserved.has(code)) return null;
  const up = code.toUpperCase();
  return MARKETS[up] !== undefined || NOT_LISTED.has(code) ? up : null;
}

/** The market a long-form word names, and whether it is strong (`word_market`). */
function wordMarket(w: string, cashtag: boolean, t: Tables): [market: string, strong: boolean] | null {
  if (w === 'a' || w === 'an' || w === 'at' || t.reserved.has(w)) return null;
  const weakShape = byteLen(w) <= 2 || WORDLIKE.has(w);
  const coded = t.ctc.get(w) ?? t.ttc.get(w);
  if (coded !== undefined) return [coded, cashtag || w.length > 2];
  const alias = ALIASES[w];
  if (alias !== undefined) return [alias, cashtag || !weakShape];
  const up = w.toUpperCase();
  if (MARKETS[up] !== undefined) return [up, cashtag || !weakShape];
  return NOT_LISTED.has(w) ? [up, true] : null;
}

// -- the parser (command.rs) -------------------------------------------------------------------

type Turbo = { kind: 'trade'; p: Parsed } | { kind: 'mistake'; why: string } | null;

/** A one-word turbo token, read strictly by position (`turbo`): a complete command, a mistake, or not a token. */
function turbo(w: string, t: Tables): Turbo {
  if (!/^[\x20-\x7e]+$/.test(w) || byteLen(w) < 2) return null;
  const attempt = /[0-9]/.test(w);
  const miss = (why: string): Turbo => (attempt ? { kind: 'mistake', why } : null);
  const first = w[0];
  const rest = w.slice(1);
  if (first === 'c') {
    if (!/^[a-z]+$/.test(rest)) return miss(`a close takes only a market code ("${w}")`);
    const market = turboMarket(rest, t);
    return market ? { kind: 'trade', p: { ...writtenUp({ action: 'c', leverage: '', market: rest, size: '', price: '' }), action: 'close', market, turbo: true, roles: [['c', 'action'], [rest, 'market']] } } : null;
  }
  if (first !== 'l' && first !== 's') return null;
  const lev = rest.match(/^[0-9]*/)![0];
  const after = rest.slice(lev.length);
  const code = after.match(/^[a-z]*/)![0];
  const amt = after.slice(code.length);
  if (!code) return miss(`no market code ("${w}")`);
  let leverage: number | null = null;
  if (lev) {
    if (Number(lev) <= 0 || lev.length > 3) return miss(`leverage ${lev} cannot be used ("${w}")`);
    leverage = Number(lev);
  }
  const market = turboMarket(code, t);
  if (!market) return miss(t.reserved.has(code) ? `"${code}" is a reserved code ("${w}")` : `unknown market code "${code}" ("${w}")`);
  let usd: number | null = null;
  let pct: number | null = null;
  if (amt.endsWith('p')) {
    const v = percent(amt, false);
    if (v === NONE || v === ERR) return miss(`the percent must be more than 0 and at most 100 ("${w}")`);
    pct = v;
  } else if (amt !== '') {
    const v = amount(amt);
    if (v === NONE || v === ERR) return miss(`unreadable amount "${amt}" ("${w}")`);
    usd = v;
  }
  return {
    kind: 'trade',
    p: {
      ...writtenUp({ action: first, leverage: lev, market: code, size: amt, price: '' }),
      action: first === 'l' ? 'long' : 'short',
      market,
      usd,
      pct,
      leverage,
      turbo: true,
      roles: [[first, 'action'], [lev, 'leverage'], [code, 'market'], [amt, 'size']].filter(([word]) => word !== '') as [string, Role][],
    },
  };
}

/**
 * Reads a post's own text (`parse`). Never fails: what it cannot read goes into `problems`. A
 * turbo token is the whole post apart from handles, links, emoji and hashtags; anything else is
 * the long form.
 */
export function parse(text: string, codes: Codes): Parsed {
  const t = tables(codes);
  const norm = normalize(text);
  const words = whitespace(norm)
    .filter((w) => !w.startsWith('@') && !w.startsWith('http://') && !w.startsWith('https://'))
    .map(trimPunct)
    .filter(Boolean);
  const core = words.filter((w) => ALNUM.test(w) && !w.startsWith('#'));
  if (core.length === 1) {
    const one = turbo(core[0]!, t);
    if (one?.kind === 'mistake') return { ...blank(), mistake: one.why, turbo: true };
    if (one) return one.p;
  }

  const p: Parsed = blank();
  const set = <T>(slot: { v: T | null }, v: T, kind: string, word: string) => {
    if (slot.v !== null && slot.v !== v) p.problems.push(`two ${kind}s ("${word}")`);
    else slot.v = v;
  };
  const action: { v: Action | null } = { v: null };
  const exchange: { v: Exchange | null } = { v: null };
  const leverage: { v: number | null } = { v: null };
  const limit: { v: number | null } = { v: null };
  const pct: { v: number | null } = { v: null };
  const usd: { v: number | null } = { v: null };
  const role = (w: string, r: Role) => p.roles.push([w, r]);

  // `@60000` reads like a limit price but is a mention on X, so it never passes for one. Only
  // after the handles a reply starts with: X puts the thread's handles there.
  let past = false;
  for (const w of whitespace(norm).map(trimPunct)) {
    if (!past && w.startsWith('@')) continue;
    past = true;
    if (w.startsWith('@') && priceValue(w.slice(1)) !== null) p.problems.push(`a limit price is written as limit ${w.slice(1)}, not ${w}`);
  }

  // amounts as read: (usd, written as money, word). A bare one may turn out to be the leverage.
  const amounts: [number, boolean, string][] = [];
  let afterLimit = false;
  let afterLev = false;
  let make = false;
  let start = false;
  let stop = false;
  const strong: [string, string][] = [];
  const weak: [string, string][] = [];
  for (const w of words) {
    if (w === '*') {
      exchange.v = 'popdex';
      role(w, 'venue');
      continue;
    }
    if (!ALNUM.test(w) || w.startsWith('#')) continue; // punctuation, emoji, hashtags
    if (foreignLetter(w)) {
      p.problems.push(`an unreadable word ("${w}")`);
      role(w, 'none');
      continue;
    }
    const cashtag = w.startsWith('$') && /^[a-z]/.test(w.slice(1));
    const word = cashtag ? w.slice(1) : w;
    const levFollows = afterLev;
    afterLev = word === 'lev' || word === 'leverage';
    const limitFollows = afterLimit;
    afterLimit = word === 'limit';
    if (limitFollows) {
      const price = priceValue(w);
      if (price === null) p.problems.push(`a limit needs its price right after it ("limit ${w}")`);
      else {
        set(limit, price, 'price', w);
        p.written.price = w;
      }
      role(w, price === null ? 'none' : 'price');
      continue;
    }
    if (word === 'limit') {
      role(w, 'limit');
      continue;
    }
    make ||= word === 'make';
    start ||= word === 'start';
    stop ||= word === 'stop';
    if (word === 'make' || word === 'start' || word === 'stop') {
      role(w, 'make');
      continue;
    }
    const a = actionWord(word);
    const e = exchangeWord(word);
    const afterLevWord = levFollows ? wholeLeverage(word) : null;
    if (a !== null) {
      set(action, a, 'action', word);
      p.written.action ||= word;
      role(w, 'action');
    } else if (e !== null) {
      exchange.v = e;
      role(w, 'venue');
    } else if (word === 'usd' || word === 'usdt') {
      // `500 usd`: the number before is money
      const last = amounts.at(-1);
      if (last) last[1] = true;
      role(w, 'none');
    } else if (FILLER.has(word)) {
      role(w, 'none');
    } else if (afterLevWord !== null) {
      set(leverage, afterLevWord, 'leverage', word);
      p.written.leverage ||= word;
      role(w, 'leverage');
    } else {
      const market = wordMarket(word, cashtag, t);
      const lev = market === null ? leverageWord(word) : null;
      const shareRead = market === null && lev === null ? percent(w, true) : NONE;
      if (market !== null) {
        const list = market[1] ? strong : weak;
        if (!list.some(([old]) => old === market[0])) list.push([market[0], word]);
        role(w, 'market');
      } else if (lev !== null) {
        set(leverage, lev, 'leverage', word);
        p.written.leverage ||= word;
        role(w, 'leverage');
      } else {
        // a percent out of range is a problem, and the word goes on to be read as anything else
        let share: number | null = null;
        if (shareRead === ERR) p.problems.push(`a percent must be more than 0 and at most 100 ("${w}")`);
        else if (shareRead !== NONE) share = shareRead;
        const u = share === null ? amount(w) : NONE;
        if (share !== null) {
          set(pct, share, 'size', w);
          p.written.size ||= w;
        } else if (u === ERR) p.problems.push(`an unreadable amount ("${w}")`);
        else if (u !== NONE) amounts.push([u, markedMoney(w), w]);
        else p.extraWords = true;
        role(w, share === null && (u === NONE || u === ERR) ? 'none' : 'size');
      }
    }
  }
  if (afterLimit) p.problems.push('a limit needs its price right after it ("limit")');

  // A size written as money or a percent, and one bare whole number beside it: that number is
  // the leverage (`long btc 500$ 25`, `long eth 50% 10`). Two bare numbers stay two sizes.
  const markedSize = pct.v !== null || amounts.some(([, money]) => money);
  const bare = amounts.flatMap(([v, money], i) => (money ? [] : [i]));
  if (leverage.v === null && markedSize && bare.length === 1) {
    const [v, , word] = amounts[bare[0]!]!;
    const l = wholeLeverage(word);
    if (l !== null) {
      amounts.splice(bare[0]!, 1);
      leverage.v = l;
      p.written.leverage ||= word;
      p.roles = p.roles.map(([x, r]) => (x === word && r === 'size' ? ([word, 'leverage'] as [string, Role]) : [x, r] as [string, Role]));
    }
  }
  for (const [v, , word] of amounts) {
    set(usd, v, 'size', word);
    p.written.size ||= word;
  }
  if (usd.v !== null && pct.v !== null) p.problems.push('two sizes (an amount and a percent)');
  // a weak word passed over for a stronger one is an extra word too ("long btc for me n u")
  if (strong.length > 0 && weak.length > 0) p.extraWords = true;
  const markets = strong.length === 0 ? weak : strong;
  p.market = markets.length === 1 ? markets[0]![0] : null;
  if (markets.length >= 2) p.problems.push(`two markets ("${markets[1]![1]}")`);
  for (const [, word] of markets) p.written.market ||= word;

  if (make && (start || stop)) {
    if (start && stop) p.problems.push('make start or make stop, not both');
    if (action.v === null) {
      action.v = stop ? 'make-stop' : 'make-start';
      p.written.action = stop ? 'make stop' : 'make start';
      if (usd.v !== null || pct.v !== null || limit.v !== null) p.problems.push('market making quotes with your balance, so it takes no amount');
      // DMM is the two commands alone (the owner's call on 2026-12-09)
      if (action.v === 'make-stop' && (p.market !== null || leverage.v !== null)) p.problems.push('make stop takes nothing after it: it stops every market');
      else if (p.market !== null || leverage.v !== null)
        p.problems.push('make start takes no market and no leverage: it quotes BTC, ETH, gold, the S&P 500 and the Nasdaq 100 at 10x');
    } else {
      // beside another command they are only words, as they always were
      p.extraWords = true;
    }
  } else {
    // `make`, `start` and `stop` are commands only together
    p.extraWords ||= make || start || stop;
  }

  return { ...p, action: action.v, exchange: exchange.v, leverage: leverage.v, limit: limit.v, pct: pct.v, usd: usd.v };
}

// -- what it adds up to (Parsed) ----------------------------------------------------------------

/** A long or short with no amount: it opens with the whole available balance. */
export const wholeBalance = (p: Parsed) => (p.action === 'long' || p.action === 'short') && p.usd === null && p.pct === null;

/** A command with no amount among other words: an opinion or a question, never a trade and never a strike. */
export const opinion = (p: Parsed) => p.extraWords && (wholeBalance(p) || p.action === 'close' || p.action === 'cancel' || p.action === 'make-start' || p.action === 'make-stop');

/** Every field the action needs is present and nothing conflicts. */
export const complete = (p: Parsed) => p.problems.length === 0 && !opinion(p) && (p.action === 'make-start' || p.action === 'make-stop' ? true : p.action !== null && p.market !== null);

/** A trade, or a try at one: only these get a reply. */
export const isTrade = (p: Parsed) =>
  !opinion(p) &&
  (complete(p) || [p.action !== null, p.market !== null, p.usd !== null || p.pct !== null].filter(Boolean).length >= 2);

// -- numbers as the bot writes them (pipeline.rs) -----------------------------------------------

export const withCommas = (v: number, decimals: number): string => {
  const [whole = '0', frac] = Math.abs(v).toFixed(decimals).split('.');
  return `${v < 0 ? '-' : ''}${whole.replace(/\B(?=(\d{3})+(?!\d))/g, ',')}${frac === undefined ? '' : `.${frac}`}`;
};
export const qtyWords = (q: number) => Math.abs(q).toFixed(6).replace(/\.?0+$/, '');
export const priceWords = (px: number): string => {
  if (px >= 1 || px <= 0) return withCommas(px, 2);
  return px.toFixed(Math.max(3 - Math.floor(Math.log10(px)), 2)).replace(/(\.\d*?)0+$/, '$1').replace(/\.$/, '');
};
export const signedUsd = (v: number) => (v === 0 ? '$0.00' : `${v < 0 ? '-' : '+'}$${Math.abs(v) >= 0.01 ? withCommas(Math.abs(v), 2) : Math.abs(v).toFixed(4).replace(/0+$/, '')}`);
/** A number as Rust prints it: `10`, `0.1`, `46554`. */
const disp = (n: number) => (Number.isInteger(n) ? String(BigInt(n)) : String(n));
/** 5.83 s, 1 min 05 s, 2 h 13 min, 1 d 4 h: a limit can take long to fill. */
export function durationWords(ms: number): string {
  ms = Math.max(0, Math.trunc(ms));
  if (ms < 60_000) return `${(ms / 1000).toFixed(2)} s`;
  if (ms < 3_600_000) return `${Math.trunc(ms / 60_000)} min ${String(Math.trunc((ms % 60_000) / 1000)).padStart(2, '0')} s`;
  if (ms < 86_400_000) return `${Math.trunc(ms / 3_600_000)} h ${Math.trunc((ms % 3_600_000) / 60_000)} min`;
  return `${Math.trunc(ms / 86_400_000)} d ${Math.trunc((ms % 86_400_000) / 3_600_000)} h`;
}
/** The first letter in capitals, for a line of its own. */
const sentence = (s: string) => s.trim().replace(/\.+$/, '').replace(/^./, (c) => c.toUpperCase());
/** Nothing was executed: the reason, and how to write it when that helps. */
const notExecuted = (why: string, example: string | null): Reply => ({ lines: ['⛔ Not executed', `📝 ${sentence(why)}`, ...(example ? [`💡 Try: ${example}`] : [])] });

// -- the demo's balance, prices and rules ---------------------------------------------------------

/** The demo's balance. */
export const DEMO_BALANCE = 1_000;
/** `BOT_MIN_TRADE_USD`: a market's minimum is raised to it. */
const MIN_TRADE_USD = 15;
/** What an open's fees take of its position, as room kept for them: the Builder fee and PopDEX's taker fee. */
const FEE_ROOM = 0.002;
/** How long a fill takes from the post (measured: 4.7 to 5.0 s), an order a little less, a close a little more. */
export const FILL_MS = 4_800;
const ORDER_MS = 4_300;
const CLOSE_MS = 5_300;
/** How long the demo waits before a resting limit fills and its second reply comes. */
export const REST_MS = 3_200;
/** Market making as the server runs it by default (`maker.rs`, Settings): each quote's size, and the room both sides need. */
export const QUOTE_USD = 25;
/** The largest a side's quote grows to (`BOT_MAKER_MAX_QUOTE_USD`, DMM v3). */
export const MAX_QUOTE_USD = 200;
/** DMM's markets (`BOT_MAKER_MARKETS`), as a reply names them, and its leverage. */
export const MAKER_MARKETS = ['BTC', 'ETH', 'Gold', 'S&P 500', 'Nasdaq 100'];
export const MAKER_LEVERAGE = 10;
const MARGIN_ROOM = 2.2;
const VENUE = 'PopDEX';

/** A position the demo holds, for a close to close. */
export type Held = { market: string; long: boolean; usd: number; leverage: number; qty: number; px: number };
/** A limit order on the demo's book. */
export type Resting = { market: string; side: 1 | -1; qty: number; price: number; leverage: number; closing: boolean };
/** A market making run in the demo. */
export type Run = { market: string; leverage: number; quoteUsd: number; capUsd: number; balanceUsd: number; startedAt: number };
/** What the demo holds, in the visitor's browser only. */
export type Demo = { held: Held | null; resting: Resting | null; run: Run | null };

/** What PINS answers: the reply's lines, and a later reply when a limit rests (`follow`). */
export type Reply = { lines: string[]; follow?: string[] };

/** The largest position `available` opens at `lev`, with `fee` of its value kept for fees (`fits`). */
const fits = (available: number, lev: number, fee: number) => Math.floor(((available * lev) / (1 + lev * fee)) * 100) / 100;

type Size = { kind: 'usd'; usd: number } | { kind: 'share'; pct: number };
type Sizing = { leverage: number; usd: number; implied: boolean; shrunk: boolean; share: number | null };

/** Leverage and size for an open (`resolve.rs`, `sizing`). */
export function sizing(size: Size, written: number | null, available: number, venueMax: number, fee: number): Sizing | { error: string } {
  const max = Math.max(venueMax, 1);
  if (written !== null && (written === 0 || written > max)) return { error: `${written}x is above this market's ${max}x maximum` };
  if (size.kind === 'share') {
    if (available <= 0) return { error: 'there is no available balance' };
    const leverage = written ?? 1;
    return { leverage, usd: fits((available * size.pct) / 100, leverage, fee), implied: false, shrunk: false, share: size.pct };
  }
  if (written !== null) return { leverage: written, usd: size.usd, implied: false, shrunk: false, share: null };
  if (available <= 0) return { error: 'there is no available balance' };
  const leverage = size.usd <= available ? 1 : Math.min(Math.max(Math.floor(size.usd / available + 1e-9), 1), max);
  const room = fits(available, leverage, fee);
  return { leverage, usd: Math.min(size.usd, room), implied: leverage > 1, shrunk: room < size.usd, share: null };
}

type Spec = { lot: number; tick: number; minQty: number; minNotional: number; max: number };
const specOf = (market: string): Spec | null => {
  const m = MARKETS[market];
  return m ? { lot: m.lot, tick: m.tick, minQty: m.minQty, minNotional: Math.max(m.min, MIN_TRADE_USD), max: m.max } : null;
};

/** Base quantity for `usd` at `px`, floored to the lot (`venues`, `size`). */
const sizeQty = (usd: number, px: number, lot: number) => Math.floor(usd / px / lot + 1e-9) * lot;

/** The position after rounding down to the lot must reach the market's minimum (`check_notional`). */
function checkNotional(notional: number, spec: Spec, px: number, name: string): string | null {
  const need = Math.max(spec.minNotional, spec.minQty * px);
  if (notional + 1e-9 >= need) return null;
  const step = spec.lot * px;
  // rounded up to the cent, so the amount named really is enough
  const smallest = Math.ceil(Math.ceil(need / step - 1e-9) * step * 100 - 1e-6) / 100;
  const min = Math.abs(need - Math.round(need)) < 1e-9 ? need.toFixed(0) : need.toFixed(2);
  return `the smallest ${name} trade is $${min}; ${name} trades in steps of $${step.toFixed(2)} at this price, so use $${smallest.toFixed(2)} or more`;
}

/** `price` on the market's tick, up or down (`on_tick`). */
const onTick = (price: number, tick: number, up: boolean): number => {
  if (tick <= 0) return price;
  const n = up ? Math.ceil(price / tick - 1e-9) : Math.floor(price / tick + 1e-9);
  return Math.round(n * tick * 1e10) / 1e10;
};

/** A limit on the wrong side of the price by more than PopDEX's band (10%) is refused here (`within_band`). */
const withinBand = (price: number, touch: number, side: 1 | -1, name: string): string | null =>
  side > 0 && price > touch * 1.1 ? `a buy limit on ${name} can be at most 10% above the price, ${disp(touch)}`
  : side < 0 && price < touch * 0.9 ? `a sell limit on ${name} can be at most 10% below the price, ${disp(touch)}`
  : null;

// -- replies (pipeline.rs, maker.rs) -------------------------------------------------------------

/** 📈 PnL: +$3.64 · ROE +7.28%, without the line break the reply adds it with. */
function pnlWords(usd: number, roe: number | null): string {
  let line = `${usd < 0 ? '📉' : '📈'} PnL: ${signedUsd(usd)}`;
  if (roe !== null) {
    // two places under 10%, so a small move never reads as 0.0%
    line += ` · ROE ${roe < 0 ? '' : '+'}${roe.toFixed(Math.abs(roe) < 10 ? 2 : 1)}%`;
  }
  return line;
}

/** The reply to an opened position, one line for each thing (`opened_reply`). */
const openedReply = (side: 1 | -1, name: string, usd: number, leverage: number, qty: number, px: number, notes: string[]): string[] => [
  `${side > 0 ? '🟢 Long' : '🔴 Short'} ${name} · ${leverage}x`,
  `💵 Size: $${withCommas(usd, 2)}`,
  `🎯 ${side > 0 ? 'Bought' : 'Sold'} ${qtyWords(qty)} ${name} at ${priceWords(px)}`,
  ...notes.map((n) => `📝 ${n}`),
  `⚡ Post to fill: ${durationWords(FILL_MS)}`,
  `🏦 ${VENUE}`,
];

/** The reply to a closed position, with its PnL (`closed_reply`). */
const closedReply = (name: string, was: 'long' | 'short', qty: number, px: number, pnl: { usd: number; roe: number | null }): string[] => [
  `✅ Closed ${name} ${was}`,
  `🎯 ${was === 'long' ? 'Sold' : 'Bought'} ${qtyWords(qty)} ${name} at ${priceWords(px)}`,
  pnlWords(pnl.usd, pnl.roe),
  `⚡ Post to fill: ${durationWords(CLOSE_MS)}`,
  `🏦 ${VENUE}`,
];

/** The reply to a limit order put on the book: what waits, and that a reply follows its fill (`limit_placed_reply`). */
const limitPlacedReply = (r: Resting, name: string, usd: number | null, notes: string[]): string[] => {
  const buy = r.side > 0;
  return [
    ...(r.closing ? [`📌 Limit close: ${name} ${buy ? 'short' : 'long'}`] : [`📌 Limit ${buy ? 'long' : 'short'} ${name} · ${r.leverage}x`, `💵 Size: $${withCommas(usd ?? Math.abs(r.qty) * r.price, 2)}`]),
    `🎯 ${buy ? 'Buy' : 'Sell'} ${qtyWords(r.qty)} ${name} at ${priceWords(r.price)}`,
    ...notes.map((n) => `📝 ${n}`),
    '⏳ On the book; a reply follows here when it fills',
    `⚡ Post to order: ${durationWords(ORDER_MS)}`,
    `🏦 ${VENUE}`,
  ];
};

/** The second reply, when a limit order filled (`limit_filled_reply`). */
const limitFilledReply = (r: Resting, name: string, px: number, pnl: { usd: number; roe: number | null } | null): string[] => {
  const buy = r.side > 0;
  return [
    r.closing ? `✅ Limit filled: closed ${name} ${buy ? 'short' : 'long'}` : `✅ Limit filled: ${buy ? 'Long' : 'Short'} ${name} · ${r.leverage}x`,
    `🎯 ${buy ? 'Bought' : 'Sold'} ${qtyWords(r.qty)} ${name} at ${priceWords(px)}`,
    ...(pnl ? [pnlWords(pnl.usd, pnl.roe)] : []),
    `⏱ Post to fill: ${durationWords(ORDER_MS + REST_MS)}`,
    `🏦 ${VENUE}`,
  ];
};

/** The reply to `cancel <market>` (`cancelled_reply`). */
const cancelledReply = (name: string): string[] => [`🗑 Cancelled your open ${name} orders`, `🏦 ${VENUE}`];

/** The largest quote `balance` carries at `leverage`: both sides at once, with room for fees (`quote_fits`). */
const quoteFits = (balance: number, leverage: number) => Math.floor(((balance * Math.max(leverage, 1)) / MARGIN_ROOM) * 100) / 100;

/** The reply to `make start` (`started_reply`), with the server's default guards. */
const startedReply = (run: Run): string[] => {
  // the most a side can grow to: the setting, or less where the balance carries less
  const top = run.capUsd > 0 ? Math.min(run.capUsd, MAX_QUOTE_USD) : run.quoteUsd;
  const sizes =
    top >= run.quoteUsd + 1
      ? `$${withCommas(run.quoteUsd, 2)} a side to start, up to $${withCommas(Math.floor(top), 0)} where fills go well`
      : `$${withCommas(run.quoteUsd, 2)} a side`;
  return [
  `🤖 Market making: ${MAKER_MARKETS.join(', ')} · ${run.leverage}x`,
  `💵 Quotes: ${sizes}, from your $${withCommas(run.balanceUsd, 2)} balance`,
  '🧾 Maker orders only, priced from live outside prices',
  '🛡 Holds one quote per market at most, 10 min at most, pauses on jumps',
  '🛑 make stop ends it',
  `🏦 ${VENUE}`,
  ];
};

/**
 * The reply when a run ends (`ended_reply`), on the demo's own figures: a round trip every six
 * seconds at the touch, each fill paying a sample fee of 0.004% of its quote.
 */
const endedReply = (run: Run, now: number): string[] => {
  const CYCLE = 6_000;
  const ran = Math.max(0, now - run.startedAt);
  const trips = Math.floor(ran / CYCLE);
  const fills = trips * 2 + (ran - trips * CYCLE >= CYCLE / 2 ? 1 : 0);
  const holding = fills % 2 === 1;
  const m = MARKETS[run.market];
  const traded = fills * run.quoteUsd;
  const net = trips * run.quoteUsd * ((m?.tick ?? 0) / (m?.px ?? 1)) - traded * 0.00004;
  return [
    '⏹ Market making stopped',
    `⏱ Ran ${durationWords(ran)}`,
    `🔄 ${fills} ${fills === 1 ? 'fill' : 'fills'} · $${withCommas(traded, 2)} traded`,
    ...(holding && m ? [`🎯 Closed what it held in ${run.market}`] : []),
    `${net < 0 ? '📉' : '📈'} PnL: ${signedUsd(net)} after $${withCommas(traded * 0.00004, 2)} in fees`,
    `🏦 ${VENUE}`,
  ];
};

/** `make start` and `make stop` (`make_command`), on a server that has market making switched on. */
function makeCommand(p: Parsed, demo: Demo, now: number): Reply {
  if (p.problems.length > 0) return notExecuted(`I found ${p.problems[0]!}`, 'make start');
  if (p.action === 'make-stop') {
    const run = demo.run;
    // a run kept from before can always be stopped
    if (!run) return notExecuted('market making is not running', 'make start');
    demo.run = null;
    return { lines: endedReply(run, now) };
  }
  if (demo.run) return notExecuted('market making already runs; make stop ends it first', null);
  // every market at 10x; the demo's figures follow its BTC leg
  const leverage = MAKER_LEVERAGE;
  const share = DEMO_BALANCE / MAKER_MARKETS.length;
  const cap = quoteFits(share, leverage);
  const run: Run = { market: 'BTC', leverage, quoteUsd: Math.min(QUOTE_USD, cap), capUsd: cap, balanceUsd: DEMO_BALANCE, startedAt: now };
  demo.run = run;
  return { lines: startedReply(run) };
}

/** The PnL of closing `held` at `px`, as the bot writes it. */
const pnlAt = (held: Held, px: number) => {
  const usd = held.usd * ((px / held.px - 1) * (held.long ? 1 : -1));
  return { usd, roe: (usd / (held.usd / held.leverage)) * 100 };
};

/**
 * What PINS answers to a parsed post, and what the demo then holds. Null when the post gets no
 * reply; `{ model: true }` when the bot's small model settles a missing piece, which the demo
 * cannot play. A limit that rests comes with the reply that follows when it fills. Follows
 * `trade`, `execute_timed` and the PopDEX venue.
 */
export function respond(p: Parsed, demo: Demo, now: number): Reply | { model: true } | null {
  if (p.mistake !== null || !isTrade(p)) return null;
  if (p.action === 'make-start' || p.action === 'make-stop') return makeCommand(p, demo, now);
  if (p.problems.length > 0) return notExecuted(`I found ${p.problems[0]!}`, 'long btc 10$ 2x');
  if (p.action === null || p.market === null) return { model: true };
  const m = MARKETS[p.market];
  const spec = specOf(p.market);
  if (!m || !spec) return notExecuted(`${p.market} is not traded on PopDEX`, null);
  const name = p.market;
  const held = demo.held?.market === name ? demo.held : null;
  // through the price, a limit fills at once, at the market's own price
  const lands = (side: 1 | -1, limit: number) => (side > 0 ? limit >= m.px : limit <= m.px);

  if (p.action === 'cancel') {
    if (demo.resting?.market === name) demo.resting = null;
    return { lines: cancelledReply(name) };
  }

  if (p.action === 'close') {
    if (!held) return notExecuted(`there is no open ${name} position`, null);
    const side: 1 | -1 = held.long ? -1 : 1;
    // the demo's market close lands 0.03% against the position: a small loss, as spreads cost
    const market = m.px * (1 + (held.long ? -0.0003 : 0.0003));
    const price = p.limit === null ? market : onTick(p.limit, m.tick, side < 0);
    const band = p.limit === null ? null : withinBand(price, m.px, side, name);
    if (band) return notExecuted(band, null);
    if (p.limit === null || lands(side, price)) {
      demo.held = null;
      return { lines: closedReply(name, held.long ? 'long' : 'short', held.qty, p.limit === null ? market : m.px, pnlAt(held, p.limit === null ? market : m.px)) };
    }
    const resting: Resting = { market: name, side, qty: held.qty, price, leverage: held.leverage, closing: true };
    demo.resting = resting;
    return { lines: limitPlacedReply(resting, name, null, []), follow: limitFilledReply(resting, name, price, pnlAt(held, price)) };
  }

  const side: 1 | -1 = p.action === 'long' ? 1 : -1;
  const size: Size = p.usd !== null ? { kind: 'usd', usd: p.usd } : { kind: 'share', pct: p.pct ?? 100 };
  const available = size.kind === 'share' || p.leverage === null ? DEMO_BALANCE : Number.POSITIVE_INFINITY;
  const s = sizing(size, p.leverage, available, spec.max, FEE_ROOM);
  if ('error' in s) return notExecuted(s.error, null);
  const notes: string[] = [];
  if (s.share !== null) notes.push(`${s.share >= 100 ? 'All' : `${disp(s.share)}%`} of your $${withCommas(available, 2)} balance`);
  else if (s.shrunk) notes.push(`Cut from $${withCommas(p.usd ?? 0, 2)} to fit your $${withCommas(available, 2)} balance`);
  else if (s.implied) notes.push(`Larger than your balance, so ${s.leverage}x`);

  if (p.limit !== null) {
    // a limit at that price: filled at once when it crosses the price, else resting
    const price = onTick(p.limit, m.tick, side < 0);
    const band = withinBand(price, m.px, side, name);
    if (band) return notExecuted(band, null);
    const tooSmall = checkNotional(sizeQty(s.usd, price, m.lot) * price, spec, price, name);
    if (tooSmall) return notExecuted(tooSmall, null);
    const qty = sizeQty(s.usd, price, m.lot);
    if (lands(side, price)) {
      notes.push(`Limit ${priceWords(price)} was through the price: filled at once`);
      demo.held = { market: name, long: side > 0, usd: qty * m.px, leverage: s.leverage, qty, px: m.px };
      return { lines: openedReply(side, name, s.usd, s.leverage, qty, m.px, notes) };
    }
    const resting: Resting = { market: name, side, qty, price, leverage: s.leverage, closing: false };
    demo.resting = resting;
    return { lines: limitPlacedReply(resting, name, s.usd, notes), follow: limitFilledReply(resting, name, price, null) };
  }

  if (s.usd + 1e-9 < spec.minNotional) return notExecuted(`the smallest ${name} trade is $${spec.minNotional.toFixed(2)}`, null);
  const qty = sizeQty(s.usd, m.px, m.lot);
  demo.held = { market: name, long: side > 0, usd: qty * m.px, leverage: s.leverage, qty, px: m.px };
  return { lines: openedReply(side, name, s.usd, s.leverage, qty, m.px, notes) };
}

/** When the demo's resting limit fills: the position it opens or closes. */
export function fillResting(demo: Demo): void {
  const r = demo.resting;
  if (!r) return;
  demo.resting = null;
  demo.held = r.closing ? null : { market: r.market, long: r.side > 0, usd: r.qty * r.price, leverage: r.leverage, qty: r.qty, px: r.price };
}

// -- what the demo shows -------------------------------------------------------------------------

/** A word of the post as the thread shows it, with what it means; a plain one is only a word. */
export type Part = { text: string; cap: string; plain?: boolean };

/** What the demo makes of a post, and its words as the thread shows them (`parts`, as far as they were read). */
export type Reading =
  | { kind: 'loading'; parts: Part[] }
  | { kind: 'empty'; parts: Part[] }
  /** No reply: words, or talk that is not a command. `strike`: a turbo try the bot could not read, which counts toward the block. */
  | { kind: 'silent'; strike: string | null; talk: boolean; parts: Part[] }
  /** A trade with a missing piece, which the bot's small model settles: not played here. */
  | { kind: 'model'; parts: Part[] }
  | { kind: 'command'; p: Parsed; parts: Part[]; cells: [label: string, part: string, mean: string][]; line: string };

const CAP: Record<Action, string> = { long: 'Long', short: 'Short', close: 'Close', cancel: 'Cancel', 'make-start': 'Make start', 'make-stop': 'Make stop' };

/** The post as the thread shows it: a turbo token in its parts, the long form word by word. */
function partsOf(p: Parsed, t: Tables): Part[] {
  // a market word's own name (a weak one was passed over for a stronger), as the server spells it
  const market = (text: string) => {
    const name = p.turbo ? p.market : wordMarket(text.startsWith('$') ? text.slice(1) : text, text.startsWith('$'), t)?.[0] ?? null;
    return name === null ? '' : (t.spelled.get(name) ?? name);
  };
  return p.roles.map(([text, role]) => {
    const cap =
      role === 'action' ? CAP[actionWord(text) ?? p.action!]
      : role === 'leverage' ? `${p.leverage ?? ''}x`
      : role === 'market' ? market(text)
      : role === 'size' ? (/[p%]$/.test(text) ? `${text.slice(0, -1)}%` : `$${withCommas(p.usd ?? 0, 2)}`)
      : role === 'price' ? `at ${p.limit !== null && Number.isInteger(p.limit) ? withCommas(p.limit, 0) : priceWords(p.limit ?? 0)}`
      : role === 'limit' ? 'waits for'
      : role === 'make' ? text
      : '';
    return { text, cap, plain: cap === '' };
  });
}

/** Reads what the visitor typed, as the bot would read the post, and says in one line what it asks. */
export function read(raw: string, codes: Codes | null): Reading {
  if (!codes) return { kind: 'loading', parts: [] };
  const p = parse(raw, codes);
  const t = tables(codes);
  const parts = partsOf(p, t);
  if (p.mistake !== null) return { kind: 'silent', strike: p.mistake, talk: false, parts };
  if (raw.trim() === '') return { kind: 'empty', parts: [] };
  const making = p.action === 'make-start' || p.action === 'make-stop';
  if (!isTrade(p)) return { kind: 'silent', strike: null, talk: p.action !== null || p.market !== null, parts };
  if (p.problems.length === 0 && (p.action === null || (p.market === null && !making))) return { kind: 'model', parts };

  const spelled = (m: string | null) => (m === null ? '' : (t.spelled.get(m) ?? m));
  const w = p.written;
  const money = `$${withCommas(p.usd ?? 0, 2)}`;
  const share = p.pct !== null ? `${disp(p.pct)}% of your balance` : 'whole balance';
  // a try at a trade that names no action: read as far as it goes, and refused
  const bare: [string, string, string][] = [
    ['Action', '', 'l or s'],
    ['Leverage', w.leverage, p.leverage !== null ? `${p.leverage}x` : 'optional'],
    ['Market', w.market, p.market !== null ? spelled(p.market) : 'a code'],
    ['Size', w.size, p.usd !== null ? money : p.pct !== null ? `${disp(p.pct)}%` : 'optional'],
  ];
  const cells: [string, string, string][] =
    p.action === null
      ? bare
      : p.action === 'long' || p.action === 'short'
      ? [
          ['Action', w.action, CAP[p.action]],
          ['Leverage', w.leverage, p.leverage !== null ? `${p.leverage}x` : p.usd !== null ? 'from your balance' : '1x'],
          ['Market', w.market, spelled(p.market)],
          ['Size', w.size, p.usd !== null ? money : share],
        ]
    : p.action === 'close'
      ? [
          ['Action', w.action, 'Close'],
          ['Price', w.price, p.limit !== null ? `at ${priceWords(p.limit)}` : 'market'],
          ['Market', w.market, spelled(p.market)],
          ['Size', '', 'whole position'],
        ]
    : p.action === 'cancel'
      ? [
          ['Action', w.action, 'Cancel'],
          ['Market', w.market, spelled(p.market)],
          ['Orders', '', 'every open order'],
          ['Size', '', 'not needed'],
        ]
      : [
          ['Action', w.action, CAP[p.action]],
          ['Leverage', w.leverage, p.leverage !== null ? `${p.leverage}x` : p.action === 'make-stop' ? 'not needed' : `${MAKER_LEVERAGE}x`],
          ['Market', w.market, p.market !== null ? spelled(p.market) : p.action === 'make-stop' ? 'every market it makes' : `${MAKER_MARKETS.length} markets`],
          ['Size', '', p.action === 'make-stop' ? 'not needed' : `$${QUOTE_USD} a side to start`],
        ];

  const a = p.action;
  const at = p.leverage !== null ? ` at ${p.leverage}x` : (a === 'long' || a === 'short') && p.usd === null ? ' at 1x' : '';
  const with_ = p.usd !== null ? ` with ${money}` : ` with ${share.replace('whole balance', 'your whole balance')}`;
  const line =
    a === null
      ? `A trade PINS would refuse: ${p.problems[0]}.`
    : a === 'long' || a === 'short'
      ? `${p.limit !== null ? 'A limit order: ' : ''}${CAP[a].toLowerCase()} ${spelled(p.market)}${at}${with_}${p.limit !== null ? `, when the price reaches ${priceWords(p.limit)}` : ''}.${p.leverage === null && p.usd !== null ? ' Leverage comes from your balance.' : ''}${p.problems.length > 0 ? ` PINS would refuse it.` : ''}`
    : a === 'close'
      ? p.limit !== null ? `Close your ${spelled(p.market)} position when the price reaches ${priceWords(p.limit)}.` : `Close your whole ${spelled(p.market)} position.`
    : a === 'cancel'
      ? `Cancel your open ${spelled(p.market)} orders.`
    : p.problems.length > 0
      ? `A command PINS would refuse: ${p.problems[0]}.`
    : a === 'make-start'
      ? `Market making on BTC, ETH, gold, the S&P 500 and the Nasdaq 100 at ${MAKER_LEVERAGE}x: quotes on both sides, from your balance.`
    : 'Stop market making on every market, and close what it holds.';
  return { kind: 'command', p, parts, cells, line };
}
