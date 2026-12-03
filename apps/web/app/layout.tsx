import type { Metadata, Viewport } from 'next';
import { JetBrains_Mono, Manrope } from 'next/font/google';
import type { ReactNode } from 'react';

import { Footer } from '@/components/Footer';
import { Header } from '@/components/Header';
import { PRODUCT_LABEL } from '@/lib/brand';

// The pack first, then the vendored site layer (which overrides the pack's font variables).
import './styles/popdex-ui.css';
import './globals.css';
import './pinmaker.css';

const manrope = Manrope({
  subsets: ['latin', 'latin-ext'],
  weight: ['400', '500', '600', '700', '800'],
  display: 'swap',
  variable: '--font-manrope',
});

const jetbrainsMono = JetBrains_Mono({
  subsets: ['latin', 'latin-ext'],
  weight: ['400', '500', '600', '700'],
  display: 'swap',
  variable: '--font-jetbrains-mono',
});

export const metadata: Metadata = {
  title: { default: PRODUCT_LABEL, template: '%s | Pinsider' },
  description: 'Volume on PopDEX with no Pinmaker fee, real cost per ticket, and limits you set.',
  applicationName: 'Pinsider',
};

export const viewport: Viewport = { colorScheme: 'dark', themeColor: '#0b0b0d' };

export default function RootLayout({ children }: Readonly<{ children: ReactNode }>): ReactNode {
  return (
    <html lang="en" className={`${manrope.variable} ${jetbrainsMono.variable}`}>
      <body>
        <div className="pd-backdrop" aria-hidden="true" />
        <div className="app-shell relative z-[1] flex min-h-screen flex-col">
          <Header />
          <main className="mx-auto w-full max-w-dashboard flex-1 px-6 pb-14 pt-6">{children}</main>
          <Footer />
        </div>
      </body>
    </html>
  );
}
