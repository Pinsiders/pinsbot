'use client';

// Why replying wins: the usual way takes five steps across apps while the moment passes;
// with PINS the reply under the post is the trade. The bars fill when the section comes
// into view: slowly for the usual way, at once for the reply.

import type { CSSProperties } from 'react';

import { Avatar, Glass, Pill, SectionTitle, useInView } from './ui';

const USUAL = ['See the post', 'Open the exchange', 'Find the market', 'Set size and leverage', 'Confirm the order'];

export function Speed({ bot }: { bot: string }) {
  const [ref, seen] = useInView<HTMLDivElement>(0.4);
  return (
    <section id="speed" className="scroll-mt-24">
      <SectionTitle eyebrow="Speed" title={<>One reply instead of five <em>steps</em></>}>
        When a big account posts, the price reacts before most people have opened an app. With PINS there is nothing to open: the reply under the post is the trade.
      </SectionTitle>
      <div ref={ref} data-in={seen || undefined} className="rh-speed grid gap-4 md:grid-cols-2">
        <Glass className="flex flex-col p-6 sm:p-7">
          <div className="mb-5 flex items-center justify-between gap-3">
            <h3 className="text-[17px] font-bold text-fg">The usual way</h3>
            <Pill>5 steps, 2 apps</Pill>
          </div>
          <ol className="mb-6 grid gap-2.5">
            {USUAL.map((step, i) => (
              <li key={step} className="rh-step flex items-center gap-3 text-[15px] text-muted" style={{ '--i': i } as CSSProperties}>
                <span className="grid size-6 shrink-0 place-items-center rounded-[7px] border border-line-2 font-mono text-[12px] font-bold">{i + 1}</span>
                {step}
              </li>
            ))}
          </ol>
          <div className="pd-track mt-auto" aria-hidden>
            <span className="rh-bar rh-bar--slow block h-full rounded-full bg-dim" />
          </div>
          <p className="mt-2 text-[13px] text-muted">The moment is gone by the time the order is in.</p>
        </Glass>

        <Glass tone="brand" className="flex flex-col p-6 sm:p-7">
          <div className="mb-5 flex items-center justify-between gap-3">
            <h3 className="text-[17px] font-bold text-fg">With PINS</h3>
            <Pill tone="brand">1 reply</Pill>
          </div>
          <div className="mb-6 grid gap-3">
            <div className="rounded-2xl border border-white/[0.08] bg-ink/60 p-4">
              <p className="text-[13px] text-dim">Replying to @bigaccount</p>
              <p className="mt-1 font-mono text-[16px] font-bold text-fg">
                <span className="font-sans font-semibold text-brand-tint">@{bot}</span> l10b50
              </p>
            </div>
            <div className="flex gap-3 rounded-2xl border border-white/[0.08] bg-ink/60 p-4">
              <Avatar size={32} />
              <div className="min-w-0">
                <p className="text-[13px] text-dim">
                  <span className="font-semibold text-fg">PINS</span> @{bot}
                </p>
                <p className="mt-1 text-[14px] text-fg">Long BTC $50.00 at 10x on PopDEX.</p>
                <p className="mt-2">
                  <Pill tone="good" live>
                    Filled
                  </Pill>
                </p>
              </div>
            </div>
          </div>
          <div className="pd-track mt-auto" aria-hidden>
            <span className="rh-bar rh-bar--fast pd-fill pd-fill--green block" />
          </div>
          <p className="rh-done mt-2 flex items-center gap-2 text-[13px] text-fg">
            <span className="size-1.5 rounded-full bg-good shadow-[0_0_10px_rgba(23,167,129,0.8)]" aria-hidden />
            Filled on your own PopDEX account, right where you already are.
          </p>
        </Glass>
      </div>
    </section>
  );
}
