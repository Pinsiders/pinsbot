'use client';

import { clsx } from 'clsx';
import { gsap } from 'gsap';
import { ScrollTrigger } from 'gsap/ScrollTrigger';
import { useEffect, useRef, useState, type ReactNode } from 'react';

import { Card, Pill, SectionHead } from '@/components/ui';

/**
 * "How it works": a pinned scene (Pinsider design system, Motion: the engine and the epoch
 * dial). On wide screens the section holds still while the page scrolls through four
 * beats; the steps on the left mark the current one and its facts change on the right.
 * Nothing moves under text being read: a beat changes only on scroll. Under reduced motion
 * and on narrow screens the four beats are a plain list.
 */

const BEATS = [
  {
    title: 'Sign in with your wallet',
    text: 'Your wallet signs a message to prove it is yours. Nothing is approved or sent. Live sessions add two agents later; paper needs nothing more.',
    facts: [
      ['You sign', 'A message'],
      ['Network switch', 'Never asked'],
    ],
  },
  {
    title: 'Link your X account',
    text: 'Post a one-time code from your X account. Pinmaker gets nothing on X; it acts on your own posts only, inside the limits you set.',
    facts: [
      ['On X you grant', 'Nothing'],
      ['Code works for', '15 minutes'],
    ],
  },
  {
    title: 'Post a command',
    text: 'vol btc 50k, in any order and any case. Pinmaker quotes maker orders until the volume is done, then cancels, closes and confirms flat.',
    facts: [
      ['Order size', '$25 default'],
      ['Limits', 'Set in the cabinet'],
      ['Pinmaker fee', '$0'],
    ],
  },
  {
    title: 'Get the result',
    text: 'Post stats or report and the bot replies with an image of your volume and what it cost, from your own fills. The cabinet shows it all live.',
    facts: [
      ['Stats and report', 'Image replies'],
      ['Everything else', 'Short text'],
    ],
  },
] as const;

export function HowItWorks(): ReactNode {
  const root = useRef<HTMLElement>(null);
  const [active, setActive] = useState(0);
  const [pinned, setPinned] = useState(false);

  useEffect(() => {
    const el = root.current;
    if (!el) return;
    gsap.registerPlugin(ScrollTrigger);
    const mm = gsap.matchMedia();
    mm.add('(min-width: 1024px) and (prefers-reduced-motion: no-preference)', () => {
      setPinned(true);
      const st = ScrollTrigger.create({
        trigger: el,
        start: 'top top+=96',
        end: 'bottom bottom',
        onUpdate: (self) => setActive(Math.min(BEATS.length - 1, Math.floor(self.progress * BEATS.length))),
      });
      return () => {
        st.kill();
        setPinned(false);
        setActive(0);
      };
    });
    return () => mm.revert();
  }, []);

  return (
    <section ref={root} className={clsx('how', pinned && 'how--pinned')} style={pinned ? { height: `${BEATS.length * 50}vh` } : undefined}>
      <div className={clsx(pinned && 'sticky top-24')}>
        <SectionHead pill="How it works" title="Link once, then post" lead="Paper sessions need only the first two steps." />
        {pinned ? (
          <Card>
            <div className="relative z-[1] grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)] gap-8">
              <ol className="flex flex-col gap-2.5" aria-label="Steps">
                {BEATS.map((b, i) => (
                  <li key={b.title} className={clsx('pd-choice cursor-default', i === active && 'is-selected')} aria-current={i === active ? 'step' : undefined}>
                    <span className="pd-key pd-mono">{i + 1}</span>
                    <span className="text-[15px]">{b.title}</span>
                  </li>
                ))}
              </ol>
              <div className="relative min-h-[260px]">
                {BEATS.map((b, i) => (
                  <div key={b.title} className={clsx('how-beat', i === active && 'is-on')} aria-hidden={i !== active}>
                    <Pill variant="muted">Step {i + 1}</Pill>
                    <h3 className="pd-title mt-3">{b.title}</h3>
                    <p className="pd-body mt-2">{b.text}</p>
                    <div className="mt-5">
                      {b.facts.map(([k, v]) => (
                        <div key={k} className="pd-kv">
                          <span className="pd-caption">{k}</span>
                          <span className="pd-mono text-[14px] text-text">{v}</span>
                        </div>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </Card>
        ) : (
          <div className="grid gap-[22px] md:grid-cols-2">
            {BEATS.map((b, i) => (
              <Card key={b.title}>
                <div className="relative z-[1]">
                  <Pill variant="muted">Step {i + 1}</Pill>
                  <h3 className="pd-subtitle mt-2.5">{b.title}</h3>
                  <p className="pd-body mt-1.5">{b.text}</p>
                </div>
              </Card>
            ))}
          </div>
        )}
      </div>
    </section>
  );
}
