// Small building blocks in makrtakr's look: X's pill buttons and dark surfaces, the logo's red.

'use client';

import { type ReactNode, type RefObject, useEffect, useRef, useState } from 'react';

/** True once the element has come into view (stays true): for entrance motion that plays once. */
export function useInView<T extends Element>(threshold = 0.35): [RefObject<T | null>, boolean] {
  const ref = useRef<T | null>(null);
  const [seen, setSeen] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!el || seen) return;
    if (typeof IntersectionObserver === 'undefined') return setSeen(true);
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setSeen(true);
          io.disconnect();
        }
      },
      { threshold },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [seen, threshold]);
  return [ref, seen];
}

export function Spinner() {
  return <span className="inline-block size-4 animate-spin rounded-full border-2 border-current border-r-transparent" aria-hidden />;
}

type ButtonProps = {
  children: ReactNode;
  onClick?: () => void;
  disabled?: boolean;
  loading?: boolean;
  variant?: 'primary' | 'light' | 'outline' | 'danger';
  size?: 'sm' | 'md' | 'lg';
  className?: string;
};

export function Button({ children, onClick, disabled, loading, variant = 'primary', size = 'md', className = '' }: ButtonProps) {
  const look = {
    primary: 'bg-brand text-white hover:bg-brand-bright shadow-glow',
    light: 'bg-bone text-ink hover:bg-white',
    outline: 'border border-line text-fg hover:bg-white/[0.06]',
    danger: 'border border-bad/40 text-bad hover:bg-bad/10',
  }[variant];
  const dims = { sm: 'h-8 px-3.5 text-[13px]', md: 'h-10 px-5 text-[15px]', lg: 'h-12 px-6 text-base' }[size];
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
      className={`inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-full font-bold transition disabled:cursor-not-allowed disabled:opacity-50 ${dims} ${look} ${className}`}
    >
      {loading && <Spinner />}
      {children}
    </button>
  );
}

export function LinkButton({ href, children, variant = 'outline', size = 'md' }: { href: string; children: ReactNode; variant?: 'light' | 'outline'; size?: 'sm' | 'md' | 'lg' }) {
  const look = variant === 'light' ? 'bg-bone text-ink hover:bg-white' : 'border border-line text-fg hover:bg-white/[0.06]';
  const dims = { sm: 'h-8 px-3.5 text-[13px]', md: 'h-10 px-5 text-[15px]', lg: 'h-12 px-6 text-base' }[size];
  return (
    <a href={href} target="_blank" rel="noopener noreferrer" className={`inline-flex items-center justify-center gap-2 whitespace-nowrap rounded-full font-bold transition ${dims} ${look}`}>
      {children}
    </a>
  );
}

export function Code({ children }: { children: ReactNode }) {
  return <code className="rounded-md border border-line bg-surface-2 px-1.5 py-0.5 font-mono text-[13px] text-bone">{children}</code>;
}

export function Pill({ children, tone = 'muted' }: { children: ReactNode; tone?: 'muted' | 'good' | 'brand' }) {
  const look = {
    muted: 'border-line text-muted',
    good: 'border-good/40 bg-good/10 text-good',
    brand: 'border-brand/50 bg-brand/10 text-[#ff8a8d]',
  }[tone];
  return <span className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-xs font-semibold ${look}`}>{children}</span>;
}

export function Avatar({ size = 40, className = '' }: { size?: number; className?: string }) {
  // the logo, as on @makrtakrbot
  return <img src="/brand/avatar.png" alt="makrtakr" width={size} height={size} className={`shrink-0 rounded-full ${className}`} />;
}

export function Check({ done }: { done: boolean }) {
  return (
    <span
      className={`grid size-5 shrink-0 place-items-center rounded-full border text-[11px] font-bold ${done ? 'border-good bg-good text-ink' : 'border-line text-transparent'}`}
      aria-hidden
    >
      ✓
    </span>
  );
}

export function Eyebrow({ children }: { children: ReactNode }) {
  return (
    <p className="mb-4 flex items-center gap-2.5 text-[12px] font-semibold uppercase tracking-brand text-muted">
      <span className="size-1.5 rounded-full bg-brand-glow shadow-[0_0_10px_2px_rgba(255,26,31,0.7)]" aria-hidden />
      {children}
    </p>
  );
}

export function SectionTitle({ eyebrow, title, children }: { eyebrow: string; title: string; children?: ReactNode }) {
  return (
    <div className="mb-8 max-w-2xl">
      <Eyebrow>{eyebrow}</Eyebrow>
      <h2 className="text-[26px] font-extrabold leading-tight tracking-tight text-white sm:text-[32px]">{title}</h2>
      {children && <p className="mt-3 text-muted">{children}</p>}
    </div>
  );
}
