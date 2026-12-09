'use client';

// The guide, on the app: every command, what a reply looks like, limit orders, market making,
// the market codes and the questions people ask before they connect a wallet.

import { useEffect, useState } from 'react';

import { api, type SiteConfig } from '@/lib/api';

import { AppFooter, AppHeader, AppLink } from '../AppShell';
import { Commands } from '../Commands';
import { Faq } from '../Faq';

export function Guide() {
  const [cfg, setCfg] = useState<SiteConfig | null>(null);
  useEffect(() => {
    api<SiteConfig>('/config')
      .then(setCfg)
      .catch(() => setCfg(null));
  }, []);

  const bot = cfg?.bot ?? 'pinsbot';
  const min = cfg?.min_trade_usd ?? 15;
  // before the config arrives, the usual 0.005%, so the text never reflows
  const feeRate = cfg ? (cfg.fee?.rate ?? null) : '0.00005';
  const fee = feeRate ? `${Number.parseFloat((Number.parseFloat(feeRate) * 100).toFixed(4))}%` : null;

  return (
    <>
      <AppHeader>
        <AppLink path="/">Set up</AppLink>
      </AppHeader>
      <main id="top" className="mx-auto max-w-[1200px] px-5">
        <div className="grid gap-10 pb-24 pt-10 lg:grid-cols-[minmax(0,15rem)_minmax(0,1fr)]">
          <nav className="lg:sticky lg:top-24 lg:self-start" aria-label="Guide sections">
            <p className="pd-caption mb-3">Guide</p>
            <ul className="grid gap-2 text-[14px] font-semibold text-muted">
              {[
                ['#commands', 'Commands'],
                ['#replies', 'What a reply looks like'],
                ['#long-form', 'The long form'],
                ['#limits', 'Limit orders'],
                ['#making', 'Market making'],
                ['#position', 'Read by position'],
                ['#codes', 'Market codes'],
                ['#faq', 'Questions'],
              ].map(([href, label]) => (
                <li key={href}>
                  <a href={href} className="transition-colors hover:text-fg">
                    {label}
                  </a>
                </li>
              ))}
            </ul>
          </nav>
          <div className="min-w-0">
            <Commands bot={bot} min={min} codes={cfg?.codes ?? null} />
            <div className="pt-16">
              <Faq fee={fee} min={min} makerFee="0.002%" />
            </div>
          </div>
        </div>
        <p className="border-t border-line pb-16 pt-6 text-[14px] text-muted">
          Set up takes a few minutes: <AppLink path="/">connect your wallet and X</AppLink>.
        </p>
      </main>
      <AppFooter bot={bot} cfg={cfg} />
    </>
  );
}
