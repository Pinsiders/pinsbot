// Small building blocks in the Pinsider look (the popdex-ui pack): radius-12 buttons with one
// violet primary, radius-6 uppercase pills, glass cards, the Pinsider mark.

'use client';

import { type CSSProperties, type ReactNode, type RefObject, useEffect, useRef, useState } from 'react';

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

/** Children that rise in one after another, 70ms apart, the first time they come into view. */
export function Reveal({ children, className = '', threshold = 0.2 }: { children: ReactNode; className?: string; threshold?: number }) {
  const [ref, seen] = useInView<HTMLDivElement>(threshold);
  return (
    <div ref={ref} data-in={seen || undefined} className={`pk-reveal ${className}`}>
      {children}
    </div>
  );
}

/** The `--i` a revealed child waits on. */
export const nth = (i: number) => ({ '--i': i }) as CSSProperties;

export function Spinner() {
  return <span className="inline-block size-4 animate-spin rounded-full border-2 border-current border-r-transparent" aria-hidden />;
}

type ButtonProps = {
  children: ReactNode;
  onClick?: () => void;
  disabled?: boolean;
  loading?: boolean;
  /** `light` is the quieter second action beside a primary (the pack's ghost). */
  variant?: 'primary' | 'light' | 'outline' | 'danger';
  size?: 'sm' | 'md' | 'lg';
  className?: string;
};

const LOOK = { primary: '', light: 'pd-btn--ghost', outline: 'pd-btn--ghost', danger: 'pd-btn--danger' } as const;
const DIMS = { sm: 'pd-btn--sm', md: '', lg: 'pd-btn--lg' } as const;

export function Button({ children, onClick, disabled, loading, variant = 'primary', size = 'md', className = '' }: ButtonProps) {
  return (
    <button type="button" onClick={onClick} disabled={disabled || loading} aria-busy={loading || undefined} className={`pd-btn ${LOOK[variant]} ${DIMS[size]} ${className}`}>
      {loading && <Spinner />}
      {children}
    </button>
  );
}

export function LinkButton({
  href,
  children,
  variant = 'outline',
  size = 'md',
  external = true,
  className = '',
}: {
  href: string;
  children: ReactNode;
  variant?: 'primary' | 'light' | 'outline';
  size?: 'sm' | 'md' | 'lg';
  external?: boolean;
  className?: string;
}) {
  return (
    <a href={href} {...(external ? { target: '_blank', rel: 'noopener noreferrer' } : {})} className={`pd-btn ${LOOK[variant]} ${DIMS[size]} ${className}`}>
      {children}
    </a>
  );
}

export function Code({ children, tone = 'brand' }: { children: ReactNode; tone?: 'brand' | 'green' }) {
  return <code className={`pd-code ${tone === 'green' ? 'pd-code--green' : ''}`}>{children}</code>;
}

export function Pill({ children, tone = 'muted', live }: { children: ReactNode; tone?: 'muted' | 'good' | 'brand' | 'bad'; live?: boolean }) {
  const look = { muted: 'pd-pill--muted', good: 'pd-pill--success', brand: '', bad: 'pd-pill--error' }[tone];
  return (
    <span className={`pd-pill ${look}`}>
      {live && <span className="pd-dot" aria-hidden />}
      {children}
    </span>
  );
}

/** The Pinsider mark: four blocks, in the current colour. */
export function Mark({ className = '' }: { className?: string }) {
  return (
    <svg className={className} viewBox="118.33 19.91 787.35 984.18" aria-hidden="true" focusable="false">
      <path fill="currentColor" d="M315.16 610.42h393.67v196.84H315.16zM708.84 216.74h196.84v393.67H708.84zM315.16 19.91h393.67v196.84H315.16zM118.33 216.74h196.84v787.35H118.33z" />
    </svg>
  );
}

/** The lock-up: [mark] Pinsider /PINS. */
export function Lockup({ href = '#top' }: { href?: string }) {
  return (
    <a href={href} className="pd-brand" aria-label="Pinsider PINS, top of the page">
      <Mark className="brand-mark" />
      <span className="wordmark">Pinsider</span>
      <span className="section">/PINS</span>
    </a>
  );
}

/** The PINS account's avatar: the white mark on the brand's violet, as on X. */
export function Avatar({ size = 40, className = '' }: { size?: number; className?: string }) {
  return (
    <span
      className={`grid shrink-0 place-items-center rounded-full bg-gradient-to-br from-brand-bright to-[#3b31d9] text-white ${className}`}
      style={{ width: size, height: size }}
      role="img"
      aria-label="PINS"
    >
      <Mark className="h-[46%] w-auto" />
    </span>
  );
}

export function Check({ done }: { done: boolean }) {
  return (
    <span
      className={`grid size-5 shrink-0 place-items-center rounded-md border text-[11px] font-bold ${done ? 'border-good/60 bg-good/15 text-good-light' : 'border-line-2 text-transparent'}`}
      aria-hidden
    >
      ✓
    </span>
  );
}

/** A section's pill above its title. */
export function Eyebrow({ children }: { children: ReactNode }) {
  return (
    <p className="mb-4">
      <Pill tone="brand">{children}</Pill>
    </p>
  );
}

/** A section's head: its pill, the title (one accent word in `<em>`), a muted lead. */
export function SectionTitle({ eyebrow, title, children }: { eyebrow: string; title: ReactNode; children?: ReactNode }) {
  return (
    <div className="mb-10 max-w-2xl">
      <Eyebrow>{eyebrow}</Eyebrow>
      <h2 className="pd-title text-fg">{title}</h2>
      {children && <p className="pd-body mt-3 max-w-xl">{children}</p>}
    </div>
  );
}

/** The pack's glass card, with its five drifting corner lights. */
export function Glass({
  children,
  className = '',
  tone,
  light,
  style,
}: {
  children: ReactNode;
  className?: string;
  tone?: 'brand' | 'success';
  /** Catches a soft light under the pointer. */
  light?: boolean;
  style?: CSSProperties;
}) {
  const look = tone === 'brand' ? 'pd-card--brand' : tone === 'success' ? 'pd-card--success' : '';
  return (
    <div className={`pd-card ${look} ${light ? 'glass-light' : ''} ${className}`} style={style}>
      <span className="pd-bokeh" aria-hidden>
        <span />
        <span />
        <span />
        <span />
        <span />
      </span>
      {children}
    </div>
  );
}

/** An icon in the pack's tinted square. */
export function IconSquare({ children }: { children: ReactNode }) {
  return <span className="grid size-10 shrink-0 place-items-center rounded-[10px] border border-brand-soft/30 bg-brand-soft/[0.14] text-brand-tint">{children}</span>;
}
