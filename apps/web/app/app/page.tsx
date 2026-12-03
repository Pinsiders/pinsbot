import type { Metadata } from 'next';
import type { ReactNode } from 'react';

import { Cabinet } from '@/components/app/Cabinet';
import { WalletArea } from '@/components/app/WalletArea';

export const metadata: Metadata = { title: 'Cabinet' };

export default function CabinetPage(): ReactNode {
  return (
    <WalletArea>
      <Cabinet />
    </WalletArea>
  );
}
