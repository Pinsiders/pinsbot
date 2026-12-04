import type { Metadata, Viewport } from 'next';
import type { ReactNode } from 'react';
import './globals.css';

const site = process.env.BOT_SITE_URL ?? 'https://mt.pinsider.org';
const title = 'redart: trade the tweet';

export const metadata: Metadata = {
  metadataBase: new URL(site),
  title,
  description,
  referrer: 'no-referrer',
  openGraph: { title, description, url: site, siteName: 'redart', type: 'website' },
  twitter: { card: 'summary_large_image', site: '@redartbot', title, description },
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
