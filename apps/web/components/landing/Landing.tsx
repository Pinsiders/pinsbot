'use client';

// PINS's landing, in the Paper look: white paper, ink type, one violet. One idea carries the
// first screen: a post, your reply, PINS's answer, with the seconds on it. Then the simulator
// (type a command and read it), the commands, limit orders, market making, how set-up goes,
// and the way into the app.
//
// What moves, moves for a reason: the headline rises once, the thread plays at true speed,
// the hairline fills with the clock, a figure plays while it is on screen. Nothing fades in
// as you scroll.

import { type CSSProperties, type MouseEvent as ReactMouseEvent, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowRight, ArrowUpRight, Download } from 'lucide-react';

import { api, type Codes, type SiteConfig } from '@/lib/api';
import { DEMO_BALANCE, FILL_MS, REST_MS, fillResting, read, respond, priceWords, qtyWords, withCommas, type Demo, type Part, type Reading, type Reply } from '@/lib/command';
import { MARKETS } from '@/lib/markets';
import { appUrl } from '@/lib/site';
import { WEB, liveApp } from '@/lib/version';

import { Mark } from '../ui';
import { Flow } from './Flow';
import { LimitFigure, MakingFigure } from './Figures';
import { Thread, Timeline, clock } from './Thread';
import './landing.css';

// -- the hero's sequence -----------------------------------------------------------------------

/** When each moment happens, in milliseconds: the reply, the token read, the fill, the answer. */
const T = { reply: 900, read: 1800, fill: 900 + FILL_MS, answer: 900 + FILL_MS + 900 };

/** The hero's example: `l10b50`. */
const HERO_TOKEN = 'l10b50';
/** Its reading before the server's codes arrive, the same the reader gives them. */
const HERO_PARTS: Part[] = [
  { text: 'l', cap: 'Long' },
  { text: '10', cap: '10x' },
  { text: 'b', cap: 'BTC' },
  { text: '50', cap: '$50.00' },
];
const BTC = MARKETS.BTC!;
const HERO_LINES = ['🟢 Long BTC · 10x', '💵 Size: $50.00', `🎯 Bought ${qtyWords(Math.floor(50 / BTC.px / BTC.lot + 1e-9) * BTC.lot)} BTC at ${priceWords(BTC.px)}`, `⚡ Post to fill: ${(FILL_MS / 1000).toFixed(2)} s`, '🏦 PopDEX'];

/** The hero's example, read by the same reader as the demo, so the first screen shows what the demo shows. */
function hero(codes: Codes | null): { parts: Part[]; lines: string[] } {
  const r = read(HERO_TOKEN, codes);
  if (r.kind !== 'command') return { parts: HERO_PARTS, lines: HERO_LINES };
  const out = respond(r.p, { held: null, resting: null, run: null } satisfies Demo, 0);
  return out && 'lines' in out ? { parts: r.parts, lines: out.lines } : { parts: HERO_PARTS, lines: HERO_LINES };
}

