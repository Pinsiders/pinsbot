'use client';

// The guide: examples to copy or post straight to X, the long form, limit orders, market
// making, what a reply looks like, the commands whose meaning comes from the action letter
// being first, and the market codes. The codes come from the server (the parser's own table),
// so this page can never disagree with the bot.

import { type ReactNode, useState } from 'react';

import type { Codes } from '@/lib/api';

import { ReplyExample } from './ReplyExample';
import { Code, SectionTitle } from './ui';

function Example({ text, what }: { text: string; what: string }) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      setCopied(false);
    }
  };
  return (
    <li className="glass-light relative flex flex-col gap-3 rounded-2xl border border-white/[0.08] bg-[rgba(20,21,26,0.5)] p-4 backdrop-blur-xl transition-colors hover:border-brand-soft/40 sm:flex-row sm:items-center">
      <div className="relative min-w-0 flex-1">
        <p className="truncate font-mono text-[15px] font-bold text-fg">{text}</p>
        <p className="mt-1 text-[13px] text-muted">{what}</p>
      </div>
      <div className="relative flex shrink-0 gap-2">
        <button type="button" onClick={copy} className="pd-btn pd-btn--ghost pd-btn--sm">
          {copied ? 'Copied' : 'Copy'}
        </button>
        <a
          href={`https://x.com/intent/post?text=${encodeURIComponent(text)}`}
          target="_blank"
          rel="noopener noreferrer"
          className="pd-btn pd-btn--soft pd-btn--sm"
        >
          Post on X
        </a>
      </div>
    </li>
  );
}

/** A named form of a command, with what it does: rows in a ruled list. */
function Form({ command, what, children }: { command: string; what: string; children?: ReactNode }) {
  return (
    <li className="grid gap-2 border-t border-white/[0.07] py-4 first:border-t-0 sm:grid-cols-[minmax(0,19rem)_1fr] sm:gap-6">
      <Code>{command}</Code>
      <div className="min-w-0 text-[14px] text-muted">
        <span className="font-semibold text-fg">{what}.</span>
        {children && <p className="mt-1">{children}</p>}
      </div>
    </li>
  );
}

function Panel({ title, lead, id, children }: { title: string; lead?: ReactNode; id?: string; children: ReactNode }) {
  return (
    <div id={id} className="mt-10 scroll-mt-24 rounded-[22px] border border-white/[0.08] bg-[rgba(20,21,26,0.55)] p-5 shadow-card backdrop-blur-xl sm:p-7">
      <h3 className="text-[17px] font-bold text-fg">{title}</h3>
      {lead && <p className="mt-1 max-w-3xl text-[14px] text-muted">{lead}</p>}
      {children}
    </div>
  );
}

/** Commands whose meaning comes from the action letter being first (docs/market-codes.md). */
const BY_POSITION: [string, string, string][] = [
  ['cl', 'close LINK', 'ccl closes crude oil'],
  ['cn', 'close NEAR', 'ccn closes COIN'],
  ['cs', 'close SOL', 'ccs closes CBRS'],
  ['sl500', 'short LINK $500', 'lsl500 / ssl500 for SOXL'],
  ['sx500', 'short XRP $500', 'lsx500 / ssx500 for SpaceX'],
  ['sol500', 'short ORCL $500', 'ss500 / ssol500 for SOL'],
  ['sg500', 'short GRAM $500', 'lsg500 / ssg500 for Samsung'],
];

function CodeGrid({ rows }: { rows: [string, string][] }) {
  return (
    <ul className="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-4">
      {rows.map(([code, market]) => (
        <li key={code} className="flex items-center justify-between gap-3 rounded-xl border border-white/[0.07] bg-[rgba(20,21,26,0.5)] px-3 py-2 backdrop-blur-md">
          <span className="font-mono text-[15px] font-bold text-brand-tint">{code}</span>
          <span className="truncate text-[13px] text-muted">{market}</span>
        </li>
      ))}
    </ul>
  );
}

