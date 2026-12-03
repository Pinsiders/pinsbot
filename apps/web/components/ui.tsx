/*
 * Vendored from PopDEX-Campaign/apps/creator-web/components/ui.tsx (2026-11-24) with one
 * change: the campaign-only TierPill and PostStatusPill were removed. See docs/DESIGN.md.
 */
import { clsx } from 'clsx';
import Link from 'next/link';
import type { ComponentProps, ReactNode } from 'react';

/**
 * Thin wrappers over the Pinsider-Styles primitives in styles/popdex-ui.css and the
 * campaign derivations in globals.css.
 *
 * They add no styling of their own beyond composing those classes, so the CSS stays the
 * single source of truth. None of them uses hooks or browser APIs, so they render in
 * Server Components; the interactive ones live in components/client.
 *
 * Class names stay literal strings: Tailwind drops any `@layer components` rule whose
 * class it cannot find written out in full.
 */

/** The five drifting orbs every glass card carries in its corners. */
export function Bokeh(): ReactNode {
  return (
    <div className="pd-bokeh" aria-hidden="true">
      <span />
      <span />
      <span />
      <span />
      <span />
    </div>
  );
}

const CARD_VARIANTS = {
  success: 'pd-card--success',
  error: 'pd-card--error',
  rule: 'pd-card--rule',
  focus: 'pd-card--focus',
} as const;

export function Card({
  children,
  variant,
  className,
  padding,
  bokeh = true,
}: {
  children: ReactNode;
  variant?: keyof typeof CARD_VARIANTS;
  className?: string;
  /** Overrides the pack's padding, including its narrower padding on phones. */
  padding?: string;
  /**
   * False leaves the orbs out: for a small card whose text fills it, where the orbs could
   * only drift behind that text (the pack keeps them to the corners, never under text).
   */
  bokeh?: boolean;
}): ReactNode {
  return (
    <div
      className={clsx('pd-card', variant && CARD_VARIANTS[variant], className)}
      style={padding ? { padding } : undefined}
    >
      {bokeh ? <Bokeh /> : null}
      {children}
    </div>
  );
}

const PILL_VARIANTS = {
  muted: 'pd-pill--muted',
  success: 'pd-pill--success',
  error: 'pd-pill--error',
  warning: 'pd-pill--warning',
} as const;

export type PillVariant = keyof typeof PILL_VARIANTS;

/** Green means eligible or done, pink an error or removal, amber a flag; nothing else. */
export function Pill({
  children,
  variant,
  className,
  title,
}: {
  children: ReactNode;
  variant?: PillVariant;
  className?: string;
  title?: string;
}): ReactNode {
  return (
    <span className={clsx('pd-pill', variant && PILL_VARIANTS[variant], className)} title={title}>
      {children}
    </span>
  );
}

export function Code({ children, green }: { children: ReactNode; green?: boolean }): ReactNode {
  return <span className={clsx('pd-code', green && 'pd-code--green')}>{children}</span>;
}

export function Caption({ children, className }: { children: ReactNode; className?: string }): ReactNode {
  return <span className={clsx('pd-caption', className)}>{children}</span>;
}

interface ButtonLook {
  variant?: 'ghost';
  size?: 'sm';
  /** Full width, label centred. */
  block?: boolean;
  className?: string;
}

/**
 * The pack's .pd-btn is inline-flex with no justify-content, so a stretched button pushes
 * its label to the left edge. justify-center fixes that at every width.
 */
function buttonClass({ variant, size, block, className }: ButtonLook): string {
  return clsx(
    'pd-btn justify-center',
    variant === 'ghost' && 'pd-btn--ghost',
    size === 'sm' && 'pd-btn--sm',
    block && 'w-full',
    className,
  );
}

/**
 * Icons go after the label: lucide at 14px with strokeWidth 2.6, per the pack.
 * An onClick only works from a client component, since functions cannot cross from the
 * server.
 */
export function Button({
  children,
  variant,
  size,
  block,
  className,
  type = 'button',
  ...rest
}: ButtonLook & Omit<ComponentProps<'button'>, 'className'>): ReactNode {
  return (
    <button type={type} className={buttonClass({ variant, size, block, className })} {...rest}>
      {children}
    </button>
  );
}

/** A link that looks like a button: next/link inside the app, a new tab outside it. */
export function ButtonLink({
  children,
  href,
  external,
  variant,
  size,
  block,
  className,
}: ButtonLook & { children: ReactNode; href: string; external?: boolean }): ReactNode {
  const look = buttonClass({ variant, size, block, className });
  if (external) {
    return (
      <a className={look} href={href} target="_blank" rel="noreferrer">
        {children}
      </a>
    );
  }
  return (
    <Link className={look} href={href}>
      {children}
    </Link>
  );
}

