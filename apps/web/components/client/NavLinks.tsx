'use client';

import Link from 'next/link';
import { usePathname } from 'next/navigation';
import type { ReactNode } from 'react';

/** The header's section links, marking the current page (.pd-nav a[aria-current='page']). */
export function NavLinks({ items }: { items: readonly { href: string; label: string }[] }): ReactNode {
  const path = usePathname();
  return (
    <>
      {items.map((n) => {
        const current = n.href === '/' ? path === '/' : path === n.href || path.startsWith(`${n.href}/`);
        return (
          <Link key={n.href} href={n.href} aria-current={current ? 'page' : undefined}>
            {n.label}
          </Link>
        );
      })}
    </>
  );
}
