'use client';

// Why replying wins: the usual way takes five steps across apps while the moment passes;
// with makrtakr the reply under the post is the trade. The bars fill when the section comes
// into view: slowly for the usual way, at once for the reply.

import type { CSSProperties } from 'react';

import { Pill, SectionTitle, useInView } from './ui';

const USUAL = ['See the post', 'Open the exchange', 'Find the market', 'Set size and leverage', 'Confirm the order'];

export function Speed({ bot, home }: { bot: string; home: string }) {
  const [ref, seen] = useInView<HTMLDivElement>(0.4);
  return (
    <section id="why" className="scroll-mt-24">
      <SectionTitle eyebrow="Why reply" title="The hype moves in seconds.">
        When a big account posts, the price reacts before most people have opened an app. With makrtakr there is nothing to open: the reply under the post is the trade.
      </SectionTitle>
      <div ref={ref} data-in={seen || undefined} className="rh-speed grid gap-4 md:grid-cols-2">
        <article className="flex flex-col rounded-3xl border border-line bg-surface p-6">
          <div className="mb-5 flex items-center justify-between gap-3">
            <h3 className="text-[17px] font-bold text-fg">The usual way</h3>
            <Pill>5 steps, 2 apps</Pill>
          </div>
          <ol className="mb-6 grid gap-2.5">
            {USUAL.map((step, i) => (
              <li key={step} className="rh-step flex items-center gap-3 text-[15px] text-muted" style={{ '--i': i } as CSSProperties}>
                <span className="grid size-6 shrink-0 place-items-center rounded-full border border-line text-[12px] font-bold">{i + 1}</span>
                {step}
              </li>
            ))}
          </ol>
          <div className="mt-auto h-1.5 overflow-hidden rounded-full bg-surface-3" aria-hidden>
            <span className="rh-bar rh-bar--slow block h-full rounded-full bg-muted/60" />
          </div>
          <p className="mt-2 text-[13px] text-muted">The moment is gone by the time the order is in.</p>
        </article>

        <article className="relative flex flex-col overflow-hidden rounded-3xl border border-brand/50 bg-gradient-to-b from-brand/[0.12] to-surface p-6 shadow-glow">
          <div className="mb-5 flex items-center justify-between gap-3">
            <h3 className="text-[17px] font-bold text-white">With makrtakr</h3>
            <Pill tone="brand">1 reply</Pill>
          </div>
          <div className="mb-6 rounded-2xl border border-line bg-ink/70 p-4">
            <p className="text-[13px] text-muted">Replying to @bigaccount</p>
            <p className="mt-1 font-mono text-[16px] text-bone">
              <span className="text-[#1d9bf0]">@{bot}</span> long btc 50$ 10x
            </p>
          </div>
          <div className="mt-auto h-1.5 overflow-hidden rounded-full bg-surface-3" aria-hidden>
            <span className="rh-bar rh-bar--fast block h-full rounded-full bg-good" />
          </div>
          <p className="rh-done mt-2 flex items-center gap-2 text-[13px] text-fg">
            <span className="size-1.5 rounded-full bg-good" aria-hidden />
            Filled on your own {home} account, right where you already are.
          </p>
        </article>
      </div>
    </section>
  );
}
