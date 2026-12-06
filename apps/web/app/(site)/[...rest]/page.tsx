import type { Metadata } from 'next';
import { notFound } from 'next/navigation';

// Every address that matches no page ends here, so its 404 (../not-found.tsx) comes in this
// root's look. Next delivers a 404's frame and content as data and draws them in the browser,
// so the first HTML is an empty shell. Dynamic routes come after the /api rewrite in
// next.config.mjs, so the API is never caught.
export const metadata: Metadata = {
  title: 'Page not found',
  robots: { index: false, follow: true },
};

export default function Missing() {
  notFound();
}