/** What PINS answers on X, in its own words (crates/bot/src/pipeline.rs). */
const REPLIES: [string, string][] = [
  ['A market order, filled', '🟢 Long BTC · 10x\n💵 Size: $50.00\n🎯 Bought 0.001083 BTC at 46,156.00\n⚡ Post to fill: 4.80 s\n🏦 PopDEX'],
  ['A close, with its profit', '✅ Closed BTC long\n🎯 Sold 0.001083 BTC at 46,200.00\n📈 PnL: +$0.05 · ROE +0.95%\n⚡ Post to fill: 5.30 s\n🏦 PopDEX'],
  ['A limit order on the book', '📌 Limit long BTC · 25x\n💵 Size: $500.00\n🎯 Buy 0.010839 BTC at 46,000.00\n⏳ On the book; a reply follows here when it fills\n⚡ Post to order: 4.90 s\n🏦 PopDEX'],
  ['The same order, hours later', '✅ Limit filled: Long BTC · 25x\n🎯 Bought 0.010839 BTC at 46,000.00\n⏱ Post to fill: 2 h 13 min\n🏦 PopDEX'],
];

export function Commands({ bot, min, codes }: { bot: string; min: number; codes: Codes | null }) {
  const examples = [
    { text: `@${bot} l10b${min * 2}`, what: `A $${min * 2} BTC long at 10x` },
    { text: `@${bot} l10b`, what: 'BTC long at 10x with your whole available balance' },
    { text: `@${bot} s5na25p`, what: 'NVDA short at 5x with a quarter of your balance' },
    { text: `@${bot} lsui1k`, what: 'A $1,000 SUI long: any PopDEX symbol works too' },
    { text: `@${bot} cb`, what: 'Closes your whole BTC position' },
    { text: `@${bot} long btc 500$ 25`, what: 'The long form: a $500 BTC long at 25x' },
    { text: `@${bot} long btc 500$ limit 44k`, what: 'A limit order: long BTC with $500 when the price comes down to 44,000' },
    { text: `@${bot} make start btc 10x`, what: 'Market making on BTC: small orders on both sides, from your balance' },
    { text: `@${bot} make stop`, what: 'Ends market making and closes what it holds' },
  ];
  const groups = codes ? [...new Set(codes.ttc.map(([, , g]) => g))] : [];
  return (
    <div id="commands" className="scroll-mt-24">
      <SectionTitle eyebrow="Commands" title={<>Copy one, or <em>post</em> it straight to X</>}>
        Each one is a complete command. Under a post, reply with the same words; on its own, post it as it is.
      </SectionTitle>
      {/* one column held to the page's width: a long command is cut with an ellipsis, never
          wider than a phone */}
      <ul className="grid grid-cols-[minmax(0,1fr)] gap-3">
        {examples.map((e) => (
          <Example key={e.text} {...e} />
        ))}
      </ul>

      <Panel title="What a reply looks like" id="replies" lead="Every reply says how long it took from your post to the fill. Only trades are answered: talk gets no reply.">
        <div className="mt-5 grid gap-3 md:grid-cols-2">
          {REPLIES.map(([title, text]) => (
            <ReplyExample key={title} bot={bot} title={title} text={text} />
          ))}
        </div>
        <p className="mt-4 text-[14px] text-muted">
          A command that is read and refused is answered too, with the reason: <Code>⛔ Not executed</Code>, then a line such as <Code>📝 150x is above this market&apos;s 100x maximum</Code>.
        </p>
      </Panel>

      <Panel title="The long form" id="long-form" lead="Words, in any order and any case. Codes and full symbols both work, including symbols with digits (us500).">
        <ul className="mt-4">
          <Form command="long btc 50$ 10x" what="An open" />
          <Form command="close tsla" what="A close: the whole position" />
          <Form command="long btc 500 lev 25" what="Leverage written after lev or leverage">
            It also takes <Code>x25</Code>, or the one bare whole number beside a size written as money or a percent: <Code>long btc 500$ 25</Code>. Two bare numbers (<Code>long btc 500 25</Code>) are two sizes, and are refused.
          </Form>
          <Form command="long btc 50% 10" what="Half of your balance at 10x">
            No size at all means the whole balance (<Code>long btc 10x</Code>). That runs only when every word of the post is a command word: "gonna long btc tonight" is talk, never a trade.
          </Form>
        </ul>
      </Panel>

      <Panel title="Limit orders" id="limits" lead="The long form only: turbo stays market orders, for speed. Write limit and its price.">
        <ul className="mt-4">
          <Form command="long btc 500$ limit 44k" what="A long that waits for the price to come down">
            Through the price, it fills at once. Otherwise it rests on the book, and a second reply follows under the same post when it fills.
          </Form>
          <Form command="short eth 100$ limit 1500" what="A short that waits for the price to rise" />
          <Form command="close btc limit 48k" what="Take profit: closes the BTC long at 48,000">
            It only reduces the position, never opens one.
          </Form>
          <Form command="cancel btc" what="Cancels every open order you have in BTC" />
        </ul>
        <ul className="mt-5 grid gap-2 text-[14px] text-muted sm:grid-cols-2">
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">
            Never <Code>@44000</Code>: on X that is a mention. The post is refused, and the reply says to write <Code>limit 44000</Code>.
          </li>
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">
            A buy limit may sit at most 10% above PopDEX&apos;s price, a sell limit at most 10% below it.
          </li>
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">A resting order is followed for 7 days. After that it stays on PopDEX, on its own.</li>
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">
            Its fill, or its end, gets one more reply: the price it filled at, and the PnL for a close.
          </li>
        </ul>
      </Panel>

      <Panel title="Market making" id="making" lead="Small orders on both sides of a market, again and again, on your own account. It takes no amount: it quotes with your balance.">
        <ul className="mt-4">
          <Form command="make start" what="Starts it on BTC at 1x" />
          <Form command="make start btc 10x" what="Starts it on a market, at a leverage">
            The words go in any order: <Code>make start 10x btc</Code> and <Code>make start btc</Code> work too.
          </Form>
          <Form command="make stop" what="Ends it, and closes what it holds">
            <Code>make stop btc</Code> names the market.
          </Form>
        </ul>
        <ul className="mt-5 grid gap-2 text-[14px] text-muted sm:grid-cols-2">
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">Quotes of $100 each, or what your balance carries when that is less. As the balance runs down, they shrink to fit.</li>
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">Maker orders only: a buy at the bid and a sell at the ask. It holds one quote at most, for 10 minutes at most.</li>
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">
            It pauses when the price jumps, and pulls its quotes aside when one of your own orders comes, so the two never meet.
          </li>
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">It never stops on its own: only make stop ends it, or a balance that can no longer carry one quote.</li>
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">Its fee is 0.002% of each fill, not the 0.1% of a trade. Over time the balance may be spent on fees and small losses, never all at once.</li>
          <li className="rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2">One run at a time. When it ends, the reply says how long it ran, its fills and its PnL after fees.</li>
        </ul>
        <p className="mt-4 text-[14px] text-muted">It is switched on per server. Where it is off, <Code>make start</Code> is answered "Market making is not switched on yet"; <Code>make stop</Code> always works.</p>
      </Panel>

      <Panel title="Read by position" id="position">
        <p className="mt-1 max-w-3xl text-[14px] text-muted">
          The action letter always comes first, so every token means exactly one thing. These read differently from how they may look:
        </p>
        <ul className="mt-4 grid gap-2 sm:grid-cols-2">
          {BY_POSITION.map(([cmd, means, other]) => (
            <li key={cmd} className="flex flex-wrap items-baseline gap-x-2 rounded-xl border border-white/[0.07] bg-ink/50 px-3 py-2 text-[14px]">
              <Code>{cmd}</Code>
              <span className="text-fg">{means}</span>
              <span className="text-muted">· {other}</span>
            </li>
          ))}
        </ul>
      </Panel>

      <div id="codes" className="mt-10 scroll-mt-24 space-y-8">
        <div>
          <h3 className="text-[17px] font-bold text-fg">Crypto Tag Codes (CTC)</h3>
          <p className="mb-4 mt-1 text-[14px] text-muted">One letter for the best-known coins. Every other coin on PopDEX trades by its symbol.</p>
          {codes ? <CodeGrid rows={codes.ctc} /> : <div className="h-40 animate-pulse rounded-2xl bg-surface-2/60" />}
        </div>
        <div>
          <h3 className="text-[17px] font-bold text-fg">TradFi Tag Codes (TTC)</h3>
          <p className="mb-4 mt-1 text-[14px] text-muted">Stocks, indices and commodities. In the long form, write the symbol for AAVE, AMZN and ANT: a, an and at are English words there.</p>
          {codes ? (
            <div className="space-y-5">
              {groups.map((g) => (
                <div key={g}>
                  <p className="pd-caption mb-2">{g}</p>
                  <CodeGrid rows={codes.ttc.filter(([, , group]) => group === g).map(([c, m]) => [c, m])} />
                </div>
              ))}
            </div>
          ) : (
            <div className="h-64 animate-pulse rounded-2xl bg-surface-2/60" />
          )}
        </div>
      </div>
    </div>
  );
}
