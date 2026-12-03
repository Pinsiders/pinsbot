import { ArrowUpRight } from 'lucide-react';
import Link from 'next/link';
import type { ReactNode } from 'react';

import { PRODUCT_LABEL } from '@/lib/brand';

import { Caption } from './ui';

/** The pack's footer: an uppercase caption on the left, dim caption links on the right. */
export function Footer(): ReactNode {
  return (
    <footer className="pd-footer">
      <Caption>{PRODUCT_LABEL}</Caption>
      <nav className="flex flex-wrap items-center gap-4" aria-label="Footer">
        <a className="pd-caption pd-footer-link" href="https://app.popdex.xyz" target="_blank" rel="noreferrer">
          PopDEX app
          <ArrowUpRight size={10} strokeWidth={2.6} aria-hidden="true" />
        </a>
        <Link className="pd-caption pd-footer-link" href="/safety">
          Safety
        </Link>
        <a className="pd-caption pd-footer-link" href="https://x.com/pinsiderorg" target="_blank" rel="noreferrer">
          Pinsider on X
          <ArrowUpRight size={10} strokeWidth={2.6} aria-hidden="true" />
        </a>
      </nav>
    </footer>
  );
}
