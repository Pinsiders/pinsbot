'use client'

import { ArrowLeft, BarChart3, Heart, MessageCircle, Repeat2, Search } from 'lucide-react'
import type { Act } from '../kit/act'
import { Badge } from '../kit/controls/Badge'
import { Collapse } from '../kit/motion/Collapse'
import { Roll } from '../kit/motion/Roll'
import { Avatar } from '../kit/parts/Avatar'
import { Stage } from '../kit/stage'
import { Bar } from '../kit/window'
import './rh.css'

// PINS, the landing hero: trade the tweet. A big account posts market-moving
// news; a clock on the post counts the seconds since; you reply right under it,
// "@pinsbot l10b50", and PINS answers with the fill at 0:03 while
// your PopDEX position comes forward beside the thread. Plays once in view;
// the poster is that final frame.
//
// What makes it read:
// - A post page on X's black, whole across with a gutter, fading out at its
//   foot over filler replies (the fade-crop recipe), so on the site's black
//   ground nothing is cut at an arbitrary line.
// - Time is the story, said once: the clock on the big post, and each fill
//   stamped with the second it landed. The position card says the other half:
//   it is your own account.
// - One lit color per meaning: X blue for mentions, green for fills, brand red
//   only for the live clock and PINS's own avatar.
//
// Real strings: the big post, your reply and PINS's answer, the clock, the
// position (BTC, long 10x, $50.00, entry, margin). The rest is placeholder.

type S = { t: number; mine: boolean; fill: boolean; card: boolean }

const initial: S = { t: 0, mine: false, fill: false, card: false }
const poster: S = { t: 3, mine: true, fill: true, card: true }

async function script(a: Act<S>) {
  // one beat a second, on the clock
  await a.wait(1000)
  a.put({ t: 1 })
  await a.wait(300)
  a.mark('mine')
  a.put({ mine: true })
  await a.wait(700)
  a.put({ t: 2 })
  await a.wait(1000)
  a.mark('fill')
  a.put({ t: 3, fill: true })
  await a.wait(600)
  a.mark('card')
  a.put({ card: true })
  await a.wait(2800)
}

const clock = (n: number) => `0:0${Math.max(0, Math.min(9, Math.round(n)))}`

const ICON = { size: 16, strokeWidth: 2 } as const

/** A post's action row: reply, repost, like, views. */
function Actions() {
  return (
    <div className="rh-actions" aria-hidden>
      <div className="rh-actions__row">
        <MessageCircle {...ICON} />
        <Repeat2 {...ICON} />
        <Heart {...ICON} />
        <BarChart3 {...ICON} />
      </div>
    </div>
  )
}

// Replies under the conversation, enough to run past the stage at either width
const FILLER: [number, number, number][] = [
  [92, 300, 210],
  [78, 260, 180],
  [104, 320, 150],
  [86, 280, 200],
  [96, 240, 170],
  [82, 290, 190],
]

function FillerReply({ row, compact }: { row: [number, number, number]; compact: boolean }) {
  const k = compact ? 0.6 : 1
  return (
    <div className="rh-post rh-post--filler">
      <Avatar plain size={40} />
      <div className="rh-body">
        <Bar w={Math.round(row[0] * k)} h={8} r={4} tone={2} />
        <Bar w={Math.round(row[1] * k)} h={7} r={3.5} tone={1} />
        <Bar w={Math.round(row[2] * k)} h={7} r={3.5} tone={1} />
      </div>
    </div>
  )
}

function Reply({
  avatar,
  name,
  handle,
  when,
  thread,
  answers,
  children,
}: {
  avatar: React.ReactNode
  name: string
  handle: string
  when: string
  /** The next reply answers this one: a thread line runs down to it. */
  thread?: boolean
  /** This one answers the reply above: it sits close under the thread line. */
  answers?: boolean
  children: React.ReactNode
}) {
  return (
    <div className="rh-post" data-thread={thread || undefined} data-answers={answers || undefined}>
      <div className="rh-rail">
        {avatar}
        {thread ? <span className="rh-line" aria-hidden /> : null}
      </div>
      <div className="rh-body">
        <div className="rh-who">
          <span className="rh-name">{name}</span>
          <span className="rh-handle">
            @{handle} · {when}
          </span>
        </div>
        {children}
      </div>
    </div>
  )
}

