'use client';

// The closing band's picture: posts on X that keep getting a first reply. Each thread is a post
// with a stream of replies under it. A reply arrives at the bottom of the stream, lights violet
// (its trade fills), gets its answer and rises into the thread's history, and the next one
// follows. Everything in a thread moves with one loop, and each reply lights exactly when it
// reaches the arrival line: its delay is its place in that loop.
//
// The picture is decoration (hidden from screen readers) and it stands still with reduced
// motion. Its lengths are in rem, like the rest of the landing.

import { type CSSProperties, useEffect, useRef, useState } from 'react';

/** What the replies carry: commands from the page, the short ones first, as a picture reads them at a glance. */
const COMMANDS = ['l10b50', 'lb', 's5na250', 'cb', '50p', 'l10b30', 'long btc 500$', 'long btc 500$ limit 44k', 'cancel btc', 'make start btc 10x'];

/** Only the short commands, for the threads that stand beside another one: a long one would run into it. */
const SHORT = ['l10b50', 'lb', 'cb', '50p', 'l10b30', 's5na250'];

/** One reply's height, how many a loop holds, the stream's height, and where a reply has fully arrived. */
const ROW = 2.75;
const ROWS = 8;
const WINDOW = 16;
const ARRIVAL = 12;

type Reply = { cmd: string; name: number; answer: number; at: number };

/** The replies of one loop: `shift` picks other commands and other widths for each thread. */
function replies(shift: number, commands: string[] = COMMANDS): Reply[] {
  return Array.from({ length: ROWS }, (_, i) => ({
    cmd: commands[(i + shift) % commands.length]!,
    name: 2.5 + ((i * 7 + shift * 3) % 5) * 0.5,
    answer: 4 + ((i * 5 + shift) % 7) * 0.75,
    // when, in the loop, this reply's top edge is at the arrival line
    at: ((((i * ROW - ARRIVAL) / (ROWS * ROW)) % 1) + 1) % 1,
  }));
}

/** The threads, from the headline outward: far and dim, the front one, then the side one. Each has its own pace and starting point. */
const THREADS = [
  { className: 'lp-flow--back', t: '26s', d: '-11s', replies: replies(2, SHORT) },
  { className: 'lp-flow--front', t: '19s', d: '-3s', replies: replies(0) },
  { className: 'lp-flow--side', t: '23s', d: '-16s', replies: replies(4, SHORT) },
];

function Skeleton({ className, w, tone }: { className: string; w: number; tone: number }) {
  return <span className={className} style={{ width: `${w}rem`, opacity: tone }} />;
}

function Thread({ t, d, replies: rows, className }: { t: string; d: string; replies: Reply[]; className: string }) {
  return (
    <div className={`lp-flow ${className}`} style={{ '--t': t, '--d': d } as CSSProperties}>
      <div className="lp-flow__post">
        <span className="lp-flow__avatar" />
        <Skeleton className="lp-flow__bar" w={5.5} tone={0.5} />
        <Skeleton className="lp-flow__bar lp-flow__bar--thin" w={3} tone={0.24} />
        <Skeleton className="lp-flow__bar" w={11.5} tone={0.3} />
        <Skeleton className="lp-flow__bar" w={7.5} tone={0.3} />
      </div>
      <div className="lp-flow__window">
        {/* the replies twice inside one moving list: the loop carries the first copy away as the second takes its place */}
        <div className="lp-flow__list">
          {[0, 1].map((copy) =>
            rows.map((r, i) => (
              <div className="lp-flow__row" key={`${copy}-${i}`} style={{ '--at': r.at.toFixed(4) } as CSSProperties}>
                <span className="lp-flow__dot" />
                <Skeleton className="lp-flow__bar lp-flow__bar--name" w={r.name} tone={0.4} />
                <span className="lp-flow__cmd">
                  <b>@pinsbot</b> {r.cmd}
                </span>
                <span className="lp-flow__answer" style={{ width: `${r.answer}rem` }} />
              </div>
            )),
          )}
        </div>
      </div>
    </div>
  );
}

/** The picture behind the right half of the closing band. It moves only while the band is on screen. */
export function Flow() {
  const ref = useRef<HTMLDivElement>(null);
  const [on, setOn] = useState(true);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const io = new IntersectionObserver((entries) => setOn(entries[0]?.isIntersecting ?? false), { rootMargin: '200px' });
    io.observe(el);
    return () => io.disconnect();
  }, []);

  return (
    <div ref={ref} className="lp-replies" aria-hidden="true" data-on={on || undefined}>
      {THREADS.map((th) => (
        <Thread key={th.className} {...th} />
      ))}
    </div>
  );
}
