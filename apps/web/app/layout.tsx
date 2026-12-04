import type { Metadata, Viewport } from 'next';
import { JetBrains_Mono, Manrope } from 'next/font/google';
import type { ReactNode } from 'react';
import './globals.css';

// The Pinsider pack's two families, self-hosted by Next: Manrope for words, JetBrains Mono for
// figures and commands. The variables sit on <html> so everything inherits them.
const sans = Manrope({ subsets: ['latin'], weight: ['400', '500', '600', '700', '800'], variable: '--font-sans', display: 'swap' });
const mono = JetBrains_Mono({ subsets: ['latin'], weight: ['400', '500', '700'], variable: '--font-mono', display: 'swap' });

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
  themeColor: '#0b0b0d',
  colorScheme: 'dark',
};

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en" className={`${sans.variable} ${mono.variable}`}>
      <body className="min-h-screen font-sans text-[15px] leading-relaxed text-fg antialiased">
        {/* the pack's backdrop: a 48px grid and the violet ambient light, fixed to the screen */}
        <div className="pd-backdrop" aria-hidden />
        <div className="relative z-[1]">{children}</div>
      </body>
    </html>
  );
}
