import Link from 'next/link';
import type { ReactNode } from 'react';

import { PRODUCT_LABEL, SECTION_LABEL } from '@/lib/brand';

import { Pill } from './ui';

/**
 * The pack's header, as on the campaign site: Pinsider's mark and wordmark with the
 * brand-soft section label, then the section nav. No background and no divider.
 */
function BrandMark(): ReactNode {
  return (
    <svg className="brand-mark" viewBox="118.33 19.91 787.35 984.18" aria-hidden="true" focusable="false">
      <path
        fill="currentColor"
        d="M315.16 610.42h393.67v196.84H315.16zM708.84 216.74h196.84v393.67H708.84zM315.16 19.91h393.67v196.84H315.16zM118.33 216.74h196.84v787.35H118.33z"
      />
    </svg>
  );
}

const NAV = [
  { href: '/', label: 'Overview' },
  { href: '/fees', label: 'Fees' },
  { href: '/safety', label: 'Safety' },
  { href: '/app', label: 'Cabinet' },
] as const;

export function Header(): ReactNode {
  return (
    <header className="pd-header flex-wrap gap-4">
      <div className="pd-brand-row">
        <Link href="/" className="pd-brand no-underline" aria-label={`${PRODUCT_LABEL}, home`}>
          <BrandMark />
          <span className="wordmark">Pinsider</span>
          <span className="section">{SECTION_LABEL}</span>
        </Link>
      </div>
      <nav className="pd-nav" aria-label="Sections">
        {NAV.map((n) => (
          <Link key={n.href} href={n.href}>
            {n.label}
          </Link>
        ))}
      </nav>
      <div className="pd-counter">
        <Pill variant="muted">Testnet preview</Pill>
      </div>
    </header>
  );
}
