import type { Metadata } from 'next';
import type { ReactNode } from 'react';
import './globals.css';

export const metadata: Metadata = {
  title: 'Pinmaker: trade on PopDEX from X',
  description: 'Link your X account and your PopDEX wallet once, then trade by posting on X.',
  referrer: 'no-referrer',
};

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en">
      <body className="min-h-screen font-sans text-[15px] leading-relaxed text-slate-100 antialiased">{children}</body>
    </html>
  );
}
