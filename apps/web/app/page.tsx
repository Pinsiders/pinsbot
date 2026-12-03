import { ArrowRight, KeyRound, OctagonX, ShieldCheck, Timer } from 'lucide-react';
import type { ReactNode } from 'react';

import { HowItWorks } from '@/components/landing/HowItWorks';
import { PinmakerHero } from '@/components/hero/PinmakerHero';
import { ButtonLink, Card, Pill, SectionHead, StatRow } from '@/components/ui';
import { usdWhole } from '@/lib/format';
import { feeTerms } from '@/lib/server/api';

export const revalidate = 60;

/** VIP 0 maker fee per $1M, and what a typical PopDEX volume bot adds (Phase 0 research). */
const MAKER_PER_MILLION = 100;
const TYPICAL_BOT_PER_MILLION = 110; // $80 maker fee after a 20% referral discount, plus a 0.003% bot fee ($30)

const FAQ: { q: string; a: ReactNode }[] = [
  {
    q: 'Can Pinmaker withdraw my funds?',
    a: 'No. It trades through a PopDEX agent key, and PopDEX agents cannot withdraw or transfer. Pinmaker signs only order and leverage calls for your own account, and the key expires after 30 days.',
  },
  {
    q: 'Does it make money?',
    a: 'Do not expect it to. Quoting for volume usually costs more than the fees alone, because fills often come just before the price moves against them. The cabinet shows your real cost per $1M and per ticket from your own fills.',
  },
  {
    q: 'What does Pinsider take?',
    a: 'Nothing per trade. Pinmaker adds no fee on top of PopDEX. Pinsider earns through its referral code, and passes most of that back to you.',
  },
  {
    q: 'Can I stop at any time?',
    a: 'Yes. Stop cancels every order, closes what is open with reduce-only orders, and finishes only when PopDEX shows the account flat.',
  },
  {
    q: 'Can I try it without risking funds?',
    a: 'Yes. Paper sessions run the same engine on live PopDEX prices with simulated fills. You only sign in; nothing is approved or deposited.',
  },
];

export default async function Home(): Promise<ReactNode> {
  const fees = await feeTerms();
  const back = Math.round(fees.rate * 100);
  const perMillion = MAKER_PER_MILLION * (1 - fees.rate);

  return (
    <div className="flex flex-col gap-[22px]">
      <section className="flex flex-col gap-4 pt-8">
        <div className="pd-rise">
          <Pill>Volume on PopDEX</Pill>
        </div>
        <h1 className="pd-display pd-rise max-w-[760px] [text-wrap:balance]">
          Volume for Pop Tickets, <em>without</em> a bot fee
        </h1>
        <p className="pd-body pd-rise max-w-form">
          Pinmaker quotes maker orders for you on BTC, ETH, US500 and US100 through a key that can only trade. No Pinmaker fee: you pay
          only PopDEX&apos;s trading fees{back > 0 ? `, and get ${back}% of them back through Pinsider` : ''}.
        </p>
        <div className="pd-rise flex flex-wrap gap-3 pt-1">
          <ButtonLink href="/start">
            Start
            <ArrowRight size={14} strokeWidth={2.6} aria-hidden="true" />
          </ButtonLink>
          <ButtonLink href="/fees" variant="ghost">
            See the fees
          </ButtonLink>
        </div>
      </section>

      <div className="relative -mx-2 sm:mx-0" aria-label="Illustration of the Pinmaker cabinet" role="img">
        <PinmakerHero />
      </div>

      <StatRow
        items={[
          { label: 'Pinmaker fee', value: '$0', sub: 'on every fill' },
          { label: 'Fees per $1M', value: usdWhole(perMillion), sub: back > 0 ? 'maker, VIP 0, after cashback' : 'maker, VIP 0', tone: 'brand' },
          { label: 'Typical bot', value: usdWhole(TYPICAL_BOT_PER_MILLION), sub: 'PopDEX fee plus bot fee' },
          { label: 'Markets', value: '4', sub: 'BTC, ETH, US500, US100' },
        ]}
      />

      <HowItWorks />

      <section>
        <SectionHead pill="Safety" title="Limits you set, and a key that can only trade" lead="Everything Pinmaker can do on your account, and everything it stops on its own." />
        <div className="grid gap-[22px] md:grid-cols-2">
          {[
            { icon: KeyRound, title: 'Trade-only agent', text: 'Places and cancels orders for your account only. It cannot withdraw, transfer or touch the vault, and it expires in 30 days.' },
            { icon: OctagonX, title: 'Daily loss limit', text: 'Set it as a share of your margin. When it is reached the session cancels everything and closes its positions.' },
            { icon: Timer, title: 'Closed sessions pause', text: 'US500 and US100 stop quoting outside their trading hours and five minutes either side of a change.' },
            { icon: ShieldCheck, title: 'Verified stop', text: 'A stop finishes only when PopDEX itself shows no open orders and no position. A separate watchdog cancels everything if the engine goes quiet.' },
          ].map(({ icon: Icon, title, text }) => (
            <Card key={title}>
              <div className="relative z-[1] flex gap-4">
                <span className="pd-icon-sq flex-none" aria-hidden="true">
                  <Icon size={15} strokeWidth={2.4} />
                </span>
                <div>
                  <h3 className="pd-subtitle">{title}</h3>
                  <p className="pd-body mt-1.5">{text}</p>
                </div>
              </div>
            </Card>
          ))}
        </div>
        <div className="mt-4">
          <ButtonLink href="/safety" variant="ghost" size="sm">
            How safety works
          </ButtonLink>
        </div>
      </section>

      <Card variant="focus">
        <div className="relative z-[1]">
          <Pill variant="warning">Read this first</Pill>
          <h2 className="pd-subtitle mt-2.5">Sessions can lose money, and tickets are a draw</h2>
          <p className="pd-body mt-1.5 max-w-[760px]">
            Fees are only part of the cost. Fills often come just before the price moves against them, and in our backtests that added
            about $110 to $210 per $1M on top of fees. Pop Tickets are entries in a weekly draw, not a payout. Use a loss limit you are
            comfortable losing, and start on paper.
          </p>
        </div>
      </Card>

      <section>
        <SectionHead pill="Questions" title="Before you start" />
        <div className="flex flex-col gap-2.5">
          {FAQ.map((f) => (
            <details key={f.q} className="faq-row">
              <summary>{f.q}</summary>
              <p className="pd-body mt-2">{f.a}</p>
            </details>
          ))}
        </div>
      </section>
    </div>
  );
}
