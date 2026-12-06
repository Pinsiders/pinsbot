'use client';

// The X thread the landing is built around: a post, your reply, and PINS's answer. It is the one
// dark object on the page. The hero plays it once at true speed; the token playground and the
// figures reuse it for whatever they show.

import type { CSSProperties, ReactNode } from 'react';

import type { Part } from '@/lib/command';

/** A word of the reply with what it means (`l` Long, `10` 10x, `b` BTC, `50` $50); a plain one is only a word. */
export type { Part };

/** The reply's words: read, each opens into a rule and its meaning. */
export function Token({ parts, on }: { parts: Part[]; on?: boolean }) {
  return (
    <span className={`lp-parts${on ? ' lp-read-on' : ''}`}>
      {parts.map((p, i) => (
        <span key={i} className={`lp-part${p.plain ? ' lp-part--plain' : ''}`} style={{ '--i': i, '--cap': p.cap.length } as CSSProperties}>
          <i>{p.text}</i>
          {!p.plain && (
            <>
              <u aria-hidden />
              <em>{p.cap}</em>
            </>
          )}
        </span>
      ))}
    </span>
  );
}

function Who({ bot }: { bot: string }) {
  return (
    <div className="lp-who">
      <b>PINS</b>
      <span>@{bot}</span>
      <span className="lp-bot-tag">Automated</span>
    </div>
  );
}

/** A reply of PINS's: closed until `on`, then it drops in. */
function Row({ bot, on = true, note, children }: { bot: string; on?: boolean; note?: string; children: ReactNode }) {
  return (
    <div className="lp-drop" data-on={on || undefined}>
      <div className="lp-clip">
        <div className="lp-post lp-post--answer">
          <div className="lp-rail">
            <span className="lp-avatar lp-avatar--bot">
              <img src="/bot.png" alt="" width={40} height={40} />
            </span>
          </div>
          <div className="lp-post-body">
            <Who bot={bot} />
            {note && <p className="lp-later">{note}</p>}
            {children}
          </div>
        </div>
      </div>
    </div>
  );
}

export function Thread({
  bot,
  parts,
  answer,
  lead = true,
  replyOn = true,
  answerOn = true,
  readOn = false,
  /** PINS answers nothing here: true, with the usual line, or that line itself. */
  silent = false,
  /** A reply that comes later, as a limit order's does when it fills. */
  follow = null,
  /** When the later reply comes: a line of its own above it. */
  followNote,
  /** Changed with each new answer, so the demo box drops each one in again. */
  answerKey,
  className = '',
  ariaHidden = false,
}: {
  bot: string;
  parts: Part[];
  /** PINS's reply, one piece of data on each line. */
  answer: string[] | null;
  /** The post being replied to, above the reply. */
  lead?: boolean;
  replyOn?: boolean;
  answerOn?: boolean;
  readOn?: boolean;
  silent?: boolean | string;
  follow?: string[] | null;
  followNote?: string;
  answerKey?: number;
  className?: string;
  /** A copy only for the eye: the one before it says the same. */
  ariaHidden?: boolean;
}) {
  const said = typeof silent === 'string' ? <p className="lp-silent">{silent}</p> : silent || !answer ? <p className="lp-silent">No reply. PINS answers only commands it can read.</p> : <p className="lp-answer">{answer.join('\n')}</p>;
  return (
    <article className={`lp-thread${className ? ` ${className}` : ''}`} aria-hidden={ariaHidden || undefined} aria-label={ariaHidden ? undefined : 'What a reply to a post looks like on X, and the PINS reply under it'}>
      {lead && (
        <div className="lp-post lp-post--main">
          <div className="lp-rail">
            <span className="lp-avatar lp-avatar--big">B</span>
            <span className="lp-rail-stub" aria-hidden />
          </div>
          <div className="lp-post-body">
            <div className="lp-who">
              <b>Big Account</b>
              <span>@bigaccount</span>
            </div>
            <p className="lp-post-text lp-post-text--big">Big news: we just added Bitcoin to our treasury.</p>
            <p className="lp-post-meta">9:41 AM · Today</p>
          </div>
        </div>
      )}
      <div className="lp-drop" data-on={replyOn || undefined}>
        <div className="lp-clip">
          <div className="lp-post lp-post--reply">
            <div className="lp-rail">
              {lead && <span className="lp-rail-line" aria-hidden />}
              <span className="lp-avatar lp-avatar--you">Y</span>
            </div>
            <div className="lp-post-body">
              <div className="lp-who">
                <b>You</b>
                <span>@you</span>
              </div>
              {lead && <p className="lp-replying">Replying to @bigaccount</p>}
              <p className="lp-post-text">
                <span className="lp-at">@{bot}</span> <Token parts={parts} on={readOn} />
              </p>
            </div>
          </div>
        </div>
      </div>
      {answerOn && (
        <Row bot={bot} key={answerKey}>
          {said}
        </Row>
      )}
      {follow && (
        <Row bot={bot} note={followNote}>
          <p className="lp-answer">{follow.join('\n')}</p>
        </Row>
      )}
    </article>
  );
}

/** The moments of a trade on a hairline, marked as they happen; the clock runs beside it. */
export function Timeline({
  now,
  moments,
  children,
}: {
  /** Milliseconds since the sequence began. */
  now: number;
  /** Each moment: when it happens (ms), its time, and its line. */
  moments: { at: number; time: string; text: string }[];
  children?: ReactNode;
}) {
  const end = moments[moments.length - 1]?.at ?? 1;
  return (
    <div className="lp-log">
      <div className="lp-log__head">
        <p className="lp-label">{children}</p>
        <output className="lp-clock">{clock(now)}</output>
      </div>
      <div className="lp-bar" aria-hidden>
        {moments.map((m) => (
          <b key={m.at} style={{ left: `${(m.at / end) * 100}%` }} data-on={now >= m.at || undefined} />
        ))}
        <i style={{ width: `${Math.min(100, (now / end) * 100)}%` }} />
      </div>
      <ol>
        {moments.map((m) => (
          <li key={m.at} data-on={now >= m.at || undefined}>
            <time>{m.time}</time>
            <span>{m.text}</span>
          </li>
        ))}
      </ol>
    </div>
  );
}

/** 0:04.8 */
export const clock = (ms: number) => {
  const s = Math.max(0, ms) / 1000;
  return `${Math.floor(s / 60)}:${(Math.floor(s) % 60).toString().padStart(2, '0')}.${Math.floor((s * 10) % 10)}`;
};
