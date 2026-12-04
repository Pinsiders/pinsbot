'use client';

// Examples to copy or post straight to X, the commands whose meaning comes from the action
// letter being first, and the market codes. The codes come from the server (the parser's own
// table), so this page can never disagree with the bot.

import { useState } from 'react';

import type { Codes } from '@/lib/api';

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
    <li className="flex flex-col gap-3 rounded-2xl border border-line bg-surface p-4 transition hover:border-[#3a3d42] sm:flex-row sm:items-center">
      <div className="min-w-0 flex-1">
        <p className="truncate font-mono text-[15px] text-bone">{text}</p>
        <p className="mt-1 text-[13px] text-muted">{what}</p>
      </div>
      <div className="flex shrink-0 gap-2">
        <button type="button" onClick={copy} className="h-8 rounded-full border border-line px-3.5 text-[13px] font-bold text-fg transition hover:bg-white/[0.06]">
          {copied ? 'Copied' : 'Copy'}
        </button>
        <a
          href={`https://x.com/intent/post?text=${encodeURIComponent(text)}`}
          target="_blank"
          rel="noopener noreferrer"
          className="inline-flex h-8 items-center rounded-full bg-bone px-3.5 text-[13px] font-bold text-ink transition hover:bg-white"
        >
          Post on X
        </a>
      </div>
    </li>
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
        <li key={code} className="flex items-center justify-between gap-3 rounded-xl border border-line bg-ink/60 px-3 py-2">
          <span className="font-mono text-[15px] font-bold text-bone">{code}</span>
          <span className="truncate text-[13px] text-muted">{market}</span>
        </li>
      ))}
    </ul>
  );
}

export function Commands({ bot, min, codes }: { bot: string; min: number; codes: Codes | null }) {
  const examples = [
    { text: `@${bot} l10b${min * 2}`, what: `A $${min * 2} BTC long at 10x` },
    { text: `@${bot} l10b`, what: 'BTC long at 10x with your whole available balance' },
    { text: `@${bot} s5na25p`, what: 'NVDA short at 5x with a quarter of your balance' },
    { text: `@${bot} se50`, what: 'A $50 ETH short, leverage from your balance' },
    { text: `@${bot} s5na250`, what: 'A $250 NVDA short at 5x' },
    { text: `@${bot} lsui1k`, what: 'A $1,000 SUI long: any PopDEX symbol works too' },
    { text: `@${bot} cb`, what: 'Closes your whole BTC position' },
    { text: `@${bot} long gold 40$ 3x`, what: 'The long form: words in any order' },
  ];
  const groups = codes ? [...new Set(codes.ttc.map(([, , g]) => g))] : [];
  return (
    <section id="commands" className="scroll-mt-24">
      <SectionTitle eyebrow="Commands" title="Copy one, or post it straight to X.">
        Each one is a complete trade. Under a big account&apos;s post, reply with the same words.
      </SectionTitle>
      <ul className="grid gap-3">
        {examples.map((e) => (
          <Example key={e.text} {...e} />
        ))}
      </ul>

      <div className="mt-10 rounded-3xl border border-line bg-surface p-5 sm:p-6">
        <h3 className="text-[17px] font-bold text-white">Read by position</h3>
        <p className="mt-1 text-[14px] text-muted">
          The action letter always comes first, so every token means exactly one thing. These read differently from how they may look:
        </p>
        <ul className="mt-4 grid gap-2 sm:grid-cols-2">
          {BY_POSITION.map(([cmd, means, other]) => (
            <li key={cmd} className="flex flex-wrap items-baseline gap-x-2 rounded-xl border border-line bg-ink/60 px-3 py-2 text-[14px]">
              <Code>{cmd}</Code>
              <span className="text-fg">{means}</span>
              <span className="text-muted">· {other}</span>
            </li>
          ))}
        </ul>
      </div>

      <div id="codes" className="mt-10 scroll-mt-24 space-y-8">
        <div>
          <h3 className="text-[17px] font-bold text-white">Crypto Tag Codes (CTC)</h3>
          <p className="mb-4 mt-1 text-[14px] text-muted">One letter for the best-known coins. Every other coin on PopDEX trades by its symbol.</p>
          {codes ? <CodeGrid rows={codes.ctc} /> : <div className="h-40 animate-pulse rounded-2xl bg-surface-2" />}
        </div>
        <div>
          <h3 className="text-[17px] font-bold text-white">TradFi Tag Codes (TTC)</h3>
          <p className="mb-4 mt-1 text-[14px] text-muted">Stocks, indices and commodities. In the long form, write the symbol for AAVE, AMZN and ANT: a, an and at are English words there.</p>
          {codes ? (
            <div className="space-y-5">
              {groups.map((g) => (
                <div key={g}>
                  <p className="mb-2 text-[12px] font-bold uppercase tracking-[0.16em] text-fg">{g}</p>
                  <CodeGrid rows={codes.ttc.filter(([, , group]) => group === g).map(([c, m]) => [c, m])} />
                </div>
              ))}
            </div>
          ) : (
            <div className="h-64 animate-pulse rounded-2xl bg-surface-2" />
          )}
        </div>
      </div>
    </section>
  );
}
