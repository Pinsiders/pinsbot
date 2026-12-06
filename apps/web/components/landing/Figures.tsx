'use client';

// The two figures of the page: a limit order waiting for its price, and market making quoting
// both sides. Each is drawn from the same reader and the same replies as the demo box, so a
// figure cannot say something the demo would not. Both play while they are on screen, and
// stand on their last frame with reduced motion.

import { useEffect, useMemo, useRef, useState, type RefObject } from 'react';

import type { Codes } from '@/lib/api';
import { QUOTE_USD, read, respond, withCommas, type Demo, type Part, type Reply } from '@/lib/command';
import { MARKETS } from '@/lib/markets';

import { Thread } from './Thread';

/** A figure's clock: milliseconds since it came into view. Off screen it stands still. */
function useLoop(): { ref: RefObject<HTMLDivElement | null>; now: number; still: boolean } {
  const ref = useRef<HTMLDivElement>(null);
  const [now, setNow] = useState(0);
  const [still, setStill] = useState(false);
  useEffect(() => {
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) {
      setStill(true);
      return;
    }
    const el = ref.current;
    if (!el) return;
    let frame = 0;
    let elapsed = 0;
    let last = 0;
    let on = false;
    const tick = (t: number) => {
      if (on) {
        if (last) elapsed += t - last;
        last = t;
        setNow(elapsed);
      }
      frame = requestAnimationFrame(tick);
    };
    const seen = new IntersectionObserver((entries) => {
      on = entries[0]?.isIntersecting ?? false;
      last = 0;
    }, { threshold: 0.2 });
    seen.observe(el);
    frame = requestAnimationFrame(tick);
    return () => {
      cancelAnimationFrame(frame);
      seen.disconnect();
    };
  }, []);
  return { ref, now, still };
}

/** What the thread of a figure shows for a post of its own: the words, and the reply on a fresh balance. */
function figurePost(post: string, codes: Codes | null): { parts: Part[]; reply: Reply | null } {
  const r = read(post, codes);
  if (r.kind !== 'command') return { parts: [{ text: post, cap: '', plain: true }], reply: null };
  const out = respond(r.p, { held: null, resting: null, run: null } satisfies Demo, 0);
  return { parts: r.parts, reply: out && 'lines' in out ? out : null };
}

// -- a limit order -------------------------------------------------------------------------------

/** The figure's post: a buy of BTC with $500, 5% under the day's price, so it rests. */
const LIMIT_POST = 'long btc 500$ limit 44k';
const LIMIT = 44_000;
/** How long the price takes to come down, then how long the fill stays on screen. */
const RUN_MS = 9_000;
const LOOP_MS = RUN_MS + 5_000;

const START = MARKETS.BTC!.px;
/** The chart, in its own units. */
const W = 560;
const H = 250;
const PAD = 10;
const TOP = START + 250;
const BOTTOM = LIMIT - 90;
const X = (f: number) => PAD + f * (W - PAD * 2);
const Y = (px: number) => PAD + ((TOP - px) / (TOP - BOTTOM)) * (H - PAD * 2);

/** Where the price is on its way down, as a share of the way from the price to the limit. */
const STEPS: [at: number, down: number][] = [
  [0, 0],
  [0.07, -0.07],
  [0.13, -0.027],
  [0.2, -0.098],
  [0.27, -0.0075],
  [0.34, 0.091],
  [0.4, 0.044],
  [0.47, 0.177],
  [0.53, 0.26],
  [0.59, 0.209],
  [0.66, 0.386],
  [0.72, 0.488],
  [0.78, 0.441],
  [0.84, 0.587],
  [0.89, 0.701],
  [0.93, 0.654],
  [0.965, 0.831],
  [1, 1],
];
const N = 72;
/** The price at each of `N` moments, in a market's own way: up and down, and down on the whole. */
const PRICE = Array.from({ length: N + 1 }, (_, i) => {
  const at = i / N;
  const k = STEPS.findIndex(([s]) => s >= at);
  if (k <= 0) return START;
  const [a, da] = STEPS[k - 1]!;
  const [b, db] = STEPS[k]!;
  return START + (LIMIT - START) * (da + ((at - a) / (b - a)) * (db - da));
});
const POINTS = PRICE.map((px, i) => [X(i / N), Y(px)] as const);

