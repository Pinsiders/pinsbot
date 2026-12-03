import type { Metadata } from 'next';
import type { ReactNode } from 'react';

import { WalletArea } from '@/components/app/WalletArea';
import { StartWizard } from '@/components/start/StartWizard';

export const metadata: Metadata = { title: 'Start' };

export default function StartPage(): ReactNode {
  return (
    <WalletArea>
      <StartWizard />
    </WalletArea>
  );
}
