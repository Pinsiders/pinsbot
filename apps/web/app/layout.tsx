import type { Metadata, Viewport } from 'next';
import type { ReactNode } from 'react';
import './globals.css';

const site = process.env.BOT_SITE_URL ?? 'https://bot.pinsider.org';
const title = 'PINS: trade the tweet';
const description = 'When a big account posts and the market moves, reply under it with "@pinsbot l10b50" and PINS places it on your own PopDEX account. No app, no site, no seconds lost.';

export const metadata: Metadata = {
  metadataBase: new URL(site),
  title,
  description,
  referrer: 'no-referrer',
  openGraph: { title, description, url: site, siteName: 'PINS', type: 'website' },
  twitter: { card: 'summary_large_image', site: '@pinsbot', title, description },
};

export const viewport: Viewport = {
  themeColor: '#000000',
  colorScheme: 'dark',
};

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en">
      <body className="min-h-screen font-sans text-[15px] leading-relaxed text-fg antialiased">{children}</body>
    </html>
  );
}
