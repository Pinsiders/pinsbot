'use client';

// The frame of the app's pages (set up, and the guide): a header with the mark, a link between
// its two pages and whatever the page puts at the end (the network, the wallet), and a footer
// with what is live. In the look the app has today.

import type { ReactNode } from 'react';

import { useAppPrefix } from '@/lib/app-host';
import type { SiteConfig } from '@/lib/api';
import { SITE_URL } from '@/lib/site';
import { WEB, liveApp } from '@/lib/version';

import { Lockup } from './ui';

export function AppHeader({ children, end }: { children?: ReactNode; end?: ReactNode }) {
  const prefix = useAppPrefix();
  return (
    <header className="sticky top-0 z-30 bg-ink/55 backdrop-blur-xl">
      <div className="mx-auto flex h-16 max-w-[1200px] items-center justify-between gap-3 px-5">
        <Lockup href={SITE_URL} />
        {children && (
          <nav className="hidden items-center gap-7 whitespace-nowrap text-[14px] font-semibold text-muted lg:flex" aria-label="Pages">
            {children}
          </nav>
        )}
        <div className="flex items-center gap-2">{end}</div>
      </div>
    </header>
  );
}

/** A link between the app's pages: `/guide` on its own address, `/app/guide` elsewhere. */
export function AppLink({ path, children }: { path: '/' | '/guide'; children: ReactNode }) {
  const prefix = useAppPrefix();
  return (
    <a href={`${prefix}${path}`} className="transition-colors hover:text-fg">
      {children}
    </a>
  );
}

export function AppFooter({ bot, cfg }: { bot: string; cfg: SiteConfig | null }) {
  return (
    <footer>
      <div className="mx-auto flex max-w-[1200px] flex-col gap-6 px-5 py-10 sm:flex-row sm:items-center sm:justify-between">
        <div className="grid gap-2">
          <Lockup href={SITE_URL} />
          <p className="max-w-md text-[13px] text-dim">Trade the tweet on PopDEX. Official X API only; access keys stored encrypted, for your own account only.</p>
          <p className="font-mono text-[11px] text-dim" data-web-version={WEB.version} title={`commit ${WEB.commit}${cfg?.version ? ` / ${cfg.version.commit}` : ''}`}>
            PINS {liveApp(WEB.app, cfg?.version?.app)} · web {WEB.version}
            {cfg?.version ? ` · server ${cfg.version.server}` : ''}
          </p>
        </div>
        <nav className="flex flex-wrap gap-x-6 gap-y-2 text-[13px] font-semibold text-dim" aria-label="Footer">
          <a href={SITE_URL} className="transition-colors hover:text-fg">
            About PINS
          </a>
          <a href={`https://x.com/${bot}`} target="_blank" rel="noopener noreferrer" className="transition-colors hover:text-fg">
            @{bot} on X
          </a>
        </nav>
      </div>
    </footer>
  );
}
