import type { Metadata } from 'next';

import { Guide } from '@/components/guide/Guide';

export const metadata: Metadata = {
  title: 'PINS guide: commands, limit orders and market codes',
  description: 'Every PINS command with examples to copy or post: the turbo token, the long form, limit orders, market making, what a reply looks like, and every market code.',
  alternates: { canonical: 'https://app.pinsider.bot/guide' },
  openGraph: {
    title: 'PINS guide: commands, limit orders and market codes',
    description: 'Every PINS command with examples to copy or post, and every market code.',
  },
};

export default function GuidePage() {
  return <Guide />;
}
