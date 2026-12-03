'use client';

/*
 * Vendored from PopDEX-Campaign/apps/creator-web/components/client/Segmented.tsx (2026-11-25). See docs/DESIGN.md.
 */
import { clsx } from 'clsx';
import { useRef, type KeyboardEvent, type ReactNode } from 'react';

export interface SegmentOption {
  id: string;
  label: string;
  /** Mono figure under the label; leave empty for a plain tab. */
  value?: string;
}

/**
 * The pack's segmented switch as a tab list. Arrow keys move between options, as a tab
 * list should, and only the active option is in the tab order.
 *
 * Its options share one row. With `wrap`, for more options than a phone's width holds,
 * they wrap onto further rows instead (.pd-seg--wrap), so every option stays in sight;
 * a switch that scrolled sideways would hide the ones past the edge with nothing to show
 * they are there.
 */
export function Segmented({
  options,
  active,
  onChange,
  label,
  wrap = false,
  className,
}: {
  options: readonly SegmentOption[];
  active: string;
  onChange: (id: string) => void;
  /** Accessible name of the tab list. */
  label: string;
  /** Wrap the options onto further rows when one row cannot hold them. */
  wrap?: boolean;
  className?: string;
}): ReactNode {
  const buttons = useRef<Array<HTMLButtonElement | null>>([]);

  const onKeyDown = (event: KeyboardEvent, index: number): void => {
    const step = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0;
    if (step === 0) return;
    event.preventDefault();
    const next = (index + step + options.length) % options.length;
    const option = options[next];
    if (!option) return;
    onChange(option.id);
    buttons.current[next]?.focus();
  };

  return (
    <div
      className={clsx('pd-seg', wrap && 'pd-seg--wrap', className)}
      style={wrap ? undefined : { gridTemplateColumns: `repeat(${options.length}, 1fr)` }}
      role="tablist"
      aria-label={label}
    >
      {options.map((option, index) => {
        const selected = option.id === active;
        return (
          <button
            key={option.id}
            ref={(element) => {
              buttons.current[index] = element;
            }}
            type="button"
            role="tab"
            aria-selected={selected}
            tabIndex={selected ? 0 : -1}
            className={clsx(selected && 'is-active')}
            onClick={() => onChange(option.id)}
            onKeyDown={(event) => onKeyDown(event, index)}
          >
            <span className="label">{option.label}</span>
            {option.value ? <span className="value">{option.value}</span> : null}
          </button>
        );
      })}
    </div>
  );
}
