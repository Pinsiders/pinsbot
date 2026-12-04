'use client';

import { useEffect, useRef, type ReactNode } from 'react';

/** The page's backdrop grid (popdex-ui.css, .pd-backdrop): 48px cells, a 1px line at the top and left of each, fixed to the screen. */
const CELL = 48;
/** The pack's brand-tint for the lit lines, and a lighter tint for the pulse's crest and the traces' heads. */
const TINT = '189, 185, 255';
const CREST = '228, 226, 255';
/** The thread window's corner radius: the light follows its own outline. */
const CORNER = 22;
/** The steady glow around the card: its strength at the card's edge, how fast it falls off, how far it reaches and how long it takes to come up (css px, ms). */
const HALO = { alpha: 0.26, fall: 96, reach: 340, intro: 900 };
/** A pulse leaves the card every few seconds: when the first goes, its speed, crest width, strength, how far it travels and how long it takes to come up. */
const PULSE = { every: 5200, first: 500, speed: 240, width: 22, alpha: 0.62, reach: 520, rise: 120 };
/** Traces along the lines into the card: speed, tail, the gap between two, how many at once, the room a side needs, and the flash on arrival. */
const TRACE = { speed: 300, tail: 150, gapMin: 1600, gapMax: 3400, max: 2, room: 120, arrive: 520 };
/** The soft edge where the light stops around the copy and below the header, and the fade that ends it before the next section. */
const SOFT = 40;
const BELOW = { fade: 44, gap: 8 };
/** At most 30 frames a second: the glass in front blurs whatever changes behind it. */
const FRAME_MS = 1000 / 30;

type Stops = ReadonlyArray<readonly [number, number]>;
interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
  r: number;
}
interface Trace {
  side: 'left' | 'right' | 'top' | 'bottom';
  /** The grid line it runs on, where it starts, and which way it runs, in css px on the screen. */
  line: number;
  from: number;
  dir: 1 | -1;
  /** The card's edge when it set off: where it ends if the card has scrolled away from its line. */
  end: number;
  born: number;
  arrived: number | null;
  flash: boolean;
}
/** Where everything stands on the screen this frame, in css px. */
interface Layout {
  card: DOMRect;
  copy: DOMRect;
  back: DOMRect | null;
  /** The top of the band the light may use (just below the header) and its bottom (just before the next section). */
  ceiling: number;
  floor: number;
  width: number;
  height: number;
}

const clamp = (x: number): number => Math.min(1, Math.max(0, x));
const ease = (x: number): number => 1 - Math.pow(1 - x, 3);

/**
 * A box in whole pixels from a rectangle on the screen, so the field's nine parts meet on pixel
 * edges with no seam. A cut-out rounds outward, so it never leaves a sliver lit.
 */
function toBox(rect: DOMRect, corner: number, outward = false): Box {
  const low = outward ? Math.floor : Math.round;
  const high = outward ? Math.ceil : Math.round;
  const x = low(rect.left);
  const y = low(rect.top);
  const w = Math.max(0, high(rect.right) - x);
  const h = Math.max(0, high(rect.bottom) - y);
  return { x, y, w, h, r: Math.max(0, Math.min(corner, Math.floor(w / 2), Math.floor(h / 2))) };
}

/**
 * Paints a field of light that depends only on the distance from a rounded box: stops give its
 * strength at distances out to `reach`, and inside the box it keeps the strength at its edge.
 * Built from the box's nine parts, exactly: a linear gradient beside each straight edge and a
 * radial one around each corner, so its outline is the card's own.
 */
