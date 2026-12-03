'use client';

/*
 * Vendored from PopDEX-Campaign/apps/creator-web/components/client/Modal.tsx (2026-11-25). See docs/DESIGN.md.
 */
import { clsx } from 'clsx';
import { X } from 'lucide-react';
import { useEffect, useId, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

import { Bokeh } from '../ui';
import { useMounted } from './use-mounted';

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

/**
 * Modal dialog: a glass card on a blurred scrim, using the pack's own surfaces.
 *
 * Portalled to document.body, because .pd-card's backdrop-filter makes any card the
 * containing block for fixed children and its overflow would clip the dialog. Focus moves
 * into the dialog on open, Tab stays inside it, and focus returns to whatever opened it on
 * close. Escape and a click on the scrim close it.
 */
export function Modal({
  open,
  onClose,
  title,
  pill,
  children,
  footer,
  bare = false,
  panelClassName,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  pill?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
  /**
   * The children are the whole dialog, a close control over them in the corner (the site's
   * messages, 2026-11-12): no title row; `title` names the dialog for assistive technology.
   */
  bare?: boolean;
  panelClassName?: string;
}): ReactNode {
  const mounted = useMounted();
  const panel = useRef<HTMLDivElement>(null);
  const titleId = useId();
  // Kept in a ref so a parent re-rendering with a new onClose does not re-run the effect
  // and steal focus back to the first control.
  const close = useRef(onClose);
  useEffect(() => {
    close.current = onClose;
  }, [onClose]);

  useEffect(() => {
    if (!open || !mounted) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const root = panel.current;
    if (!root) return;
    // The dialog itself takes focus, so its title is announced and a stray Enter does
    // not hit the close button.
    root.focus();

    const onKey = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        event.preventDefault();
        close.current();
        return;
      }
      if (event.key !== 'Tab') return;
      const items = [...root.querySelectorAll<HTMLElement>(FOCUSABLE)];
      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement;
      const notOnItem = active === root || !root.contains(active);
      if (!first || !last) {
        event.preventDefault();
      } else if (event.shiftKey && (active === first || notOnItem)) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (active === last || (notOnItem && active !== root))) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener('keydown', onKey);
    // Stop the page behind from scrolling while the dialog is up.
    const overflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    return () => {
      document.removeEventListener('keydown', onKey);
      document.body.style.overflow = overflow;
      opener?.focus();
    };
  }, [open, mounted]);

  if (!open || !mounted) return null;

  return createPortal(
    <div
      className="pd-modal"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) close.current();
      }}
    >
      <div
        ref={panel}
        className={clsx('pd-modal__panel pd-card', panelClassName)}
        role="dialog"
        aria-modal="true"
        aria-labelledby={bare ? undefined : titleId}
        aria-label={bare ? title : undefined}
        tabIndex={-1}
      >
        <Bokeh />
        {bare ? (
          <>
            <button type="button" onClick={() => close.current()} aria-label="Close" className="pd-modal__close pd-modal__close--corner">
              <X size={16} strokeWidth={2.6} aria-hidden="true" />
            </button>
            {children}
          </>
        ) : (
          <>
        {/* Not flex-wrap: a two-line title would otherwise push the close control onto
            its own row and over the text below it. */}
        <div className="flex items-start justify-between gap-4">
          <div className="min-w-0">
            {pill}
            <h2 id={titleId} className="pd-title mt-2.5">
              {title}
            </h2>
          </div>
          <button type="button" onClick={() => close.current()} aria-label="Close" className="pd-modal__close">
            <X size={16} strokeWidth={2.6} aria-hidden="true" />
          </button>
        </div>

        <div className="mt-4">{children}</div>
        {footer ? <div className="mt-5">{footer}</div> : null}
          </>
        )}
      </div>
    </div>,
    document.body,
  );
}
