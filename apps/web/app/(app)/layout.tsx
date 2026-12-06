import type { Metadata, Viewport } from 'next';
import { JetBrains_Mono, Manrope } from 'next/font/google';
import type { ReactNode } from 'react';
import '../globals.css';

// The app's own address: app.pinsider.bot. Its pages (/app: set up, and /app/guide: the guide)
// keep the look they have today, the Pinsider pack (violet on near-black, glass), until their
// own redesign. They are the dark half of a light site: the server renders this root dark, so
// the page is never light for a moment.

const packSans = Manrope({ subsets: ['latin'], weight: ['400', '500', '600', '700', '800'], variable: '--font-pack-sans', display: 'swap' });
const packMono = JetBrains_Mono({ subsets: ['latin'], weight: ['400', '500', '700'], variable: '--font-pack-mono', display: 'swap' });

export const metadata: Metadata = {
  metadataBase: new URL('https://app.pinsider.bot'),
  title: 'PINS app',
  description: 'Set up PINS once: your wallet, your X account and two signatures. Then trade from the timeline.',
  alternates: { canonical: 'https://app.pinsider.bot' },
};

export const viewport: Viewport = {
  themeColor: '#0b0b0d',
  colorScheme: 'dark',
};

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en" data-theme="dark" className={`${packSans.variable} ${packMono.variable}`}>
      <body className="min-h-screen antialiased">
        <div className="site-dark">
          {/* the pack's backdrop: a 48px grid and the violet ambient light, fixed to the screen */}
          <div className="pd-backdrop" aria-hidden />
          <div className="relative z-[1]">{children}</div>
        </div>
      </body>
    </html>
  );
}
