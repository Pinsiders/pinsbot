import type { Metadata } from 'next';
import type { ReactNode } from 'react';

import { ButtonLink, Card, Code, Pill } from '@/components/ui';

export const metadata: Metadata = { title: 'Safety' };

const STOPS: [string, string][] = [
  ['You press Stop', 'From the cabinet, at any time.'],
  ['Daily loss limit', 'The session has lost the share of its margin you set.'],
  ['Feed goes dark', 'A market stops quoting after 3 seconds without data; the session stops if it stays dark for 10 seconds while holding a position there.'],
  ['Price divergence', 'PopDEX’s mark price is more than 0.5% away from its index price.'],
  ['Position cap', 'A position grows past 1.5 times the session’s inventory limit.'],
  ['Account connection lost', 'PopDEX’s account updates stop for 5 seconds.'],
];

export default function SafetyPage(): ReactNode {
  return (
    <div className="flex flex-col gap-[22px] pt-8">
      <div>
        <Pill>Safety</Pill>
        <h1 className="pd-display mt-3 [text-wrap:balance]">
          A key that can only <em>trade</em>
        </h1>
        <p className="pd-body mt-2 max-w-form">
          Pinmaker trades through PopDEX agent keys. Here is exactly what they allow, how a session stops, and how to take access back.
        </p>
      </div>

      <div className="grid gap-[22px] md:grid-cols-2">
        <Card>
          <div className="relative z-[1]">
            <Pill>Trading agent</Pill>
            <h2 className="pd-subtitle mt-2.5">Places and cancels orders, nothing else</h2>
            <p className="pd-body mt-1.5">
              PopDEX agents cannot withdraw or transfer funds. Pinmaker&apos;s own signer is stricter than PopDEX: it signs only order
              calls and two account settings (leverage and position mode), only for your account, and refuses everything else before a signature exists.
            </p>
          </div>
        </Card>
        <Card>
          <div className="relative z-[1]">
            <Pill>Safety agent</Pill>
            <h2 className="pd-subtitle mt-2.5">A second key that only cancels</h2>
            <p className="pd-body mt-1.5">
              A separate watchdog holds it. If the trading engine stops answering for 15 seconds, the watchdog cancels every open order
              on your account with this key.
            </p>
          </div>
        </Card>
      </div>

      <Card>
        <div className="relative z-[1]">
          <h2 className="pd-subtitle">When a session stops on its own</h2>
          <div className="mt-3">
            {STOPS.map(([k, v]) => (
              <div key={k} className="pd-kv">
                <span className="text-[14px] font-semibold text-text">{k}</span>
                <span className="pd-body max-w-[560px] text-right text-[14px]">{v}</span>
              </div>
            ))}
          </div>
        </div>
      </Card>

      <Card>
        <div className="relative z-[1]">
          <h2 className="pd-subtitle">How a stop works</h2>
          <ol className="pd-steps mt-4">
            <li>
              One <Code>cancelAllOrders</Code> transaction clears every market, including orders Pinmaker does not know about.
            </li>
            <li>What is left open is closed with reduce-only market orders, capped at 1% slippage.</li>
            <li>
              Pinmaker then asks PopDEX for your open orders and positions. The session counts as stopped only when PopDEX shows none.
            </li>
            <li>If PopDEX still shows something after three tries, the session is marked for attention and you are told.</li>
          </ol>
        </div>
      </Card>

      <div className="grid gap-[22px] md:grid-cols-2">
        <Card>
          <div className="relative z-[1]">
            <h2 className="pd-subtitle">Keys at rest</h2>
            <p className="pd-body mt-1.5">
              Agent keys are created on Pinsider&apos;s servers and never sent to your browser. Each is encrypted with its own key
              (AES-256-GCM), which is itself encrypted with a master key held outside the database.
            </p>
          </div>
        </Card>
        <Card>
          <div className="relative z-[1]">
            <h2 className="pd-subtitle">A record that cannot be rewritten</h2>
            <p className="pd-body mt-1.5">
              Sign-ins, approvals, every transaction sent, every stop and its check go into an audit log where each entry seals the one
              before it. You can read your own entries in the cabinet.
            </p>
          </div>
        </Card>
      </div>

      <Card>
        <div className="relative z-[1]">
          <h2 className="pd-subtitle">Taking access back</h2>
          <ol className="pd-steps mt-4">
            <li>Stop the session in the cabinet and wait until it shows Stopped.</li>
            <li>
              Choose <span className="text-text">Revoke agents</span>. Your wallet signs one revoke per agent; each takes effect at once.
            </li>
            <li>Agents also expire on their own after 30 days.</li>
          </ol>
          <p className="pd-body mt-4">
            Withdrawals always need your own wallet, whatever happens to Pinmaker. No step here ever asks for a withdrawal permission.
          </p>
        </div>
      </Card>

      <div>
        <ButtonLink href="/start">Start</ButtonLink>
      </div>
    </div>
  );
}