/** The line drawn up to `f` of the way, and where its head is. */
function lineAt(f: number): { d: string; head: readonly [number, number] } {
  const n = f * N;
  const whole = Math.floor(n);
  const a = POINTS[whole]!;
  const b = POINTS[whole + 1] ?? a;
  const head: [number, number] = [a[0] + (b[0] - a[0]) * (n - whole), a[1] + (b[1] - a[1]) * (n - whole)];
  const d = POINTS.slice(0, whole + 1)
    .map(([x, y], i) => `${i ? 'L' : 'M'}${x.toFixed(1)} ${y.toFixed(1)}`)
    .concat(`L${head[0].toFixed(1)} ${head[1].toFixed(1)}`)
    .join('');
  return { d, head };
}

/** How many of the chart's units sit above the limit line: to set the label on it. */
const LIMIT_AT = `${(Y(LIMIT) / H) * 100}%`;

export function LimitFigure({ bot, codes }: { bot: string; codes: Codes | null }) {
  const { ref, now, still } = useLoop();
  const post = `@${bot} ${LIMIT_POST}`;
  const { parts, reply } = useMemo(() => figurePost(post, codes), [post, codes]);

  const cycle = Math.floor(now / LOOP_MS);
  const at = still ? RUN_MS : now % LOOP_MS;
  const f = Math.min(1, at / RUN_MS);
  const filled = f >= 1;
  const { d, head } = lineAt(f);

  return (
    <div className="lp-figure" ref={ref}>
      <figure className="lp-fig__box">
        <figcaption className="lp-label lp-fig">
          <span>Fig. 2</span>
          <span>A buy limit at {withCommas(LIMIT, 0)}</span>
        </figcaption>
        <div className={`lp-chart${filled ? ' lp-chart--filled' : ''}`}>
          <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" aria-hidden>
            {/* the price, as far as it has come */}
            <path className="lp-chart__line" d={d} />
            {/* the limit: a dashed rule until the price reaches it */}
            <line className="lp-chart__limit" x1={PAD} x2={W - PAD} y1={Y(LIMIT)} y2={Y(LIMIT)} />
            {/* keyed by the round, so it rings again each time the price reaches the limit */}
            <circle key={cycle} className="lp-chart__ring" cx={X(1)} cy={Y(LIMIT)} r="5" />
            <circle className="lp-chart__head" cx={head[0]} cy={head[1]} r="4.5" />
          </svg>
          <span className="lp-chart__tag lp-chart__tag--limit" style={{ top: LIMIT_AT }}>
            <b>{withCommas(LIMIT, 0)}</b> the limit
          </span>
          {/* near the right edge it moves to the other side of the head, to stay inside the chart */}
          <span className={`lp-chart__tag lp-chart__tag--now${head[0] > W * 0.8 ? ' lp-chart__tag--flip' : ''}`} style={{ left: `${(head[0] / W) * 100}%`, top: `${(head[1] / H) * 100}%` }} aria-hidden>
            {withCommas(PRICE[Math.round(f * N)] ?? START, 0)}
          </span>
        </div>
        <p className="lp-fig__state" data-on={filled || undefined}>
          {filled ? 'Filled at the limit. The second reply follows.' : 'On the book. Waiting for the price to come down.'}
        </p>
        <p className="lp-note">Time runs faster here. On X, a limit order waits for as long as seven days.</p>
      </figure>
      <Thread
        bot={bot}
        parts={parts}
        answer={reply?.lines ?? null}
        lead={false}
        readOn
        answerOn={at >= 600}
        follow={filled && reply?.follow ? reply.follow : null}
        followNote="Later, when it filled"
        className="lp-figure__thread"
      />
    </div>
  );
}

// -- market making -------------------------------------------------------------------------------

const MAKE_POST = 'make start btc 10x';
/** One round: someone sells into the buy, someone buys the sell, then both sides are quoted again. */
const CYCLE_MS = 6_000;
const AT = { buy: 1_300, bid: 2_000, sell: 4_300, ask: 5_000 };
/** The count starts over after this many rounds. */
const ROUNDS = 3;
/** PINS's fee on a market making fill (`config.rs`, DEFAULT_MAKER_FEE). */
const MAKER_FEE = 0.00002;
const MAKER_FEE_WORDS = '0.002%';

