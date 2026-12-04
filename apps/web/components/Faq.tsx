// Short answers to what people ask before they connect a wallet.

import type { ReactNode } from 'react';

import { Code, SectionTitle } from './ui';

function Item({ q, children }: { q: string; children: ReactNode }) {
  return (
    <details className="group rounded-2xl border border-line bg-surface open:bg-surface-2">
      <summary className="flex cursor-pointer list-none items-center justify-between gap-4 p-4 font-semibold text-fg sm:p-5 [&::-webkit-details-marker]:hidden">
        {q}
        <span className="grid size-6 shrink-0 place-items-center rounded-full border border-line text-muted transition group-open:rotate-45" aria-hidden>
          +
        </span>
      </summary>
      <div className="space-y-2 px-4 pb-5 text-[15px] text-muted sm:px-5">{children}</div>
    </details>
  );
}

  return (
    <section id="faq" className="scroll-mt-24">
      <SectionTitle eyebrow="Questions" title="Before you connect." />
      <div className="grid gap-3">
        <Item q="What does it cost?">
          {fee ? (
            <p>
              One fee: {fee} of each trade&apos;s size, added by the exchange at the fill. On a ${min} trade that is about ${(Number.parseFloat(fee) / 100 * min).toFixed(3)}. Nothing else:
              no subscription, no referral.
            </p>
          ) : (
            <p>makrtakr charges no fee on this server.</p>
          )}
        </Item>
        <Item q="Can makrtakr take my funds?">
          <p>
            No. Your wallet approves an access key that can only place and cancel orders and set leverage on your own account. Withdrawals and transfers need your
            wallet&apos;s own signature, which makrtakr never has.
          </p>
          <p>The access expires on its own, and you can remove it here at any time.</p>
        </Item>
        <Item q="Which exchanges and markets?">
            <p>
            </p>
          ) : (
            <p>PopDEX, for BTC, ETH, US500 and US100.</p>
          )}
        </Item>
        <Item q="Why did the bot not reply to my post?">
          <p>
            It answers only complete trades from accounts set up here: an action, a market and a size, mentioning the bot. A post with no size, one naming two
            exchanges, and anything older than 10 minutes are skipped without a reply.
          </p>
        </Item>
        <Item q="Is the size my margin?">
          <p>
            No, it is the whole position. <Code>20$ 10x</Code> opens a $20 position with $2 of margin.
          </p>
        </Item>
      </div>
    </section>
  );
}
