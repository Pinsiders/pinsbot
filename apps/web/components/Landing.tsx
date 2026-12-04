'use client';

// The landing's own sections in the Pinsider look: the replies sliding by under the hero, the
// hero's rolling figures, the key points, the three steps and the closing call to action.

import { Funnel, MessageSquareReply, Percent, Scale, ShieldCheck, Zap } from 'lucide-react';
import type { ReactNode } from 'react';

import { Count } from './kit/motion/Count';
import { Code, Glass, IconSquare, nth, Pill, Reveal, SectionTitle, useInView } from './ui';

/** Replies people post under market-moving posts, sliding by under the hero. */
export function Marquee({ bot }: { bot: string }) {
  const lines = ['l10b50', 'long btc 50$ 10x', 'se30', 's5na250', 'cb', 'lsui1k', 'long gold 40$ 3x', 'l20e60', 'lh50p', 'close eth', 'l3gd200'];
  const row = (copy: boolean) =>
    lines.map((l) => (
      <span
        key={`${l}-${copy}`}
        aria-hidden={copy || undefined}
        className="inline-flex shrink-0 items-center gap-2 rounded-xl border border-white/[0.08] bg-[rgba(20,21,26,0.55)] px-4 py-2.5 font-mono text-[14px] text-fg backdrop-blur-md"
      >
        <span className="text-brand-tint">@{bot}</span> {l}
      </span>
    ));
  return (
    <div className="rh-marquee overflow-hidden py-1" aria-label="Example replies">
      <div className="rh-marquee__track flex w-max gap-3">
        {row(false)}
        {row(true)}
      </div>
    </div>
  );
}

type Figure = { label: string; value: number; format: (n: number) => string; sub: string };

/** The hero's figures: they roll up from zero once, as the hero comes into view. */
export function HeroFigures({ codes, fee }: { codes: number; fee: number | null }) {
  const [ref, seen] = useInView<HTMLDListElement>(0.5);
  const whole = (n: number) => Math.round(n).toString();
  const figures: Figure[] = [
    { label: 'Markets', value: 100, format: whole, sub: 'crypto, stocks, gold, oil' },
    { label: 'Short codes', value: codes, format: whole, sub: 'one or two letters' },
    fee === null
      ? { label: 'Smallest trade', value: 15, format: (n) => `$${Math.round(n)}`, sub: 'and no cap of ours' }
      : { label: 'Per fill', value: fee, format: (n) => `${n.toFixed(1)}%`, sub: 'nothing else' },
  ];
  return (
    <dl ref={ref} className="pk-figures">
      {figures.map((f) => (
        <div key={f.label}>
          <dt className="pd-caption">{f.label}</dt>
          <dd className="pd-stat mt-1.5 text-fg">
            <Count value={seen ? f.value : 0} format={f.format} duration={1100} stagger={90} aria-label={f.format(f.value)} />
          </dd>
          <dd className="pk-figures__sub mt-1 text-[12px] leading-snug text-muted">{f.sub}</dd>
        </div>
      ))}
    </dl>
  );
}

type Point = { icon: ReactNode; title: string; body: ReactNode };