function paintField(ctx: CanvasRenderingContext2D, box: Box, stops: Stops, reach: number, rgb: string): void {
  const { x, y, w, h, r } = box;
  const right = x + w;
  const bottom = y + h;
  const color = (alpha: number): string => `rgba(${rgb}, ${Math.max(0, Math.min(1, alpha)).toFixed(3)})`;
  const fill = (gradient: CanvasGradient): CanvasGradient => {
    for (const [distance, alpha] of stops) gradient.addColorStop(Math.min(1, Math.max(0, distance / reach)), color(alpha));
    return gradient;
  };
  const straight = w - 2 * r;
  const tall = h - 2 * r;
  if (straight > 0) {
    ctx.fillStyle = fill(ctx.createLinearGradient(0, y, 0, y - reach));
    ctx.fillRect(x + r, y - reach, straight, reach);
    ctx.fillStyle = fill(ctx.createLinearGradient(0, bottom, 0, bottom + reach));
    ctx.fillRect(x + r, bottom, straight, reach);
  }
  if (tall > 0) {
    ctx.fillStyle = fill(ctx.createLinearGradient(x, 0, x - reach, 0));
    ctx.fillRect(x - reach, y + r, reach, tall);
    ctx.fillStyle = fill(ctx.createLinearGradient(right, 0, right + reach, 0));
    ctx.fillRect(right, y + r, reach, tall);
  }
  const corner = (cx: number, cy: number, left: number, top: number): void => {
    ctx.fillStyle = fill(ctx.createRadialGradient(cx, cy, r, cx, cy, r + reach));
    ctx.fillRect(left, top, r + reach, r + reach);
  };
  corner(x + r, y + r, x - reach, y - reach);
  corner(right - r, y + r, right - r, y - reach);
  corner(x + r, bottom - r, x - reach, bottom - r);
  corner(right - r, bottom - r, right - r, bottom - r);
  // Inside, the cross the corners leave.
  ctx.fillStyle = color(stops[0]?.[1] ?? 0);
  if (straight > 0) ctx.fillRect(x + r, y, straight, h);
  if (tall > 0) {
    ctx.fillRect(x, y + r, r, tall);
    ctx.fillRect(right - r, y + r, r, tall);
  }
}

/** The steady glow's stops at a strength, falling off from the card's edge to nothing at its reach. */
function haloStops(strength: number): Stops {
  const at = (d: number): number => strength * HALO.alpha * Math.exp(-d / HALO.fall) * (1 - d / HALO.reach) ** 2;
  const distances = [0, 0.12, 0.3, 0.55, 0.85, 1.25, 1.8, 2.5, 3.4].map((k) => k * HALO.fall).filter((d) => d < HALO.reach);
  return [...distances, HALO.reach].map((d) => [d, at(d)] as const);
}

/** How far a pulse's field reaches: its travel and its crest's tail. */
const PULSE_REACH = PULSE.reach + PULSE.width * 3;

/** A pulse's stops: a crest at `radius` from the card's edge, fading as it travels. Null once it has gone. */
function pulseStops(radius: number, rise: number): Stops | null {
  if (!(radius < PULSE.reach)) return null;
  const strength = rise * PULSE.alpha * (1 - radius / PULSE.reach) ** 1.6;
  const at = (d: number): number => strength * Math.exp(-(((d - radius) / PULSE.width) ** 2));
  const distances = [0, ...[-2.6, -1.8, -1.1, -0.5, 0, 0.5, 1.1, 1.8, 2.6].map((k) => radius + k * PULSE.width), PULSE_REACH]
    .filter((d) => d >= 0 && d <= PULSE_REACH)
    .sort((a, b) => a - b)
    .filter((d, i, all) => i === 0 || d - all[i - 1]! > 0.01);
  return distances.map((d) => [d, at(d)] as const);
}

/** A soft edge for taking the light away: all of it inside a box, none SOFT px outside it. */
const EDGE: Stops = [
  [0, 1],
  [SOFT * 0.35, 0.78],
  [SOFT * 0.7, 0.24],
  [SOFT, 0],
];

/**
 * The grid's own lines as a pattern: a 1px line along the top and the left of each 48px cell,
 * where the backdrop draws them, and a 3px square on each crossing. The canvas sits at the
 * screen's corner like the backdrop, so the pattern lands on the backdrop's lines exactly.
 */
