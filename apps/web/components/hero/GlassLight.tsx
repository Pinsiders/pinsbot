'use client';

import { useEffect } from 'react';

/**
 * Glass that catches the light, after Pinsider's own: a card marked `glass-light` takes a soft
 * violet light under the pointer, drawn by CSS from the --glass-x and --glass-y this sets
 * (globals.css). One listener for the whole page, at most once a frame, and only with a mouse:
 * not on touch screens, and not under prefers-reduced-motion.
 */
export function GlassLight(): null {
  useEffect(() => {
    if (!window.matchMedia('(hover: hover) and (pointer: fine)').matches) return;
    if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    let frame = 0;
    let target: HTMLElement | null = null;
    let x = 0;
    let y = 0;
    const draw = (): void => {
      frame = 0;
      if (target === null) return;
      const box = target.getBoundingClientRect();
      target.style.setProperty('--glass-x', `${Math.round(x - box.left)}px`);
      target.style.setProperty('--glass-y', `${Math.round(y - box.top)}px`);
    };
    const onMove = (event: PointerEvent): void => {
      const element = event.target instanceof Element ? event.target.closest<HTMLElement>('.glass-light') : null;
      if (element === null) return;
      target = element;
      x = event.clientX;
      y = event.clientY;
      if (frame === 0) frame = requestAnimationFrame(draw);
    };
    document.addEventListener('pointermove', onMove, { passive: true });
    return () => {
      document.removeEventListener('pointermove', onMove);
      cancelAnimationFrame(frame);
    };
  }, []);
  return null;
}