/** Validation line: the pack's .pd-error with its 14px circle-alert at stroke 2.4. */
export function FieldError({ children, id }: { children: ReactNode; id?: string }): ReactNode {
  return (
    <div className="pd-error" role="alert" id={id}>
      <svg
        width="14"
        height="14"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="2.4"
        strokeLinecap="round"
        aria-hidden="true"
      >
        <path d="M12 8v5M12 16.5v.5" />
        <circle cx="12" cy="12" r="9" />
      </svg>
      {children}
    </div>
  );
}

export interface StatItem {
  label: string;
  value: ReactNode;
  sub?: ReactNode;
  tone?: 'brand' | 'green';
}

/**
 * Several figures in one glass card, separated by hairlines. Values at the pack's 24px
 * stat size and sub-lines at its 12px.
 */
export function StatRow({ items }: { items: StatItem[] }): ReactNode {
  return (
    <Card padding="0">
      <div className="pd-statrow">
        {items.map((item) => (
          <div key={item.label}>
            <Caption>{item.label}</Caption>
            <div
              className={clsx(
                'pd-stat mt-1.5 truncate',
                item.tone === 'brand' && 'text-brand-tint',
                item.tone === 'green' && 'text-success',
              )}
            >
              {item.value}
            </div>
            {item.sub ? <div className="mt-1.5 text-[12px] text-dim">{item.sub}</div> : null}
          </div>
        ))}
      </div>
    </Card>
  );
}

/** Hairline progress bar. Purple by default, green for a completed goal. */
export function Progress({
  value,
  green,
  shimmer,
  label,
}: {
  /** 0 to 1. */
  value: number;
  green?: boolean;
  shimmer?: boolean;
  label?: string;
}): ReactNode {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(value) ? value : 0));
  return (
    <div
      className="pd-track"
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(clamped * 100)}
      aria-label={label}
    >
      <div
        className={clsx('pd-fill', green && 'pd-fill--green', shimmer && 'pd-fill--shimmer')}
        style={{ width: `${clamped * 100}%` }}
      />
    </div>
  );
}

/** Section heading: pill, title, optional lead paragraph and actions on the right. */
export function SectionHead({
  pill,
  pillClassName,
  title,
  lead,
  actions,
  as: Heading = 'h2',
}: {
  pill?: ReactNode;
  /** A look of its own for the pill, as an experiment's yellow "New" (app/statistics). */
  pillClassName?: string;
  title: ReactNode;
  lead?: ReactNode;
  actions?: ReactNode;
  /** h1 when this heads the page. */
  as?: 'h1' | 'h2';
}): ReactNode {
  return (
    <div className="mb-4 flex flex-wrap items-end justify-between gap-4">
      <div>
        {pill ? <Pill className={pillClassName}>{pill}</Pill> : null}
        <Heading className="pd-subtitle mt-2.5">{title}</Heading>
        {lead ? <p className="pd-body mt-1.5 max-w-[640px]">{lead}</p> : null}
      </div>
      {actions}
    </div>
  );
}

/** Quiet placeholder while a request is in flight. Never a spinner over content. */
export function Loading({ label = 'Loading' }: { label?: string }): ReactNode {
  return (
    <div className="py-10 text-center" role="status">
      <Caption>{label}</Caption>
    </div>
  );
}

/** Says what is missing and what will fill it. */
export function EmptyState({
  title,
  detail,
  action,
}: {
  title: string;
  detail?: ReactNode;
  action?: ReactNode;
}): ReactNode {
  return (
    <div className="py-10 text-center">
      <div className="pd-body font-semibold text-text">{title}</div>
      {detail ? <p className="pd-body mx-auto mt-1.5 max-w-[420px]">{detail}</p> : null}
      {action ? <div className="mt-4 flex justify-center">{action}</div> : null}
    </div>
  );
}

export function ErrorState({
  title = 'Could not load this data',
  message,
  action,
}: {
  title?: string;
  message: ReactNode;
  /** A retry control; from a client component this can be a Button with onClick. */
  action?: ReactNode;
}): ReactNode {
  return (
    <Card variant="error">
      <Pill variant="error">Error</Pill>
      <h3 className="pd-subtitle mt-2.5">{title}</h3>
      <p className="pd-body mt-1.5">{message}</p>
      {action ? <div className="mt-4">{action}</div> : null}
    </Card>
  );
}

/**
 * What a statically generated page shows when its data could not be read at build time.
 * The page is regenerated on the next revalidation, so this says it will fill in.
 */
export function UpdatingState({
  title = 'These figures are being refreshed',
  detail = 'They appear here after the next update. Check back in a few minutes.',
  as: Heading = 'h3',
}: {
  title?: string;
  detail?: ReactNode;
  /** h2 where it stands in for a whole section, directly under the page's h1. */
  as?: 'h2' | 'h3';
}): ReactNode {
  return (
    <Card>
      <Pill variant="muted">Updating</Pill>
      <Heading className="pd-subtitle mt-2.5">{title}</Heading>
      <p className="pd-body mt-1.5">{detail}</p>
    </Card>
  );
}