const PX = MARKETS.BTC!.px;
/** PINS's quote at that price, in BTC. */
const QUOTE = QUOTE_USD / PX;
/** The book around the price: other people's orders, and where PINS's two quotes sit. */
const BOOK: { off: number; size?: number; pins?: 'buy' | 'sell' }[] = [
  { off: 4, size: 0.0042 },
  { off: 3, size: 0.0031 },
  { off: 2, size: 0.0027 },
  { off: 1, pins: 'sell' },
  { off: -1, pins: 'buy' },
  { off: -2, size: 0.0058 },
  { off: -3, size: 0.0022 },
  { off: -4, size: 0.0049 },
];
const WIDEST = Math.max(...BOOK.map((r) => r.size ?? QUOTE));

export function MakingFigure({ bot, codes }: { bot: string; codes: Codes | null }) {
  const { ref, now, still } = useLoop();
  const post = `@${bot} ${MAKE_POST}`;
  const { parts, reply } = useMemo(() => figurePost(post, codes), [post, codes]);

  const at = still ? ROUNDS * CYCLE_MS : now % (ROUNDS * CYCLE_MS);
  const round = Math.floor(at / CYCLE_MS);
  const ms = at % CYCLE_MS;
  const bought = ms >= AT.buy;
  const sold = ms >= AT.sell;
  const holding = bought && !sold;
  const fills = round * 2 + Number(bought) + Number(sold);
  // what the balance has in its quotes: both when flat, the way back alone when holding
  const inUse = QUOTE_USD * (holding ? 1 : 2);
  /** A quote through a round: quoted, filled for a moment, gone, quoted again. */
  const state = (pins: 'buy' | 'sell') =>
    pins === 'sell'
      ? ms >= AT.sell && ms < AT.ask
        ? 'fill'
        : 'on'
      : ms >= AT.buy && ms < AT.bid
        ? 'fill'
        : ms >= AT.bid && ms < AT.ask
          ? 'off'
          : 'on';

  const row = ({ off, size, pins }: (typeof BOOK)[number]) => {
    const qty = size ?? QUOTE;
    const at = pins ? state(pins) : null;
    return (
      <li key={off} className="lp-book__row" data-side={off > 0 ? 'ask' : 'bid'} data-pins={at ?? undefined}>
        <span className="lp-book__px">{withCommas(PX + off, 0)}</span>
        <span className="lp-book__bar" aria-hidden>
          <i style={{ width: `${(qty / WIDEST) * 100}%` }} />
        </span>
        <span className="lp-book__qty">{qty.toFixed(4)}</span>
        <span className="lp-book__tag">{at === 'on' ? 'PINS' : at === 'fill' ? 'Filled' : ''}</span>
      </li>
    );
  };

  return (
    <div className="lp-figure" ref={ref}>
      <figure className="lp-fig__box">
        <figcaption className="lp-label lp-fig">
          <span>Fig. 3</span>
          <span>One round, then the next</span>
        </figcaption>
        <ol className="lp-book" aria-label={`BTC's order book around ${withCommas(PX, 0)}: other people's orders, and the two quotes PINS has there`}>
          {BOOK.slice(0, 4).map(row)}
          <li className="lp-book__mid">
            <span>{withCommas(PX, 0)}</span> the price
          </li>
          {BOOK.slice(4).map(row)}
        </ol>
        <p className="lp-fig__state" data-on={holding || undefined}>
          {holding ? `Holding ${QUOTE.toFixed(4)} BTC. Only the way back is quoted.` : 'Flat. A buy at the bid, a sell at the ask.'}
        </p>
        <dl className="lp-tally" aria-hidden>
          <div>
            <dt className="lp-label">Fills</dt>
            <dd className="lp-mono">{fills}</dd>
          </div>
          <div>
            <dt className="lp-label">Traded</dt>
            <dd className="lp-mono">${withCommas(fills * QUOTE_USD, 0)}</dd>
          </div>
          <div>
            <dt className="lp-label">In its quotes</dt>
            <dd className="lp-mono">${withCommas(inUse, 0)}</dd>
          </div>
          <div>
            <dt className="lp-label">Fee, {MAKER_FEE_WORDS} a fill</dt>
            <dd className="lp-mono">${(fills * QUOTE_USD * MAKER_FEE).toFixed(3)}</dd>
          </div>
        </dl>
        <p className="lp-note">Violet is PINS: a quote of {QUOTE.toFixed(4)} BTC, about ${QUOTE_USD}, on each side. Grey is everyone else&apos;s orders.</p>
      </figure>
      <Thread bot={bot} parts={parts} answer={reply?.lines ?? null} lead={false} readOn className="lp-figure__thread" />
    </div>
  );
}