function gridPattern(ctx: CanvasRenderingContext2D): CanvasPattern | null {
  const tile = document.createElement('canvas');
  tile.width = CELL;
  tile.height = CELL;
  const pen = tile.getContext('2d');
  if (pen === null) return null;
  pen.fillStyle = '#fff';
  pen.fillRect(0, 0, CELL, 1);
  pen.fillRect(0, 0, 1, CELL);
  // The crossing's square runs one px before the lines and one after: it wraps the tile's edges.
  pen.fillRect(0, 0, 2, 2);
  pen.fillRect(CELL - 1, 0, 1, 2);
  pen.fillRect(0, CELL - 1, 2, 1);
  pen.fillRect(CELL - 1, CELL - 1, 1, 1);
  return ctx.createPattern(tile, 'repeat');
}

/** The multiples of the grid's cell between two positions on the screen: the lines there. */
function linesBetween(from: number, to: number): number[] {
  const lines: number[] = [];
  for (let at = Math.ceil(from / CELL) * CELL; at <= to; at += CELL) lines.push(at);
  return lines;
}

/** A new trace on a line that meets the card, from a side with room, or null when no side has any. */
function spawnTrace(now: number, layout: Layout): Trace | null {
  const { card, copy, back, width, height, floor } = layout;
  const beside = copy.right <= card.left;
  // Never out of the copy, when the copy is above the card.
  const top = Math.max(layout.ceiling, beside ? 0 : copy.bottom) + SOFT;
  const options: Trace[] = [];
  const across = (from: number, to: number): number[] => linesBetween(Math.max(from, top), Math.min(to, height - 20, floor - BELOW.fade));
  const make = (side: Trace['side'], line: number, from: number, end: number): Trace => ({
    side,
    line,
    from,
    end,
    dir: end >= from ? 1 : -1,
    born: now,
    arrived: null,
    flash: false,
  });
  if (width - card.right >= TRACE.room) {
    for (const line of across(card.top + 30, card.bottom - 30)) options.push(make('right', line, width + 4, card.right));
  }
  if (!beside && card.left >= TRACE.room) {
    for (const line of across(card.top + 30, card.bottom - 30)) options.push(make('left', line, -4, card.left));
  }
  if (card.top - top >= TRACE.room) {
    // Into the part of the card's top edge the card behind it leaves free.
    const end = back && back.bottom > card.top && back.width > 0 ? Math.min(card.right, back.left - 20) : card.right;
    for (const line of linesBetween(card.left + 30, end - 30)) options.push(make('top', line, top - 10, card.top));
  }
  if (floor - card.bottom >= TRACE.room) {
    for (const line of linesBetween(card.left + 30, card.right - 30)) options.push(make('bottom', line, floor + 10, card.bottom));
  }
  return options.length > 0 ? options[Math.floor(Math.random() * options.length)]! : null;
}

