'use client';

// The template, part by part: one command, each word labeled with what it does. The words
// arrive left to right the first time the section comes into view.

import type { CSSProperties } from 'react';

import { Code, SectionTitle, useInView } from './ui';

type Part = { word: string; label: string; note: string; tone: 'mention' | 'brand' | 'bone' | 'optional' };

  const [ref, seen] = useInView<HTMLDivElement>(0.4);
  const size = min * 2 + 20;
  const parts: Part[] = [
    { word: `@${bot}`, label: 'Mention', note: 'the bot, in a reply or a post', tone: 'mention' },
    { word: 'long', label: 'Action', note: 'long · short · close', tone: 'brand' },
    { word: 'btc', label: 'Market', note: 'btc · eth · us500 · us100', tone: 'bone' },
    { word: `${size}$`, label: 'Size', note: `USD, $${min} to $${max}`, tone: 'bone' },
    { word: '10x', label: 'Leverage', note: `optional, up to ${maxLeverage}x`, tone: 'optional' },
  ];
  const ink = {
    mention: 'text-[#1d9bf0]',
    brand: 'text-brand-bright',
    bone: 'text-bone',
    optional: 'text-muted',
  };
  const rule = {
    mention: 'bg-[#1d9bf0]/60',
    brand: 'bg-brand-bright',
    bone: 'bg-bone/50',
    optional: 'bg-line',
  };
  return (
    <section id="template" className="scroll-mt-24">
      <SectionTitle eyebrow="The template" title="One line. One trade.">
        Mention the bot, then say what to do. Any order, any case. Reply under any post, or post it on its own.
      </SectionTitle>
      <div ref={ref} data-in={seen || undefined} className="rh-template relative overflow-hidden rounded-3xl border border-line bg-surface px-5 py-8 sm:px-10 sm:py-12">
        <div className="pointer-events-none absolute -right-24 -top-24 size-72 rounded-full bg-brand/20 blur-3xl" aria-hidden />
        <ol className="relative flex flex-wrap items-start gap-x-6 gap-y-8 sm:gap-x-8">
          {parts.map((p, i) => (
            <li key={p.label} className="rh-part min-w-[96px]" style={{ '--i': i } as CSSProperties}>
              <span className={`block font-mono text-[28px] font-bold leading-none tracking-tight sm:text-[40px] ${ink[p.tone]}`}>{p.word}</span>
              <span className={`rh-rule mt-4 block h-[2px] origin-left rounded-full ${rule[p.tone]} ${p.tone === 'optional' ? 'opacity-70' : ''}`} aria-hidden />
              <span className="mt-3 block text-[11px] font-bold uppercase tracking-[0.16em] text-fg">{p.label}</span>
              <span className="mt-1 block text-[13px] text-muted">{p.note}</span>
            </li>
          ))}
        </ol>
      </div>
      <ul className="mt-6 grid gap-3 text-[14px] text-muted sm:grid-cols-3">
        <li className="rounded-2xl border border-line bg-surface p-4">
          <span className="mb-1 block font-semibold text-fg">The size is the position</span>
          <Code>{`${size}$ 10x`}</Code> is a ${size} position on ${(size / 10).toFixed(2)} of margin.
        </li>
        <li className="rounded-2xl border border-line bg-surface p-4">
          <span className="mb-1 block font-semibold text-fg">Closing needs only the market</span>
          <Code>{`@${bot} close btc`}</Code> closes the whole position.
        </li>
        <li className="rounded-2xl border border-line bg-surface p-4">
          <span className="mb-1 block font-semibold text-fg">Incomplete posts are skipped</span>
          No size, or two exchanges: no trade and no reply.
        </li>
      </ul>
    </section>
  );
}
