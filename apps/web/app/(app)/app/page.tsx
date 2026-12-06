import type { Metadata } from 'next';

import { Setup } from '@/components/setup/Setup';

// The app's root: set up PINS. Not for search engines: it is a tool page, and each visitor
// sees their own account on it.
export const metadata: Metadata = {
  title: 'Set up PINS',
  robots: { index: false, follow: true },
  alternates: { canonical: 'https://app.pinsider.bot' },
};

export default function AppPage() {
  return <Setup />;
}
