'use client'

// Built with the Stageshow skill (.claude/skills/stageshow/examples/pinmaker-x, filmed
// and gated there; see its REHEARSAL.md). An illustration of a post and the session it
// starts, not live data.

import { ArrowLeft, Search } from 'lucide-react'
import type { Act } from '../stageshow/kit/act'
import { Badge } from '../stageshow/kit/controls/Badge'
import { Collapse } from '../stageshow/kit/motion/Collapse'
import { Count } from '../stageshow/kit/motion/Count'
import { Roll } from '../stageshow/kit/motion/Roll'
import { Avatar } from '../stageshow/kit/parts/Avatar'
import { Check } from '../stageshow/kit/parts/Check'
import { Meter } from '../stageshow/kit/parts/Meter'
import { Stage } from '../stageshow/kit/stage'
import { Bar } from '../stageshow/kit/window'
import './x-hero.css'

// Pinmaker on X, the landing hero. One post does the work: Ana posts
// "@pinmaker vol btc 50k"; Pinmaker's reply drops in under it; the session
// card comes forward over the app's side column, already quoting; volume
// rolls up in steps to
// $50,000 as the bar fills; the status rolls to Target reached, the cost per
// $1M lands and "Stopped flat" closes the story. Plays once in view; the
// poster is that final frame.
//
// What makes it read:
// - Two views of one event, as in the overlap gold: the post page behind,
//   whole across and fading out at its foot (the site's ground is
//   transparent, so a bleed would read as an arbitrary cut); the session
//   card in front, over the side column's filler only, 12px clear of the
//   conversation's border and the page's edge.
// - The site's own look (Pinsider glass on the dark ground), not another
//   app's: the post anatomy says "a post", the page around says "on X".
//   Pinmaker's avatar is the Pinsider mark.
// - One big number (volume), mono with tabular digits; only changed digits
//   roll. One lit color per meaning: green for the live status, brand purple
//   for the mention and the progress.
//
// Real strings: the post, the reply, BTC, the status, volume and its target,
// the cost per $1M and the stop line. The rest is placeholder.

type S = { reply: boolean; card: boolean; vol: number; done: boolean }

const TARGET = 50_000
// The card comes forward once the session is under way, so the volume keeps
// five digits throughout and no column pops in as the number grows
const FIRST = 12_480
const STEPS = [21_905, 31_330, 40_760, TARGET]

const initial: S = { reply: false, card: false, vol: FIRST, done: false }
const poster: S = { reply: true, card: true, vol: TARGET, done: true }

async function script(a: Act<S>) {
  await a.wait(900)
  a.mark('reply')
  a.put({ reply: true })
  await a.wait(1400)
  a.mark('card')
  a.put({ card: true })
  await a.wait(900)
  for (const v of STEPS) {
    a.put({ vol: v })
    await a.wait(1050)
  }
  a.mark('done')
  a.put({ done: true })
  await a.wait(2400)
}

const usd = (n: number) => `$${Math.round(n).toLocaleString('en-US')}`
const REPLY = 'Started: BTC volume to $50,000 (paper). About 7 h at today’s fill rate. It stops itself at the target. Post stop to end it.'

/** Pinsider's mark, as the site's header draws it. */
function PinsiderMark() {
  return (
    <svg className="pmx-mark" viewBox="118.33 19.91 787.35 984.18" aria-hidden="true">
      <path fill="currentColor" d="M315.16 610.42h393.67v196.84H315.16zM708.84 216.74h196.84v393.67H708.84zM315.16 19.91h393.67v196.84H315.16zM118.33 216.74h196.84v787.35H118.33z" />
    </svg>
  )
}

// Replies under the main post, enough to run off the bottom at either width;
// narrow, the lines take a phone column's widths
const FILLER: [number, number, number][] = [
  [92, 300, 210],
  [78, 260, 180],
  [104, 320, 150],
  [86, 280, 200],
  [96, 240, 170],
  [82, 290, 190],
]

