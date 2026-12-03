import type { Metadata } from 'next';
import type { ReactNode } from 'react';

import { ButtonLink, Card, Code, Pill, SectionHead, StatRow } from '@/components/ui';
import { percent, usdWhole } from '@/lib/format';
import { FALLBACK_FEES, feeTerms } from '@/lib/server/api';

export const metadata: Metadata = { title: 'Fees' };
export const revalidate = 60;

/** PopDEX VIP tiers (maker, taker), verified 2026-11-23; crates/core/src/fees.rs. */
const VIP: [string, string, number, number][] = [
  ['0', '$0', 1.0, 3.2],
  ['1', '$3M', 0.8, 3.0],
  ['2', '$15M', 0.4, 2.8],
  ['3', '$50M', 0, 2.4],
  ['4', '$100M', 0, 2.2],
  ['5', '$500M', 0, 2.0],
  ['6', '$2B', -0.1, 1.8],
];

/** Phase 2 backtest: cost beyond fees, per $1M (config/estimate.toml, 1.1 to 2.1 bps). */
const EXECUTION_PER_MILLION: [number, number] = [110, 210];

export default async function FeesPage(): Promise<ReactNode> {
  const f = await feeTerms();
  const maker = FALLBACK_FEES.makerFeeBps * 100; // $ per $1M
  const afterMegaPop = 1 - FALLBACK_FEES.megapopShare;
  const rebate = FALLBACK_FEES.rebateRate * afterMegaPop; // share of the fee that reaches Pinsider
  const share = f.plannedRate / rebate; // referee share the plan assumes
  const youPay = maker * (1 - f.rate);
  const liveDiffers = f.liveRate !== null && Math.abs(f.liveRate - f.plannedRate) > 1e-9;

  return (
    <div className="flex flex-col gap-[22px] pt-8">
      <div>
        <Pill>Fees</Pill>
        <h1 className="pd-display mt-3 [text-wrap:balance]">
          No Pinmaker <em>fee</em>. You pay only PopDEX&apos;s trading fees.
        </h1>
        <p className="pd-body mt-2 max-w-form">
          Pinsider earns through its referral code {f.code} and passes most of it back to you. Here is every step, at VIP 0, per $1M of maker volume.
        </p>
      </div>

      {liveDiffers ? (
        <Card bokeh={false}>
          <Pill variant="warning">Not live yet</Pill>
          <p className="pd-body mt-2.5">
            PopDEX currently shows {percent(f.liveRate ?? 0)} back for {f.code}. The plan below is {percent(f.plannedRate)}, which starts
            once the code&apos;s terms are updated on PopDEX. Until then the figures you get use {percent(f.liveRate ?? 0)}.
          </p>
        </Card>
      ) : null}

      <StatRow
        items={[
          { label: 'PopDEX maker fee', value: usdWhole(maker), sub: '1.0 bps at VIP 0' },
          { label: 'Back to you', value: usdWhole(maker * f.rate), sub: `${percent(f.rate)} of fees`, tone: 'green' },
          { label: 'You pay', value: usdWhole(youPay), sub: 'per $1M, maker', tone: 'brand' },
          { label: 'Pinmaker fee', value: '$0', sub: 'on every fill' },
        ]}
      />

      <Card>
        <div className="relative z-[1]">
          <h2 className="pd-subtitle">Where the cashback comes from</h2>
          <ol className="pd-steps mt-4">
            <li>
              PopDEX charges a maker fee of <Code>1.0 bps</Code> at VIP 0, which is {usdWhole(maker)} per $1M.
            </li>
            <li>
              MegaPop takes {percent(FALLBACK_FEES.megapopShare)} of net fees for the weekly prize pool. {percent(afterMegaPop)} is left.
            </li>
            <li>
              {f.code}&apos;s referral rebate is {percent(FALLBACK_FEES.rebateRate)} of what is left: {percent(rebate)} of the fee.
            </li>
            <li>
              Pinsider passes {percent(share)} of that rebate back to you: <Code green>{percent(f.plannedRate)}</Code> of every fee you pay.
            </li>
          </ol>
          <p className="pd-body mt-4">
            Taker fills (the exits when a session stops) cost 3.2 bps at VIP 0 and get the same share back. The cashback works for
            accounts that joined PopDEX through Pinsider&apos;s referral code; an account already linked to another code keeps that one.
          </p>
        </div>
      </Card>

      <Card>
        <div className="relative z-[1]">
          <h2 className="pd-subtitle">Compared with a typical PopDEX volume bot</h2>
          <div className="pm-scroll mt-4">
            <table className="pm-table">
              <thead>
                <tr>
                  <th>Per $1M, maker, VIP 0</th>
                  <th className="num">PopDEX fee</th>
                  <th className="num">Bot fee</th>
                  <th className="num">Cashback</th>
                  <th className="num">Total</th>
                </tr>
              </thead>
              <tbody>
                <tr>
                  <td>Typical bot</td>
                  <td className="num">$80</td>
                  <td className="num">$30</td>
                  <td className="num">$0</td>
                  <td className="num">$110</td>
                </tr>
                <tr>
                  <td className="font-semibold">Pinmaker</td>
                  <td className="num">{usdWhole(maker)}</td>
                  <td className="num">$0</td>
                  <td className={f.rate > 0 ? 'num pos' : 'num'}>{f.rate > 0 ? `-${usdWhole(maker * f.rate)}` : '$0'}</td>
                  <td className="num font-bold text-brand-tint">{usdWhole(youPay)}</td>
                </tr>
              </tbody>
            </table>
          </div>
          <p className="pd-body mt-4 text-[13px]">
            The typical bot: PopDEX&apos;s maker fee after a 20% referral discount, plus a 0.003% fee per fill.
          </p>
        </div>
      </Card>

      <Card variant="focus">
        <div className="relative z-[1]">
          <Pill variant="warning">The full cost</Pill>
          <h2 className="pd-subtitle mt-2.5">Fees are not the whole cost of volume</h2>
          <p className="pd-body mt-1.5 max-w-[760px]">
            A maker order is often filled just before the price moves against it. In our backtests on recorded PopDEX data that added
            about {usdWhole(EXECUTION_PER_MILLION[0])} to {usdWhole(EXECUTION_PER_MILLION[1])} per $1M on top of fees, so the full cost
            was about {usdWhole(youPay + EXECUTION_PER_MILLION[0])} to {usdWhole(youPay + EXECUTION_PER_MILLION[1])} per $1M. The sample
            was small. Every bot pays this; Pinmaker shows it to you, from your own fills, as it happens.
          </p>
        </div>
      </Card>

      <section>
        <SectionHead pill="VIP" title="PopDEX fee tiers" lead="Your 14-day volume sets the tier. Pinmaker reads yours from PopDEX." />
        <Card padding="20px 24px">
          <div className="pm-scroll relative z-[1]">
            <table className="pm-table">
              <thead>
                <tr>
                  <th>VIP</th>
                  <th className="num">14-day volume</th>
                  <th className="num">Maker</th>
                  <th className="num">Taker</th>
                  <th className="num">Maker per $1M after cashback</th>
                </tr>
              </thead>
              <tbody>
                {VIP.map(([lvl, vol, mk, tk]) => (
                  <tr key={lvl}>
                    <td className="pd-mono">{lvl}</td>
                    <td className="num">{vol}</td>
                    <td className="num">{mk.toFixed(1)} bps</td>
                    <td className="num">{tk.toFixed(1)} bps</td>
                    <td className="num">{usdWhole(mk * 100 * (mk > 0 ? 1 - f.rate : 1))}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Card>
      </section>

      <div>
        <ButtonLink href="/start">Start</ButtonLink>
      </div>
    </div>
  );
}