export default function PinsHero({ bot = 'pinsbot', avatar = '/brand/avatar.png' }: { bot?: string; avatar?: string }) {
  const botAvatar = <Avatar src={avatar} name="PINS" size={40} className="rh-bot" />
  return (
    <Stage<S>
      width={960}
      height={520}
      compact={{ below: 760, width: 358, height: 640 }}
      theme="dark"
      initial={initial}
      poster={poster}
      play="once"
      script={script}
      className="rh"
    >
      {(s, _rect, layout) => {
        const compact = layout === 'compact'
        return (
          <>
            <div className="rh-mask">
              <div className="rh-app">
                <div className="rh-col">
                  <div className="rh-head">
                    <ArrowLeft size={18} strokeWidth={2.2} aria-hidden />
                    <span className="rh-head__title">Post</span>
                  </div>

                  <div className="rh-main">
                    <div className="rh-main__top">
                      <Avatar name="Big Account" size={44} />
                      <span className="rh-names">
                        <span className="rh-name">Big Account</span>
                        <span className="rh-handle">@bigaccount</span>
                      </span>
                      <span className="rh-clock" data-done={s.fill || undefined}>
                        <span className="rh-clock__dot" aria-hidden />
                        <span className="rh-clock__t">
                          <Roll>{clock(s.t)}</Roll>
                        </span>
                        <span className="rh-clock__cap">since the post</span>
                      </span>
                    </div>
                    <div className="rh-text rh-text--main">Big news: we just added Bitcoin to our treasury.</div>
                    <div className="rh-meta">9:41 AM · Today · 2.4M views</div>
                    <Actions />
                  </div>

                  <Collapse open={s.mine} reveal="drop">
                    <Reply avatar={<Avatar name="You" size={40} tone="accent" />} name="You" handle="you" when="now" thread>
                      <div className="rh-text">
                        <span className="rh-at">@{bot}</span> l10b50
                      </div>
                    </Reply>
                  </Collapse>

                  <Collapse open={s.fill} reveal="drop">
                    <Reply avatar={botAvatar} name="PINS" handle={bot} when="now" answers>
                      <div className="rh-text">Long BTC $50.00 at 10x on PopDEX: bought 0.0008 at ~61,240.</div>
                      <Badge tone="success" dot className="rh-filled">
                        Filled at 0:03
                      </Badge>
                    </Reply>
                  </Collapse>

                  {FILLER.map((row, i) => (
                    <FillerReply key={i} row={row} compact={compact} />
                  ))}
                </div>

                {compact ? null : (
                  <div className="rh-side">
                    <div className="rh-search">
                      <Search size={16} strokeWidth={2.2} aria-hidden />
                      <Bar w={72} h={7} r={3.5} tone={1} />
                    </div>
                    <div className="rh-panel">
                      <Bar w={96} h={9} r={4.5} tone={3} />
                      {[
                        [132, 84],
                        [150, 70],
                        [118, 92],
                        [140, 64],
                        [126, 88],
                        [144, 72],
                        [120, 80],
                        [136, 76],
                        [128, 90],
                        [146, 68],
                      ].map(([w1, w2], i) => (
                        <div key={i} className="rh-panel__row">
                          <Bar w={w1!} h={8} r={4} tone={2} />
                          <Bar w={w2!} h={6} r={3} tone={1} />
                        </div>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            </div>

            {compact ? null : (
              <section className="rh-card" data-on={s.card || undefined}>
                <div className="rh-card__top">
                  <span className="rh-card__venue">Your PopDEX account</span>
                </div>
                <div className="rh-card__row">
                  <span className="rh-market">BTC</span>
                  <Badge tone="success" className="rh-side-badge">
                    Long 10x
                  </Badge>
                </div>
                <div className="rh-big">$50.00</div>
                <div className="rh-kv">
                  <span className="rh-cap">Entry</span>
                  <span className="rh-kv__val">61,240</span>
                </div>
                <div className="rh-kv">
                  <span className="rh-cap">Margin</span>
                  <span className="rh-kv__val">$5.00</span>
                </div>
              </section>
            )}
          </>
        )
      }}
    </Stage>
  )
}