function FillerReply({ row, compact }: { row: [number, number, number]; compact: boolean }) {
  const k = compact ? 0.62 : 1
  return (
    <div className="pmx-post pmx-post--filler">
      <Avatar plain size={40} />
      <div className="pmx-body">
        <Bar w={Math.round(row[0] * k)} h={8} r={4} tone={2} />
        <Bar w={Math.round(row[1] * k)} h={7} r={3.5} tone={1} />
        <Bar w={Math.round(row[2] * k)} h={7} r={3.5} tone={1} />
      </div>
    </div>
  )
}

export function PinmakerXHero({ handle = 'pinmaker' }: { handle?: string }) {
  return (
    <Stage<S>
      width={960}
      height={420}
      compact={{ below: 760, width: 358, height: 640 }}
      theme="dark"
      initial={initial}
      poster={poster}
      play="once"
      script={script}
      className="pmx"
    >
      {(s, _rect, layout) => {
        const compact = layout === 'compact'
        return (
          <>
            <div className="pmx-mask">
            <div className="pmx-app">
              <div className="pmx-col">
                <div className="pmx-head">
                  <ArrowLeft size={18} strokeWidth={2.2} aria-hidden />
                  <span className="pmx-head__title">Post</span>
                </div>

                <div className="pmx-main">
                  <div className="pmx-who">
                    <Avatar name="Ana Ruiz" size={40} />
                    <span className="pmx-names">
                      <span className="pmx-name">Ana Ruiz</span>
                      <span className="pmx-handle">@anaruiz</span>
                    </span>
                  </div>
                  <div className="pmx-text pmx-text--main">
                    <span className="pmx-at">@{handle}</span> vol btc 50k
                  </div>
                  <div className="pmx-time">11:02 AM · Today</div>
                </div>

                <Collapse open={s.reply} reveal="drop">
                  <div className="pmx-post">
                    <span className="pmx-bot" aria-hidden>
                      <PinsiderMark />
                    </span>
                    <div className="pmx-body">
                      <div className="pmx-line">
                        <span className="pmx-name">Pinmaker</span>
                        <span className="pmx-handle">@{handle} · now</span>
                      </div>
                      <div className="pmx-text">{REPLY}</div>
                    </div>
                  </div>
                </Collapse>

                {FILLER.map((row, i) => (
                  <FillerReply key={i} row={row} compact={compact} />
                ))}
              </div>

              {compact ? null : (
                <div className="pmx-side">
                  <div className="pmx-search">
                    <Search size={16} strokeWidth={2.2} aria-hidden />
                    <Bar w={72} h={7} r={3.5} tone={1} />
                  </div>
                  <div className="pmx-panel">
                    <Bar w={96} h={9} r={4.5} tone={3} />
                    {[[132, 84], [150, 70], [118, 92], [140, 64], [126, 88], [144, 72], [120, 80]].map(([a, b], i) => (
                      <div key={i} className="pmx-panel__row">
                        <Bar w={a!} h={8} r={4} tone={2} />
                        <Bar w={b!} h={6} r={3} tone={1} />
                      </div>
                    ))}
                  </div>
                </div>
              )}
            </div>
            </div>

            <section className="pmx-card" data-on={s.card || undefined}>
              <div className="pmx-card__top">
                <span className="pmx-market">BTC</span>
                <Badge tone="success" dot className="pmx-status" data-done={s.done || undefined}>
                  <Roll>{s.done ? 'Target reached' : 'Quoting'}</Roll>
                </Badge>
                <span className="pmx-mode">Paper</span>
              </div>
              <div className="pmx-cap-row">
                <span className="pmx-cap">Volume</span>
                <span className="pmx-target">Target {usd(TARGET)}</span>
              </div>
              <Count className="pmx-big" value={s.vol} format={usd} />
              <Meter value={s.vol / TARGET} className="pmx-meter" />
              <div className="pmx-kv">
                <span className="pmx-cap">Cost per $1M</span>
                <span className="pmx-kv__val">
                  <Roll>{s.done ? '$228' : 'Measuring'}</Roll>
                </span>
              </div>
              <Collapse open={s.done}>
                <div className="pmx-foot">
                  <span className="pmx-stop">
                    <Check on={s.done} size={14} />
                    <span>Stopped flat, checked on PopDEX</span>
                  </span>
                </div>
              </Collapse>
            </section>
          </>
        )
      }}
    </Stage>
  )
}
