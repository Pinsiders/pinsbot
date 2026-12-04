'use client';

// The template, part by part: the turbo token in its fixed order, each part labeled with what
// it does, then the same trade in the long form. The parts arrive left to right the first time
// the section comes into view.

import type { CSSProperties } from 'react';

import { Code, Glass, SectionTitle, useInView } from './ui';

type Part = { word: string; label: string; note: string; tone: 'mention' | 'brand' | 'bone' | 'optional' };

export function Template({ bot, min }: { bot: string; min: number }) {
  const [ref, seen] = useInView<HTMLDivElement>(0.4);
  const size = min * 2 + 20;
  const parts: Part[] = [
    { word: `@${bot}`, label: 'Mention', note: 'the bot, in a reply or a post', tone: 'mention' },
    { word: 'l', label: 'Action', note: 'l long · s short · c close', tone: 'brand' },
    { word: '10', label: 'Leverage', note: 'optional', tone: 'optional' },
    { word: 'b', label: 'Market', note: 'a code (b, e, na) or the symbol', tone: 'bone' },
    { word: `${size}`, label: 'Size', note: 'USD (1k, 2m); 50p is half your balance; none is all of it', tone: 'optional' },
  ];
  const ink = {
    mention: 'text-brand-tint',
    brand: 'text-brand-soft',
    bone: 'text-fg',
    optional: 'text-muted',
  };
  const rule = {
    mention: 'bg-brand-tint/50',
    brand: 'bg-gradient-to-r from-brand to-brand-soft shadow-[0_0_12px_rgba(128,119,255,0.7)]',
    bone: 'bg-fg/50',
    optional: 'bg-line-2',
  };
  return (
    <section id="template" className="scroll-mt-24">
      <SectionTitle eyebrow="The template" title={<>One token. One <em>trade</em></>}>
        Mention the bot, then one token in a fixed order: action, leverage, market, size. Prefer words? The long form takes them in any order.
      </SectionTitle>
      <div ref={ref} data-in={seen || undefined} className="rh-template">
        <Glass className="px-5 py-8 sm:px-10 sm:py-12">
        {/* on a phone the mention takes its own row and the token's four parts stay on one */}
        <ol className="relative grid grid-cols-4 items-start gap-x-3 gap-y-8 sm:flex sm:flex-wrap sm:gap-x-4">
          {parts.map((p, i) => (
            <li key={p.label} className={`rh-part min-w-0 ${i === 0 ? 'col-span-4 sm:mr-6 sm:min-w-[96px]' : 'sm:min-w-[64px]'}`} style={{ '--i': i } as CSSProperties}>
              <span className={`block font-mono text-[28px] font-bold leading-none tracking-tight sm:text-[40px] ${ink[p.tone]}`}>{p.word}</span>
              <span className={`rh-rule mt-4 block h-[2px] origin-left rounded-full ${rule[p.tone]} ${p.tone === 'optional' ? 'opacity-70' : ''}`} aria-hidden />
              <span className="mt-3 block text-[10px] font-bold uppercase tracking-[0.06em] text-brand-tint sm:text-[11px] sm:tracking-[0.12em]">{p.label}</span>
              <span className="mt-1 block text-[12px] text-muted sm:text-[13px]">{p.note}</span>
            </li>
          ))}
        </ol>
        <p className="mt-8 border-t border-line pt-5 text-[14px] text-muted">
          The same trade in the long form: <Code>{`@${bot} long btc ${size}$ 10x`}</Code>
        </p>
        </Glass>
      </div>
      <ul className="mt-6 grid gap-3 text-[14px] text-muted sm:grid-cols-3">
        <li className="rounded-2xl border border-white/[0.08] bg-[rgba(20,21,26,0.5)] p-5 backdrop-blur-xl">
          <span className="mb-1 block font-semibold text-fg">The size is the position</span>
          <Code>{`l10b${size}`}</Code> is a ${size} position on ${(size / 10).toFixed(2)} of margin. Leave out the size and your whole balance is used: <Code>lb</Code> at 1x,{' '}
          <Code>l10b</Code> at 10x.
        </li>
        <li className="rounded-2xl border border-white/[0.08] bg-[rgba(20,21,26,0.5)] p-5 backdrop-blur-xl">
          <span className="mb-1 block font-semibold text-fg">Closing needs only the market</span>
          <Code>cb</Code> or <Code>close btc</Code> closes the whole position.
        </li>
        <li className="rounded-2xl border border-white/[0.08] bg-[rgba(20,21,26,0.5)] p-5 backdrop-blur-xl">
          <span className="mb-1 block font-semibold text-fg">Unreadable tokens count</span>
          A token PINS cannot read (<Code>lzzz50</Code>) gets no reply and counts against you: two block the account.
        </li>
      </ul>
    </section>
  );
}