/** What makes PINS worth a reply: six glass cards that rise in and catch the pointer's light. */
export function Points({ bot, fee, min, days }: { bot: string; fee: string | null; min: number; days: number }) {
  const icon = { size: 18, strokeWidth: 2.2 } as const;
  const points: Point[] = [
    {
      icon: <MessageSquareReply {...icon} aria-hidden />,
      title: 'Trade where the news breaks',
      body: 'Reply under the post that moves the market. No app to open, no tab to find, no market to search for.',
    },
    {
      icon: <Zap {...icon} aria-hidden />,
      title: 'One token, read as four',
      body: (
        <>
          <Code>l10b50</Code> is long, 10x, BTC, $50. One or two letters for the best-known markets, the full symbol for every other.
        </>
      ),
    },
    {
      icon: <ShieldCheck {...icon} aria-hidden />,
      title: 'Your account, your funds',
      body: `PINS trades your own PopDEX account through an access key you approve. It can never withdraw, and it expires in ${days} days.`,
    },
    {
      icon: <Scale {...icon} aria-hidden />,
      title: 'Sized to your balance',
      body: (
        <>
          Leave the size out and PINS uses your whole available balance; <Code>50p</Code> is half of it. Leave the leverage out and it picks what fits.
        </>
      ),
    },
    {
      icon: <Funnel {...icon} aria-hidden />,
      title: 'Only trades get a reply',
      body: `An opinion is never a trade. When @${bot} answers, it mentions no one, so the thread stays yours.`,
    },
    {
      icon: <Percent {...icon} aria-hidden />,
      title: fee ? `${fee} per fill, nothing else` : 'No subscription',
      body: `No subscription and no limits of its own on size or leverage. The smallest trade is $${min}.`,
    },
  ];
  return (
    <section id="why" className="scroll-mt-24">
      <SectionTitle eyebrow="Why PINS" title={<>Built for the first <em>seconds</em></>}>
        The price reacts to a big post before most people have found the market. PINS removes every step between reading it and trading it.
      </SectionTitle>
      <Reveal className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        {points.map((p, i) => (
          <div key={p.title} style={nth(i)}>
            <Glass light className="h-full p-6">
              <IconSquare>{p.icon}</IconSquare>
              <h3 className="mt-5 text-[17px] font-bold tracking-[-0.01em] text-fg">{p.title}</h3>
              <p className="pd-body mt-2 text-[14px]">{p.body}</p>
            </Glass>
          </div>
        ))}
      </Reveal>
    </section>
  );
}

/** Set up once, then trade from the timeline: three steps. */
export function Steps({ bot, min, fee }: { bot: string; min: number; fee: string | null }) {
  const steps: { t: string; cue: string; d: ReactNode }[] = [
    { t: 'Connect', cue: 'Wallet and X', d: 'Sign in with your wallet and connect X on its own page. PINS only learns which account is yours.' },
    { t: 'Approve', cue: '2 signatures', d: `Two signatures on PopDEX: a trading key for your account only${fee ? `, and the ${fee} fee` : ''}. Nothing can be withdrawn.` },
    {
      t: 'Post',
      cue: '1 reply',
      d: (
        <>
          Write <Code>{`@${bot} l10b${min * 2}`}</Code> under any post. PINS places it on your account and replies with the fill.
        </>
      ),
    },
  ];
  return (
    <section id="how" className="scroll-mt-24">
      <SectionTitle eyebrow="How it works" title={<>Set up once. Trade from your <em>timeline</em></>} />
      <Reveal className="grid gap-4 md:grid-cols-3">
        {steps.map((s, i) => (
          <div key={s.t} style={nth(i)} className="relative">
            <Glass light className="h-full p-6">
              <div className="flex items-center justify-between">
                <span className="grid size-10 place-items-center rounded-[10px] border border-brand-soft/30 bg-brand-soft/[0.14] font-mono text-[15px] font-bold text-brand-tint">0{i + 1}</span>
                <Pill tone="muted">{s.cue}</Pill>
              </div>
              <h3 className="mt-5 text-[19px] font-bold tracking-[-0.015em] text-fg">{s.t}</h3>
              <p className="pd-body mt-2 text-[14px]">{s.d}</p>
            </Glass>
          </div>
        ))}
      </Reveal>
    </section>
  );
}

/** The closing call to action, in a glass card of its own. */
export function FinalCta({ children }: { children: ReactNode }) {
  return (
    <Reveal>
      <Glass tone="brand" className="px-6 py-14 text-center sm:px-12 sm:py-20">
        <p>
          <Pill tone="brand" live>
            Ready for the next post
          </Pill>
        </p>
        <h2 className="pk-hero__title mx-auto mt-5 max-w-3xl !text-[clamp(36px,5vw,60px)]">
          Be the first <em>reply</em>
        </h2>
        <p className="pd-body mx-auto mt-5 max-w-lg text-[16px]">The next market-moving post is minutes away. Set up once, then trade it from the timeline in one line.</p>
        <div className="mt-8 flex flex-wrap justify-center gap-3">{children}</div>
      </Glass>
    </Reveal>
  );
}
