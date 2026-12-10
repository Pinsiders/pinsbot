// Short answers to what people ask before they connect a wallet.

import type { ReactNode } from 'react';

import { Code, SectionTitle } from './ui';

function Item({ q, children }: { q: string; children: ReactNode }) {
  return (
    <details className="group rounded-2xl border border-white/[0.08] bg-[rgba(20,21,26,0.5)] backdrop-blur-xl transition-colors open:border-brand-soft/35 open:bg-[rgba(20,21,26,0.72)]">
      <summary className="flex cursor-pointer list-none items-center justify-between gap-4 p-4 font-semibold text-fg sm:p-5 [&::-webkit-details-marker]:hidden">
        {q}
        <span className="grid size-6 shrink-0 place-items-center rounded-[7px] border border-line-2 text-muted transition duration-300 ease-pd group-open:rotate-45 group-open:border-brand-soft/50 group-open:text-brand-tint" aria-hidden>
          +
        </span>
      </summary>
      <div className="space-y-2 px-4 pb-5 text-[15px] text-muted sm:px-5">{children}</div>
    </details>
  );
}

export function Faq({ fee, min, makerFee }: { fee: string | null; min: number; makerFee?: string | null }) {
  return (
    <section id="faq" className="scroll-mt-24">
      <SectionTitle eyebrow="Questions" title={<>Before you <em>connect</em></>} />
      <div className="grid gap-3">
        <Item q="What does it cost?">
          {fee ? (
            <>
              <p>
                One fee: {fee} of each trade&apos;s size, added by PopDEX at the fill. On a ${min} trade that is about ${(Number.parseFloat(fee) / 100 * min).toFixed(3)}. Nothing else:
                no subscription, no referral.
              </p>
              {makerFee && <p>Market making is charged {makerFee} a fill instead.</p>}
            </>
          ) : (
            <p>PINS charges no fee on this server.</p>
          )}
        </Item>
        <Item q="Can PINS take my funds?">
          <p>
            No. Your wallet approves an access key that can only place and cancel orders and set leverage on your own PopDEX account. Withdrawals and transfers need your
            wallet&apos;s own signature, which PINS never has.
          </p>
          <p>The access expires on its own, and you can remove it here at any time.</p>
        </Item>
        <Item q="Which markets?">
          <p>
            Every market PopDEX lists: crypto, stocks, indices and commodities. The best-known have a short code (<Code>b</Code> for BTC, <Code>na</Code> for NVDA); every
            other one trades by its symbol (<Code>lsui50</Code>). A market PopDEX adds works the moment it lists it.
          </p>
        </Item>
        <Item q="Is there a limit on size or leverage?">
          <p>
            PINS sets none: each market&apos;s own maximum on PopDEX applies. Without a leverage in the post, a size up to your available balance opens at 1x. A bigger one
            opens at the largest whole multiple of your balance (<Code>$1,900</Code> on <Code>$200</Code> is 9x), and the size is cut to what that opens, with room for fees.
          </p>
        </Item>
        <Item q="Can I trade without writing a size?">
          <p>
            Yes: no size means your whole available balance. <Code>lb</Code> puts all of it into BTC at 1x, <Code>l10b</Code> at 10x. A number with <Code>p</Code> is a share
            of it: <Code>l10b50p</Code> is half your balance at 10x (in the long form, <Code>long btc 50% 10x</Code>). Without a size, a post must be only the command:
            &quot;gonna long btc tonight&quot; is never a trade, and &quot;should I close btc?&quot; closes nothing.
          </p>
        </Item>
        <Item q="Can I place a limit order?">
          <p>
            Yes, in the long form: <Code>long btc 500$ limit 44k</Code> waits for the price, and <Code>close btc limit 48k</Code> takes profit on a long. <Code>cancel btc</Code>
            cancels every open order you have there. Write <Code>limit</Code> and the price, never <Code>@44000</Code>: on X that is a mention, and the post is refused.
          </p>
          <p>An order through the price fills at once. One that rests gets a second reply when it fills or ends, and is followed for 7 days.</p>
        </Item>
        <Item q="What does make start do?">
          <p>
            It places small orders on both sides of five markets (BTC, ETH, gold, the S&amp;P 500 and the Nasdaq 100) at 10x, again and again, on your own account: $25 each to start, or
            what your balance carries when that is less; then each side is sized by how its fills go, up to $200, down to the market's minimum. It takes nothing after it. <Code>make stop</Code> ends it and closes what it holds.
          </p>
          <p>It never stops on its own: only make stop ends it, or a balance that can no longer carry one quote. Over time the balance may be spent on fees and small losses.</p>
        </Item>
        <Item q="Cross or isolated margin?">
          <p>
            Cross: PopDEX does not offer isolated margin yet, so your whole available balance backs your positions. Keep on PopDEX only what you mean to trade with.
          </p>
        </Item>
        <Item q="Why was my account blocked?">
          <p>
            Two commands PINS could not read, such as an unknown code (<Code>lzzz50</Code>) or a leverage of 0 (<Code>l0b50</Code>), block an account: each one is read and
            paid for and leads nowhere. Ordinary words never count. The set-up page lists the two posts; to be unblocked, send a direct message to <Code>@pinsiderorg</Code> on X.
          </p>
        </Item>
        <Item q="Why did the bot not reply to my post?">
          <p>
            It answers only trades from accounts set up here: an action and a market, mentioning the bot. A turbo token inside a sentence, a token PINS cannot read,
            reposts, quote posts, edited posts and anything older than 10 minutes are skipped without a reply.
          </p>
        </Item>
        <Item q="Is the size my margin?">
          <p>
            No, it is the whole position. <Code>l10b20</Code> opens a $20 position with $2 of margin.
          </p>
        </Item>
      </div>
    </section>
  );
}
