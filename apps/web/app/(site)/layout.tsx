import type { Metadata, Viewport } from 'next';
import { Bricolage_Grotesque, IBM_Plex_Mono } from 'next/font/google';
import type { ReactNode } from 'react';
import '../globals.css';

// The landing's own address: pinsider.bot (and bot.pinsider.org). Its two families are
// self-hosted by Next: Bricolage Grotesque for words (its optical size axis keeps the headlines
// sharp) and IBM Plex Mono for commands and figures. The app has its own root layout, with the
// look it has today ((app)/layout.tsx).

const sans = Bricolage_Grotesque({ subsets: ['latin'], axes: ['opsz'], variable: '--font-sans', display: 'swap' });
const mono = IBM_Plex_Mono({ subsets: ['latin'], weight: ['400', '500', '600'], variable: '--font-mono', display: 'swap' });

const site = process.env.BOT_SITE_URL ?? 'https://pinsider.bot';
const title = 'PINS: the reply is the trade';
const description = 'Reply under any post on X with "@pinsbot l10b50" and PINS places the trade on your own PopDEX account, then answers with the fill. About five seconds. No app to open.';

export const metadata: Metadata = {
  metadataBase: new URL(site),
  title,
  description,
  referrer: 'no-referrer',
  alternates: { canonical: '/' },
  openGraph: { title, description, url: '/', siteName: 'PINS', type: 'website' },
  twitter: { card: 'summary_large_image', site: '@pinsbot', title, description },
};

export const viewport: Viewport = {
  themeColor: '#ffffff',
  colorScheme: 'light',
};

export default function RootLayout({ children }: { children: ReactNode }) {
  // data-site: the landing's stylesheet sets its scale from the root (landing.css, "the scale")
  return (
    <html lang="en" data-site="landing" className={`${sans.variable} ${mono.variable}`}>
      <body className="min-h-screen font-sans antialiased">{children}</body>
    </html>
  );
}