function useClock() {
  // with reduced motion the thread stands on its last frame
  const [reduced, setReduced] = useState(false);
  const [now, setNow] = useState(0);
  const [run, setRun] = useState(0);
  useEffect(() => setReduced(window.matchMedia('(prefers-reduced-motion: reduce)').matches), []);
  useEffect(() => {
    if (reduced) return;
    let frame = 0;
    const start = performance.now();
    const tick = (t: number) => {
      const since = t - start;
      setNow(since);
      if (since < T.answer) frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [run, reduced]);
  return { now: reduced ? T.answer : now, done: reduced || now >= T.answer, replay: () => setRun((r) => r + 1) };
}

// -- the command playground -------------------------------------------------------------------

/** How long after the last keystroke the thread plays the post: long enough not to play every half-written word. */
const SETTLE_MS = 450;

/** A post as last played, and what PINS answered. */
type Played = { text: string; r: Reading; reply: Reply | { model: true } | null };

/** The cells before anything is read into them. */
const BARE: [string, string, string][] = [
  ['Action', '', 'l or s'],
  ['Leverage', '', 'optional'],
  ['Market', '', 'a code'],
  ['Size', '', 'optional'],
];

const money = (n: number) => `$${withCommas(n, 2)}`;

function Playground({ bot, codes, strikes }: { bot: string; codes: Codes | null; strikes: number }) {
  // what the demo holds, changed only by the posts that are played
  const demo = useRef<Demo>({ held: null, resting: null, run: null });
  const settle = useRef(0);
  const later = useRef(0);
  const [raw, setRaw] = useState(HERO_TOKEN);
  const [played, setPlayed] = useState<Played | null>(null);
  const [follow, setFollow] = useState<string[] | null>(null);
  const [count, setCount] = useState(0);

  /** Plays a post as the bot takes it: the reply, and what the demo then holds. */
  const play = useCallback(
    (text: string) => {
      if (!codes) return;
      const r = read(text, codes);
      // only a command gets a reply, so only a command changes what the demo holds
      const reply = r.kind === 'command' ? respond(r.p, demo.current, Date.now()) : null;
      setPlayed({ text, r, reply });
      setFollow(null);
      setCount((c) => c + 1);
      const rest = reply && 'lines' in reply ? reply.follow : undefined;
      if (rest) {
        // a limit on the book: its second reply comes when it fills
        later.current = window.setTimeout(() => {
          fillResting(demo.current);
          setFollow(rest);
        }, REST_MS);
      }
    },
    [codes],
  );

  useEffect(() => {
    // the codes arrive from the server: start over, and read with them
    demo.current = { held: null, resting: null, run: null };
    setFollow(null);
    if (codes) play(raw);
  }, [codes]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(
    () => () => {
      clearTimeout(settle.current);
      clearTimeout(later.current);
    },
    [],
  );

  const change = (text: string) => {
    setRaw(text);
    clearTimeout(settle.current);
    settle.current = window.setTimeout(() => play(text), SETTLE_MS);
  };

  // read as it is typed
  const r = read(raw, codes);
  const command = r.kind === 'command';
  const pending = played?.text !== raw;
  const parts = r.parts.length > 0 ? r.parts : [{ text: raw.trim() || HERO_TOKEN, cap: '', plain: true }];

  let line: ReactNode;
  if (r.kind === 'loading') line = 'Reading the market codes...';
  else if (r.kind === 'empty') line = 'Type a command: one word such as l10b50, or the long form.';
  else if (r.kind === 'command') line = r.line;
  else if (r.kind === 'model') line = 'A trade with a piece missing. On X, the small model settles it; this box cannot. Write it whole: long btc 10$.';
  else if (r.strike !== null) line = `PINS would not read this: ${r.strike}. On X it gets no reply, and ${strikes === 2 ? 'two' : strikes} of these block the account.`;
  else line = r.talk ? 'Talk, not a command: no trade and no reply.' : 'Words to PINS: no trade and no reply. Try l10b50.';

  // what the thread says: the last reply, once the typing has settled
  let answer: string[] | null = null;
  let silent: boolean | string = false;
  if (pending || !played) silent = 'Reading';
  else if (played.reply && 'lines' in played.reply) answer = played.reply.lines;
  else if (played.r.kind === 'model') silent = 'On X, the small model settles the missing piece. Not played here.';
  else silent = 'No reply. PINS answers only commands it can read.';

  return (
    <div className="lp-play">
      <div className="lp-play__write">
        <label className="lp-label" htmlFor="lp-token">
          Your reply
        </label>
        <div className={`lp-compose${r.kind === 'silent' && r.strike !== null ? ' lp-compose--bad' : ''}`}>
          <span className="lp-mono lp-at">@{bot}</span>
          <input
            id="lp-token"
            className="lp-input"
            value={raw}
            onChange={(e) => change(e.target.value)}
            maxLength={64}
            spellCheck={false}
            autoComplete="off"
            autoCapitalize="none"
            autoCorrect="off"
            placeholder="l10b50"
            aria-describedby="lp-read"
          />
        </div>
        <dl className="lp-cells">
          {(command ? r.cells : BARE).map(([label, part, mean]) => (
            <div key={label} className={`lp-cell${part ? '' : ' lp-cell--empty'}`}>
              <dt className="lp-label">{label}</dt>
              <dd className={`lp-cell__part${part ? '' : ' lp-cell__part--none'}`}>{part || '·'}</dd>
              <dd className="lp-cell__mean">{mean}</dd>
            </div>
          ))}
        </dl>
        <p id="lp-read" className={`lp-read${command ? '' : ' lp-read--bad'}`} aria-live="polite">
          {line}
        </p>
      </div>
      <div className="lp-play__show">
        <Thread
          bot={bot}
          parts={parts}
          answer={answer}
          silent={silent}
          follow={follow}
          followNote="Later, when it filled"
          lead={false}
          replyOn
          readOn={r.parts.some((p) => !p.plain)}
          answerKey={count}
        />
        <p className="lp-note">
          A demonstration on a {money(DEMO_BALANCE)} balance, with sample prices. Nothing trades on this page.
        </p>
      </div>
    </div>
  );
}

// -- pieces ------------------------------------------------------------------------------------

/** A section of the page: its index and name in the left column, the title and lead in the right. */
function Section({ id, index, name, title, lead, children }: { id: string; index: string; name: string; title: ReactNode; lead: ReactNode; children: ReactNode }) {
  return (
    <section id={id} className="lp-section" aria-labelledby={`${id}-title`}>
      <div className="lp-wrap">
        <header className="lp-sec-head">
          <p className="lp-label lp-sec-index">
            <b>{index}</b>
            <span>{name}</span>
          </p>
          <div>
            <h2 id={`${id}-title`} className="lp-h2">
              {title}
            </h2>
            <p className="lp-lead">{lead}</p>
          </div>
        </header>
        {children}
      </div>
    </section>
  );
}

/** Commands to copy, or to post straight to X. */
function Commands({ bot, rows }: { bot: string; rows: [cmd: string, what: string][] }) {
  const x = (cmd: string) => `https://x.com/intent/post?text=${encodeURIComponent(`@${bot} ${cmd}`)}`;
  return (
    <ul className="lp-cmds">
      {rows.map(([cmd, what]) => (
        <li className="lp-cmd" key={cmd}>
          <a className="lp-cmd__token" href={x(cmd)} target="_blank" rel="noopener noreferrer" title="Post it on X">
            <span className="lp-at">@{bot}</span> {cmd}
          </a>
          <span className="lp-cmd__what">{what}</span>
          <span className="lp-cmd__acts">
            <Copy text={`@${bot} ${cmd}`} />
            <a href={x(cmd)} target="_blank" rel="noopener noreferrer">
              Post <ArrowUpRight size={13} strokeWidth={2.4} aria-hidden />
            </a>
          </span>
        </li>
      ))}
    </ul>
  );
}

/** What to know about a part of PINS: a term, and a line under it. */
function Points({ children }: { children: ReactNode }) {
  return <dl className="lp-points">{children}</dl>;
}

const usd = (n: number) => `$${Number.parseFloat(n.toFixed(4))}`;

// -- the ways into the page ---------------------------------------------------------------------

/** The menu's three ways into the page, each an address of its own with the menu's own name in it and no "#" (app/(site)/simulator, limit-orders and dmm open the landing on that section). */
const WAYS: [path: string, section: string, name: string][] = [
  ['/simulator', 'token', 'Simulator'],
  ['/limit-orders', 'limits', 'Limit orders'],
  ['/dmm', 'making', 'DMM'],
];

/** Follows a way to a section, or the brand to the top, from a click on its link: the page scrolls there and the address takes the link's place in the browser's bar. The scroll keeps the page's own rule (smooth, and still with reduced motion). A click that opens a new tab is left to the browser. */
function follow(e: ReactMouseEvent<HTMLAnchorElement>, path: string, section: string | null) {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  if (window.location.pathname !== path) window.history.pushState(null, '', path);
  if (section) document.getElementById(section)?.scrollIntoView();
  else window.scrollTo(0, 0);
}

/** Where an address of the landing opens: the section its way leads to, or the top of the page. */
function openAt(path: string) {
  const way = WAYS.find(([way]) => way === path);
  if (way) document.getElementById(way[1])?.scrollIntoView();
  else window.scrollTo(0, 0);
}

// -- the page ----------------------------------------------------------------------------------

export function Landing() {
  const [cfg, setCfg] = useState<SiteConfig | null>(null);
  useEffect(() => {
    api<SiteConfig>('/config')
      .then(setCfg)
      .catch(() => setCfg(null));
  }, []);

  // back and forward move between the addresses the menu led to, as they once did between "#"-marks
  useEffect(() => {
    const back = () => openAt(window.location.pathname);
    window.addEventListener('popstate', back);
    return () => window.removeEventListener('popstate', back);
  }, []);

  // before the config arrives, the usual values, so nothing reflows
  const bot = cfg?.bot ?? 'pinsbot';
  const min = cfg?.min_trade_usd ?? 15;
  const feeRate = cfg ? (cfg.fee?.rate ?? null) : '0.00005';
  const fee = feeRate ? `${Number.parseFloat((Number.parseFloat(feeRate) * 100).toFixed(4))}%` : null;
  const days = cfg?.agent_days ?? 30;
  const strikes = cfg?.strikes_to_block ?? 2;
  const { now, done, replay } = useClock();
  const example = useMemo(() => hero(cfg?.codes ?? null), [cfg]);
  const codes = cfg?.codes ?? null;

  const commands: [string, string][] = [
    [`l10b${min * 2}`, `Long BTC at 10x with $${min * 2}`],
    ['s5na250', 'Short NVDA at 5x with $250'],
    ['lb', 'Long BTC at 1x with your whole balance'],
    ['cb', 'Close your whole BTC position'],
    ['long btc 500$ 25', 'The long form: $500 of BTC at 25x'],
    ['long btc 500$ limit 44k', 'A limit order: long BTC with $500 when the price comes down to 44,000'],
    ['make start', 'Market making: small orders on both sides of five markets, from your balance'],
  ];
  // written against BTC near $46.5k: the buy rests about 5% under the price, the close about 3% over it
  const limits: [string, string][] = [
    ['long btc 500$ limit 44k', 'Long BTC with $500 when the price comes down to 44,000'],
    ['close btc limit 48k', 'Close your BTC long when the price reaches 48,000'],
    ['cancel btc', 'Cancel every open order you have on BTC'],
  ];
  const making: [string, string][] = [
    ['make start', 'Market making on BTC, ETH, gold, the S&P 500 and the Nasdaq 100, at 10x'],
    ['make stop', 'Ends it, and closes what it holds'],
  ];

  const start = (
    <a className="lp-btn" href={appUrl()}>
      Start trading <ArrowRight size={18} strokeWidth={2.4} aria-hidden />
    </a>
  );

  return (
    <div className="lp" id="top">
      <header className="lp-mast">
        <div className="lp-wrap lp-mast__row">
          <a className="lp-brand" href="/" aria-label="PINS, top of the page" onClick={(e) => follow(e, '/', null)}>
            <Mark />
            PINS
          </a>
          <nav className="lp-nav" aria-label="Sections">
            {WAYS.map(([path, section, name]) => (
              <a key={path} href={path} onClick={(e) => follow(e, path, section)}>
                {name}
              </a>
            ))}
            <a href={appUrl('/guide')}>Guide</a>
          </nav>
          <div className="lp-mast__end">
            {cfg && (
              <span className="lp-label lp-net">
                PopDEX {cfg.network}
                {cfg.exec === 'paper' ? ', paper' : ''}
              </span>
            )}
            <a className="lp-btn lp-btn--ink lp-btn--sm" href={appUrl()}>
              Set up
            </a>
          </div>
        </div>
      </header>

      <main>
        <section className="lp-hero" aria-labelledby="lp-title">
          <div className="lp-wrap">
            <div className="lp-hero__grid">
              <div className="lp-hero__copy">
                <p className="lp-label lp-label--violet">
                  Trading bot on X <span aria-hidden>·</span> @{bot}
                </p>
                <h1 id="lp-title" className="lp-h1">
                  <span className="lp-line">
                    <span style={{ '--i': 0 } as CSSProperties}>The reply</span>
                  </span>
                  <span className="lp-line">
                    <span style={{ '--i': 1 } as CSSProperties}>is the trade.</span>
                  </span>
                </h1>
                <p className="lp-lead">
                  Reply under any post with <span className="lp-token">@{bot} l10b50</span>. PINS places the trade on your own PopDEX account and answers with the fill. About five
                  seconds. No app to open. A limit order or market making is a few words more.
                </p>
                <div className="lp-cta">
                  {start}
                  <a className="lp-link" href="/simulator" onClick={(e) => follow(e, '/simulator', 'token')}>
                    Try a command
                  </a>
                </div>
              </div>

              <figure className="lp-hero__show">
                <figcaption className="lp-label lp-fig">
                  <span>Fig. 1</span>
                  <span>A reply, then the fill</span>
                </figcaption>
                {/* the thread twice: one copy stands still and whole, unseen, and holds the height
                    the playing one grows into, so nothing below the hero moves as it plays */}
                <div className="lp-fit">
                  <Thread bot={bot} parts={example.parts} answer={example.lines} readOn className="lp-fit__still" ariaHidden />
                  <Thread bot={bot} parts={example.parts} answer={example.lines} className="lp-fit__live" replyOn={now >= T.reply} readOn={now >= T.read} answerOn={now >= T.answer} />
                </div>
                <Timeline now={now} moments={[{ at: T.reply, time: clock(T.reply), text: 'You reply under the post' }, { at: T.fill, time: clock(T.fill), text: 'Filled on your PopDEX account' }, { at: T.answer, time: clock(T.answer), text: 'PINS answers with the fill' }]}>
                  Since the post
                </Timeline>
                <div className="lp-hero__under">
                  <p className="lp-note">True speed. Measured on a live run: 4.7 to 5.0 s from the post to the fill, then about a second to the reply.</p>
                  <button type="button" className="lp-label lp-replay" onClick={replay} data-on={done || undefined} tabIndex={done ? 0 : -1}>
                    Replay
                  </button>
                </div>
              </figure>
            </div>
            <dl className="lp-facts">
              <div>
                <dt className="lp-label">{fee ? 'Per fill' : 'Fee'}</dt>
                <dd>{fee ?? 'None'}</dd>
                <small>{fee ? 'nothing else' : 'on this server'}</small>
              </div>
              <div>
                <dt className="lp-label">Smallest trade</dt>
                <dd>{usd(min)}</dd>
                <small>and no cap of ours</small>
              </div>
              <div>
                <dt className="lp-label">Post to fill</dt>
                <dd>about 5 s</dd>
                <small>measured, then the reply</small>
              </div>
              <div>
                <dt className="lp-label">Withdrawals</dt>
                <dd>0</dd>
                <small>it trades, and that is all</small>
              </div>
            </dl>
          </div>
        </section>

        <Section
          id="token"
          index="01"
          name="Simulator"
          title={
            <>
              One word.
              <br />
              Read by position.
            </>
          }
          lead={
            <>
              The action letter always comes first, so every command has one meaning. Type one and PINS reads it here, as it would on X. The long form reads the same way, word by word.
            </>
          }
        >
          <Playground bot={bot} codes={codes} strikes={strikes} />
        </Section>

        <Section id="commands" index="02" name="The commands" title="A few cover most of it." lead="The ones most used. Copy one, or post it straight to X.">
          <Commands bot={bot} rows={commands} />
          <p className="lp-more">
            <a className="lp-link" href={appUrl('/guide')}>
              Every market code, the long form, limit orders and market making, in the guide
            </a>
          </p>
        </Section>

        <Section
          id="limits"
          index="03"
          name="Limit orders"
          title={
            <>
              Your price.
              <br />
              PINS waits.
            </>
          }
          lead={
            <>
              Turbo is for now. For a price, write it in words: <span className="lp-token">long btc 500$ limit 44k</span> puts a buy on the book, and PINS answers twice: once when the order is
              there, again when it fills.
            </>
          }
        >
          <LimitFigure bot={bot} codes={codes} />
          <Commands bot={bot} rows={limits} />
          <Points>
            <div>
              <dt>Up to seven days</dt>
              <dd>Wherever the price goes in that time, PINS follows the order until it fills.</dd>
            </div>
            <div>
              <dt>10% around the price</dt>
              <dd>A buy limit can sit at most 10% above the price, a sell limit at most 10% below it. Further out, the post is refused and the reply says why.</dd>
            </div>
            <div>
              <dt>Past the price</dt>
              <dd>A limit already through the price fills at once, at the market&apos;s own price.</dd>
            </div>
            <div>
              <dt>Two replies</dt>
              <dd>The first says what is on the book. The second comes when it fills, with the price it filled at.</dd>
            </div>
            <div>
              <dt>Words, not turbo</dt>
              <dd>Turbo is always a market order: speed is its point. A limit is written in the long form.</dd>
            </div>
            <div>
              <dt>Out with one word</dt>
              <dd>
                <span className="lp-token">cancel btc</span> takes back every open order you have on BTC.
              </dd>
            </div>
          </Points>
        </Section>

        <Section
          id="making"
          index="04"
          name="Democratizing market making"
          title={
            <>
              Democratizing
              <br />
              Market Making.
            </>
          }
          lead={
            <>
              <span className="lp-token">make start</span> and PINS quotes five markets on both sides of your own account: small orders that wait on the book, filled by other
              people&apos;s trades, again and again until <span className="lp-token">make stop</span>.
            </>
          }
        >
          <MakingFigure bot={bot} codes={codes} />
          <Commands bot={bot} rows={making} />
          <Points>
            <div>
              <dt>Maker orders only</dt>
              <dd>
                Each quote rests on the book and fills when someone else trades into it, priced from live outside prices so it stays off the side about to be run over.
              </dd>
            </div>
            <div>
              <dt>One quote&apos;s worth at most</dt>
              <dd>
                $25 a side in each market to start, at 10x, then sized by how each side fills: up to $200 where fills go well, down to the minimum where they lose. Flat, it
                quotes both sides; holding, only the way back.
              </dd>
            </div>
            <div>
              <dt>It never stops on its own</dt>
              <dd>
                Only <span className="lp-token">make stop</span> ends it, or a balance that can no longer carry one quote.
              </dd>
            </div>
            <div>
              <dt>Careful on the way</dt>
              <dd>It steps aside for a minute when the price jumps, and closes anything it has held for ten minutes. Then it goes on.</dd>
            </div>
            <div>
              <dt>0.002% a fill</dt>
              <dd>PINS&apos;s fee on market making, where a trade pays {fee}.</dd>
            </div>
            <div>
              <dt>Never against you</dt>
              <dd>When you trade the same market yourself, its quotes step out of the way, so your order never meets them.</dd>
            </div>
          </Points>
        </Section>

        <Section
          id="setup"
          index="05"
          name="Set up"
          title={
            <>
              Set up once.
              <br />
              Then trade from
              <br />
              your timeline.
            </>
          }
          lead="It happens on the app, once. After that every trade is a reply."
        >
          <div className="lp-setup">
            <ol className="lp-steps">
              <li>
                <b>01</b>
                <h3>Connect</h3>
                <p>Your wallet and your X account. Signing in costs nothing and sends no transaction.</p>
              </li>
              <li>
                <b>02</b>
                <h3>Approve</h3>
                <p>
                  Two signatures on PopDEX: a key that can trade and cancel for {days} days, and the {fee ?? '0.005%'} fee. It can never withdraw or move funds.
                </p>
              </li>
              <li>
                <b>03</b>
                <h3>Post</h3>
                <p>Reply under any post, or post on your own. PINS places it and answers with the fill.</p>
              </li>
            </ol>
            <dl className="lp-know">
              <div>
                <dt>Your own account</dt>
                <dd>PINS trades on the PopDEX account you approve, and only there. It never holds your funds.</dd>
              </div>
              <div>
                <dt>No caps of ours</dt>
                <dd>Any size, any leverage up to the market&apos;s own maximum on PopDEX.</dd>
              </div>
              <div>
                <dt>No size means all of it</dt>
                <dd>
                  <span className="lp-token">lb</span> puts your whole balance into BTC at 1x. <span className="lp-token">50p</span> is half of it.
                </dd>
              </div>
              <div>
                <dt>Only trades get a reply</dt>
                <dd>Talk is never traded. A command inside a sentence is left alone.</dd>
              </div>
              <div>
                <dt>Two unreadable commands block</dt>
                <dd>
                  Ordinary words never count. <a className="lp-link" href={appUrl('/guide#faq')}>The guide says what does.</a>
                </dd>
              </div>
            </dl>
          </div>
        </Section>

        {/* the way in: a black band, with posts that keep getting a first reply behind the right half (Flow.tsx) */}
        <section className="lp-close" aria-labelledby="lp-close-title">
          <div className="lp-wrap lp-close__row">
            <div className="lp-close__words">
              <h2 id="lp-close-title" className="lp-h2">
                Be first under
                <br />
                the next post.
              </h2>
              <div className="lp-close__end">
                {start}
                <p className="lp-label">About two minutes: a wallet, X, two signatures</p>
              </div>
            </div>
          </div>
          <Flow />
        </section>
      </main>

      <footer className="lp-foot">
        <div className="lp-wrap lp-foot__row">
          <div>
            <a className="lp-brand" href="/" aria-label="PINS, top of the page" onClick={(e) => follow(e, '/', null)}>
              <Mark />
              PINS
            </a>
            <p className="lp-foot__line">Trading on X, settled on PopDEX. By Pinsider.</p>
            <p className="lp-label lp-foot__ver" data-web-version={WEB.version} title={`commit ${WEB.commit}${cfg?.version ? ` / ${cfg.version.commit}` : ''}`}>
              PINS {liveApp(WEB.app, cfg?.version?.app)} · web {WEB.version}
              {cfg?.version ? ` · server ${cfg.version.server}` : ''}
              {cfg ? ` · PopDEX ${cfg.network}${cfg.exec === 'paper' ? ', paper' : ''}` : ''}
            </p>
          </div>
          <nav className="lp-foot__nav" aria-label="Footer">
            <a href={`https://x.com/${bot}`} target="_blank" rel="noopener noreferrer">
              @{bot} on X <ArrowUpRight size={13} strokeWidth={2.4} aria-hidden />
            </a>
            <a href={appUrl()}>Set up</a>
            <a href={appUrl('/guide')}>Guide</a>
            {/* documents, downloaded as they are: `public/lite.pdf` is a copy of `docs/PINS-Litepaper.pdf`
                (copy it again when the litepaper changes). The pitch deck is not made yet, so its address
                gives the litepaper until it is (next.config.mjs, redirects) */}
            <a href="/lite.pdf" download="PINS-litepaper.pdf" type="application/pdf">
              Litepaper <Download size={13} strokeWidth={2.4} aria-hidden />
            </a>
            <a href="/deck.pdf" download="PINS-litepaper.pdf" type="application/pdf">
              Pitch deck <Download size={13} strokeWidth={2.4} aria-hidden />
            </a>
            <a href="https://x.com/pinsiderorg" target="_blank" rel="noopener noreferrer">
              Pinsider on X <ArrowUpRight size={13} strokeWidth={2.4} aria-hidden />
            </a>
          </nav>
        </div>
      </footer>
    </div>
  );
}

function Copy({ text }: { text: string }) {
  const [state, setState] = useState<'Copy' | 'Copied' | 'Failed'>('Copy');
  return (
    <button
      type="button"
      className="lp-copy"
      data-done={state !== 'Copy' || undefined}
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(text);
          setState('Copied');
        } catch {
          setState('Failed');
        }
        setTimeout(() => setState('Copy'), 1500);
      }}
    >
      {state}
    </button>
  );
}