/** Draws one trace and its flash; false once it has finished. */
function drawTrace(pen: CanvasRenderingContext2D, trace: Trace, now: number, at: DOMRect): boolean {
  const flat = trace.side === 'left' || trace.side === 'right';
  // It ends at the card's edge while its line still meets the card; otherwise where the edge was when it set off.
  const meets = flat ? trace.line > at.top + 8 && trace.line < at.bottom - 8 : trace.line > at.left + 8 && trace.line < at.right - 8;
  const edge = trace.side === 'right' ? at.right : trace.side === 'left' ? at.left : trace.side === 'top' ? at.top : at.bottom;
  const travel = Math.max(0, ((meets ? edge : trace.end) - trace.from) * trace.dir);
  const run = Math.min(travel, ((now - trace.born) / 1000) * TRACE.speed);
  if (run >= travel && trace.arrived === null) {
    trace.arrived = now;
    trace.flash = meets && travel > 0;
  }
  const k = trace.arrived === null ? 0 : (now - trace.arrived) / TRACE.arrive;
  if (k >= 1) return false;
  const head = trace.from + trace.dir * run;
  const tail = Math.min(TRACE.tail, run) * (1 - k);
  const strength = 0.9 * clamp(run / 80);
  if (tail > 1) {
    const end = head - trace.dir * tail;
    const gradient = flat ? pen.createLinearGradient(head, 0, end, 0) : pen.createLinearGradient(0, head, 0, end);
    gradient.addColorStop(0, `rgba(${CREST}, ${strength.toFixed(3)})`);
    gradient.addColorStop(1, `rgba(${CREST}, 0)`);
    pen.fillStyle = gradient;
    const low = Math.min(head, end);
    if (flat) pen.fillRect(low, trace.line - 1, tail, 3);
    else pen.fillRect(trace.line - 1, low, 3, tail);
  }
  if (trace.arrived !== null && !trace.flash) return true;
  const x = flat ? head : trace.line + 0.5;
  const y = flat ? trace.line + 0.5 : head;
  const radius = trace.arrived === null ? 14 : 10 + 36 * k;
  const alpha = trace.arrived === null ? strength : 0.9 * (1 - k) ** 2;
  const spark = pen.createRadialGradient(x, y, 0, x, y, radius);
  spark.addColorStop(0, `rgba(${CREST}, ${alpha.toFixed(3)})`);
  spark.addColorStop(1, `rgba(${CREST}, 0)`);
  pen.fillStyle = spark;
  pen.fillRect(x - radius, y - radius, 2 * radius, 2 * radius);
  return true;
}

/**
 * The live grid behind PINS's hero, after Pinsider's own (creator-web HeroGrid): the page's
 * backdrop grid lights up around the post on show, as if the thread were a lamp under the glass.
 * A steady glow falls off from its outline, a pulse leaves its edges every few seconds and fades
 * as it spreads, and thin traces run along the lines into it, flashing where they arrive: replies
 * from all over X reaching the bot.
 *
 * Drawn on one canvas fixed over the backdrop and under the content, so it lights the very lines
 * the backdrop draws, at their place on the screen. Nothing lights under the copy or the header,
 * and the light is gone before the next section. Only where the demo has room around it (768px
 * and wider).
 *
 * Cheap by design: one pixel per css px, at most 30 frames a second and only frames where
 * something changed, stopped while the hero is off screen or the tab is hidden. Under
 * prefers-reduced-motion it keeps the steady glow alone.
 */
