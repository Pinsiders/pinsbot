import type { Metadata } from 'next';
import { notFound } from 'next/navigation';

// Every address under the app that matches no page ends here, so its 404 (../not-found.tsx)
// comes in the app's look. The app's address sends every path there (the host rewrite in
// next.config.mjs).
export const metadata: Metadata = {
  title: 'Page not found',
  robots: { index: false, follow: true },
};

export default function Missing() {
  notFound();
}
