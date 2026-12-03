import type { ReactNode } from 'react';

import { Pill, StatRow } from '@/components/ui';

/** Milestone 1 placeholder: proves the pack, fonts and lock-up render. The real landing is milestone 5. */
export default function Home(): ReactNode {
  return (
    <section className="flex flex-col gap-[22px]">
      <div className="flex flex-col gap-4 pt-8">
        <div>
          <Pill>Volume on PopDEX</Pill>
        </div>
        <h1 className="pd-display">
          Trade for tickets, <em>not fees</em>
        </h1>
        <p className="pd-body max-w-form">
          Pinmaker quotes for you on BTC, ETH, US500 and US100. No Pinmaker fee: you pay only PopDEX's
          trading fees, and get 24% of them back through Pinsider.
        </p>
      </div>
      <StatRow
        items={[
            { label: 'Pinmaker fee', value: '$0' },
            { label: 'Fees per $1M', value: '$76', sub: 'maker, VIP 0, after cashback' },
            { label: 'Typical bot', value: '$110', sub: 'PopDEX fee plus bot fee' },
            { label: 'Markets', value: '4' },
          ]}
      />
    </section>
  );
}