export function HeroGrid(): ReactNode {
  const marker = useRef<HTMLSpanElement>(null);

  useEffect(() => {
    const hero = marker.current?.closest<HTMLElement>('.pk-hero') ?? null;
    const card = hero?.querySelector<HTMLElement>('.ph-app') ?? null;
    const copy = hero?.querySelector<HTMLElement>('.pk-hero__copy') ?? null;
    if (hero === null || card === null || copy === null) return;
    const back = null as HTMLElement | null;
    const header = document.querySelector<HTMLElement>('.pk-header');
    const roomy = window.matchMedia('(min-width: 768px)');
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)');
    let still = reduced.matches;

    let canvas: HTMLCanvasElement | null = null;
    let ctx: CanvasRenderingContext2D | null = null;
    let pattern: CanvasPattern | null = null;
    let sizer: ResizeObserver | null = null;
    let frame = 0;
    let last = 0;
    let visible = false;
    let start: number | null = null;
    let nextTrace = 0;
    let traces: Trace[] = [];
    /** What the last frame drawn showed, when it held still: the same again is not drawn. */
    let drawn = '';

    const measure = (): Layout | null => {
      if (canvas === null) return null;
      const next = hero.nextElementSibling;
      const end = hero.getBoundingClientRect().bottom + BELOW.fade;
      const nextTop = next instanceof HTMLElement ? next.getBoundingClientRect().top - BELOW.gap : end;
      return {
        card: card.getBoundingClientRect(),
        copy: copy.getBoundingClientRect(),
        back: back?.getBoundingClientRect() ?? null,
        ceiling: header?.getBoundingClientRect().bottom ?? Number.NEGATIVE_INFINITY,
        floor: Math.min(end, nextTop),
        width: canvas.clientWidth,
        height: canvas.clientHeight,
      };
    };

    /** Paints a frame from the layout and the motion's state. */
    const paint = (now: number, layout: Layout, intro: number, swell: number, radius: number, rise: number): void => {
      if (canvas === null || ctx === null || pattern === null) return;
      const pen = ctx;
      const width = canvas.width;
      const height = canvas.height;
      pen.globalCompositeOperation = 'source-over';
      pen.clearRect(0, 0, width, height);
      const at = layout.card;
      const top = Math.max(0, Math.floor(layout.ceiling));
      const bottom = Math.min(height, Math.ceil(layout.floor));
      if (at.width === 0 || bottom <= top || at.bottom < top - PULSE_REACH || at.top > bottom + PULSE_REACH) return;
      const box = toBox(at, CORNER);

      // The light is drawn only in the band between the header and the next section.
      pen.save();
      pen.beginPath();
      pen.rect(0, top, width, bottom - top);
      pen.clip();
      paintField(pen, box, haloStops(intro * (1 + swell)), HALO.reach, TINT);
      if (!still) {
        const pulse = pulseStops(radius, rise);
        if (pulse !== null) paintField(pen, box, pulse, PULSE_REACH, CREST);
        traces = traces.filter((trace) => drawTrace(pen, trace, now, at));
      }
      pen.restore();

      // Only the grid's lines and crossings keep it.
      pen.globalCompositeOperation = 'destination-in';
      pen.fillStyle = pattern;
      pen.fillRect(0, top, width, bottom - top);

      // None under the copy, and soft edges below the header and before the next section.
      pen.globalCompositeOperation = 'destination-out';
      paintField(pen, toBox(layout.copy, 0, true), EDGE, SOFT, '0, 0, 0');
      const fade = (from: number, to: number): void => {
        const gradient = pen.createLinearGradient(0, from, 0, to);
        gradient.addColorStop(0, 'rgba(0, 0, 0, 1)');
        gradient.addColorStop(1, 'rgba(0, 0, 0, 0)');
        pen.fillStyle = gradient;
        pen.fillRect(0, Math.min(from, to), width, Math.abs(to - from));
      };
      if (Number.isFinite(layout.ceiling)) fade(top, top + SOFT);
      fade(bottom, bottom - BELOW.fade);
      pen.globalCompositeOperation = 'source-over';
    };

    /** One step: works out the motion, starts traces, and paints if anything changed (or when forced). True while the loop should run on. */
    const step = (now: number, force: boolean): boolean => {
      const layout = measure();
      if (layout === null || start === null) return false;
      const t = now - start;
      const intro = still ? 1 : ease(clamp(t / HALO.intro));
      let swell = 0;
      let rise = 1;
      let radius = Number.POSITIVE_INFINITY;
      if (!still && t >= PULSE.first) {
        const age = (t - PULSE.first) % PULSE.every;
        radius = (age / 1000) * PULSE.speed;
        // The pulse and the glow's swell come up over a few frames rather than in one.
        rise = clamp(age / PULSE.rise);
        swell = 0.3 * Math.exp(-age / 420) * rise;
      }
      if (!still && now >= nextTrace) {
        if (traces.length < TRACE.max) {
          const made = spawnTrace(now, layout);
          if (made !== null) traces.push(made);
        }
        nextTrace = now + TRACE.gapMin + Math.random() * (TRACE.gapMax - TRACE.gapMin);
      }
      const moving = intro < 1 || radius < PULSE.reach || swell > 0.002 || traces.length > 0;
      const { card: at, copy: words } = layout;
      const key = [at.left, at.top, at.width, at.height, words.left, words.top, words.right, words.bottom, layout.ceiling, layout.floor, layout.width, layout.height]
        .map((value) => (Number.isFinite(value) ? Math.round(value) : 0))
        .join(',');
      if (force || moving || key !== drawn) {
        paint(now, layout, intro, swell, radius, rise);
        drawn = moving ? '' : key;
      }
      return !still;
    };

    const loop = (now: number): void => {
      frame = 0;
      if (!visible || document.hidden || canvas === null) return;
      if (start === null) {
        start = now;
        nextTrace = now + 1400;
      }
      if (!still && now - last < FRAME_MS * 0.9) {
        frame = requestAnimationFrame(loop);
        return;
      }
      last = now;
      if (step(now, false)) frame = requestAnimationFrame(loop);
    };
    function wake(): void {
      if (frame === 0 && visible && !document.hidden && canvas !== null) frame = requestAnimationFrame(loop);
    }

    const resize = (): void => {
      if (canvas === null || ctx === null) return;
      canvas.width = Math.max(1, canvas.clientWidth);
      canvas.height = Math.max(1, canvas.clientHeight);
      pattern = gridPattern(ctx);
      // A new size clears the canvas: paint again before the screen does, so the light never blinks away.
      if (visible && start !== null) step(performance.now(), true);
      wake();
    };

    const build = (): void => {
      if (canvas !== null) return;
      canvas = document.createElement('canvas');
      canvas.className = 'hero-grid';
      canvas.setAttribute('aria-hidden', 'true');
      // Right over the backdrop it lights, under everything else.
      const backdrop = document.querySelector('.pd-backdrop');
      if (backdrop?.parentNode) backdrop.parentNode.insertBefore(canvas, backdrop.nextSibling);
      else document.body.prepend(canvas);
      ctx = canvas.getContext('2d');
      sizer = new ResizeObserver(resize);
      sizer.observe(canvas);
      resize();
    };
    const teardown = (): void => {
      cancelAnimationFrame(frame);
      frame = 0;
      sizer?.disconnect();
      sizer = null;
      if (canvas !== null) {
        // Let Safari give the canvas's memory back at once.
        canvas.width = 0;
        canvas.height = 0;
        canvas.remove();
      }
      canvas = null;
      ctx = null;
      pattern = null;
      traces = [];
      drawn = '';
    };
    const onRoom = (): void => {
      if (roomy.matches) build();
      else teardown();
    };
    const onMotion = (): void => {
      still = reduced.matches;
      traces = [];
      drawn = '';
      wake();
    };
    const watcher = new IntersectionObserver(
      (entries) => {
        // A batch can hold an entry and a leave: the last one is where it stands.
        visible = entries[entries.length - 1]?.isIntersecting ?? false;
        if (visible) wake();
        else if (canvas !== null && ctx !== null) {
          ctx.clearRect(0, 0, canvas.width, canvas.height);
          drawn = '';
        }
      },
      { rootMargin: '120px 0px' },
    );
    // The copy or the card can change size with no scroll (a refresh, a late font): the light follows.
    const shapes = new ResizeObserver(() => wake());
    const onShow = (): void => {
      if (!document.hidden) wake();
    };

    onRoom();
    watcher.observe(hero);
    shapes.observe(hero);
    shapes.observe(copy);
    shapes.observe(card);
    roomy.addEventListener('change', onRoom);
    reduced.addEventListener('change', onMotion);
    document.addEventListener('visibilitychange', onShow);
    // A still glow follows the card as the page scrolls; a running one reads the card every frame.
    window.addEventListener('scroll', wake, { passive: true });
    return () => {
      teardown();
      watcher.disconnect();
      shapes.disconnect();
      roomy.removeEventListener('change', onRoom);
      reduced.removeEventListener('change', onMotion);
      document.removeEventListener('visibilitychange', onShow);
      window.removeEventListener('scroll', wake);
    };
  }, []);

  return <span ref={marker} hidden />;
}
