'use client'

import { ArrowLeft, BarChart3, Heart, MessageCircle, Repeat2, Search } from 'lucide-react'
import type { CSSProperties, ReactNode } from 'react'
import type { Act } from '../kit/act'
import { Badge } from '../kit/controls/Badge'
import { Collapse } from '../kit/motion/Collapse'
import { Count } from '../kit/motion/Count'
import { Roll } from '../kit/motion/Roll'
import { Avatar } from '../kit/parts/Avatar'
import { Stage } from '../kit/stage'
import { Bar } from '../kit/window'
import './ph.css'

// PINS, the landing hero: trade the tweet, in the Pinsider look (violet on near-black, glass).
// A big account posts market-moving news; a clock on the post counts the seconds since; you
// reply right under it with one token, "@pinsbot l10b50", and the token opens into its parts
// (long, 10x, BTC, $50); PINS answers with the fill, stamped "Filled at 0:03"; your PopDEX
// position comes forward beside the thread and its profit rolls in. Plays once in view; the
// poster is that final frame.
//
// What makes it read:
// - Started from redart-hero (this project's earlier X hero, itself from `overlap` and
//   `fade-crop`): a post page in a glass card, fading out at its foot over filler replies,
//   and a card in front whose edge sits on the page's right padding.
// - Time is the story, said once: the clock on the big post, and the fill stamped with the
//   second it landed. The token's parts are the product: one line, read as four.
// - One lit colour per meaning: violet for PINS (the mention, the token, the account), green
//   for the fill and the profit.
//
// Real strings: the big post, your reply and PINS's answer, the clock, the token's parts, the
// position (BTC, long 10x, $50.00, entry, profit). The rest is placeholder.

type S = { t: number; mine: boolean; read: boolean; fill: boolean; card: boolean; pnl: number }

const initial: S = { t: 0, mine: false, read: false, fill: false, card: false, pnl: 0 }
const poster: S = { t: 3, mine: true, read: true, fill: true, card: true, pnl: 1.84 }

async function script(a: Act<S>) {
  // one beat a second, on the clock
  await a.wait(900)
  a.put({ t: 1 })
  await a.wait(300)
  a.mark('mine')
  a.put({ mine: true })
  await a.wait(800)
  a.mark('read')
  a.put({ read: true })
  await a.wait(900)
  a.put({ t: 2 })
  await a.wait(1000)
  a.mark('fill')
  a.put({ t: 3, fill: true })
  await a.wait(700)
  a.mark('card')
  a.put({ card: true })
  await a.wait(900)
  a.put({ pnl: 1.84 })
  await a.wait(2600)
}

const clock = (n: number) => `0:0${Math.max(0, Math.min(9, Math.round(n)))}`

const ICON = { size: 16, strokeWidth: 2 } as const

/** The Pinsider mark, white on the brand's violet: the PINS account's avatar. */
const PINS_AVATAR =
  'data:image/svg+xml;utf8,' +
  encodeURIComponent(
    "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 80 80'><defs><linearGradient id='g' x1='0' y1='0' x2='1' y2='1'><stop offset='0' stop-color='#645aff'/><stop offset='1' stop-color='#3b31d9'/></linearGradient></defs><rect width='80' height='80' fill='url(#g)'/><g transform='translate(20.8 16) scale(0.0488) translate(-118.33 -19.91)'><path fill='#fff' d='M315.16 610.42h393.67v196.84H315.16zM708.84 216.74h196.84v393.67H708.84zM315.16 19.91h393.67v196.84H315.16zM118.33 216.74h196.84v787.35H118.33z'/></g></svg>",
  )

/** The token, part by part, with what each part means. */
const PARTS = [
  { text: 'l', cap: 'Long' },
  { text: '10', cap: '10x' },
  { text: 'b', cap: 'BTC' },
  { text: '50', cap: '$50' },
] as const

/** A post's action row: reply, repost, like, views. */
function Actions() {
  return (
    <div className="ph-actions" aria-hidden>
      <div className="ph-actions__row">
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
  [92, 260, 190],
  [78, 230, 160],
  [104, 280, 140],
  [86, 250, 180],
  [96, 220, 150],
  [88, 240, 170],
  [100, 210, 130],
]

// X's side column: what is happening, as placeholder rows the position card comes forward over
const ASIDE: [number, number][] = [
  [118, 74],
  [134, 60],
  [104, 82],
  [126, 56],
  [112, 78],
  [130, 64],
  [108, 70],
  [122, 58],
]

function FillerReply({ row, compact }: { row: [number, number, number]; compact: boolean }) {
  const k = compact ? 0.82 : 1
  return (
    <div className="ph-post ph-post--filler">
      <Avatar plain size={40} />
      <div className="ph-body">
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
  avatar: ReactNode
  name: string
  handle: string
  when: string
  /** The next reply answers this one: a thread line runs down to it. */
  thread?: boolean
  /** This one answers the reply above: it sits close under the thread line. */
  answers?: boolean
  children: ReactNode
}) {
  return (
    <div className="ph-post" data-thread={thread || undefined} data-answers={answers || undefined}>
      <div className="ph-rail">
        {avatar}
        {thread ? <span className="ph-line" aria-hidden /> : null}
      </div>
      <div className="ph-body">
        <div className="ph-who">
          <span className="ph-name">{name}</span>
          <span className="ph-handle">
            @{handle} · {when}
          </span>
        </div>
        {children}
      </div>
    </div>
  )
}

/** The pack's five drifting corner lights, under a glass card's content. */
function Bokeh() {
  return (
    <span className="ph-bokeh" data-crop aria-hidden>
      <span />
      <span />
      <span />
      <span />
      <span />
    </span>
  )
}

export default function PinsHero({ bot = 'pinsbot', avatar = PINS_AVATAR }: { bot?: string; avatar?: string }) {
  const botAvatar = <Avatar src={avatar} name="PINS" size={40} className="ph-bot" />
  return (
    <Stage<S>
      width={648}
      height={580}
      compact={{ below: 540, width: 358, height: 700 }}
      theme="dark"
      initial={initial}
      poster={poster}
      play="once"
      script={script}
      className="ph"
    >
      {(s, _rect, layout) => {
        const compact = layout === 'compact'
        return (
          <>
            <div className="ph-mask">
              <div className="ph-app">
                <div className="ph-col">
                <div className="ph-head">
                  <ArrowLeft size={18} strokeWidth={2.2} aria-hidden />
                  <span className="ph-head__title">Post</span>
                </div>

                <div className="ph-main">
                  <div className="ph-main__top">
                    <Avatar name="Big Account" size={44} />
                    <span className="ph-names">
                      <span className="ph-name">Big Account</span>
                      <span className="ph-handle">@bigaccount</span>
                    </span>
                    <span className="ph-clock" data-done={s.fill || undefined}>
                      <span className="ph-clock__dot" aria-hidden />
                      <span className="ph-clock__t">
                        <Roll>{clock(s.t)}</Roll>
                      </span>
                      <span className="ph-clock__cap">since the post</span>
                    </span>
                  </div>
                  <div className="ph-text ph-text--main">Big news: we just added Bitcoin to our treasury.</div>
                  <div className="ph-meta">9:41 AM · Today · 2.4M views</div>
                  <Actions />
                </div>

                <Collapse open={s.mine} reveal="drop">
                  <Reply avatar={<Avatar name="You" size={40} tone="accent" />} name="You" handle="you" when="now" thread>
                    <div className="ph-text">
                      <span className="ph-at">@{bot}</span>{' '}
                      <span className="ph-token" data-read={s.read || undefined}>
                        {PARTS.map((p, i) => (
                          <span key={p.text} className="ph-part" style={{ '--i': i } as CSSProperties}>
                            <span className="ph-part__t">{p.text}</span>
                            <span className="ph-part__rule" aria-hidden />
                            <span className="ph-part__cap">{p.cap}</span>
                          </span>
                        ))}
                      </span>
                    </div>
                    {/* room for the parts' captions, opened as they read */}
                    <Collapse open={s.read}>
                      <span className="ph-capspace" aria-hidden />
                    </Collapse>
                  </Reply>
                </Collapse>

                <Collapse open={s.fill} reveal="drop">
                  <Reply avatar={botAvatar} name="PINS" handle={bot} when="now" answers>
                    <div className="ph-text">Long BTC $50.00 at 10x on PopDEX: bought 0.0008 at ~61,240.</div>
                    <Badge tone="success" dot className="ph-filled">
                      Filled at 0:03
                    </Badge>
                  </Reply>
                </Collapse>

                {FILLER.map((row, i) => (
                  <FillerReply key={i} row={row} compact={compact} />
                ))}
                </div>

                {compact ? null : (
                  <div className="ph-aside">
                    <div className="ph-search">
                      <Search size={15} strokeWidth={2.2} aria-hidden />
                      <Bar w={64} h={7} r={3.5} tone={1} />
                    </div>
                    <div className="ph-panel">
                      <Bar w={84} h={9} r={4.5} tone={3} />
                      {ASIDE.map(([w1, w2], i) => (
                        <div key={i} className="ph-panel__row">
                          <Bar w={w1} h={8} r={4} tone={2} />
                          <Bar w={w2} h={6} r={3} tone={1} />
                        </div>
                      ))}
                    </div>
                  </div>
                )}
              </div>
            </div>

            <section className="ph-card" data-on={s.card || undefined} data-layout={layout}>
              <Bokeh />
              <div className="ph-card__top">
                <span className="ph-cap">Your PopDEX account</span>
              </div>
              <div className="ph-card__head">
                <div className="ph-card__row">
                  <span className="ph-market">BTC</span>
                  <Badge tone="success" className="ph-side">
                    Long 10x
                  </Badge>
                  {compact ? <span className="ph-big">$50.00</span> : null}
                </div>
                {compact ? null : <div className="ph-big">$50.00</div>}
              </div>
              {compact ? null : (
                <svg className="ph-spark" viewBox="0 0 172 40" aria-hidden>
                  <path className="ph-spark__line" d="M2 31 C 18 30, 26 34, 40 28 S 62 22, 76 25 S 98 18, 112 16 S 140 12, 152 8 S 164 6, 170 4" pathLength={1} />
                </svg>
              )}
              <div className="ph-kv">
                <span className="ph-cap">Entry</span>
                <span className="ph-kv__val">61,240</span>
              </div>
              <div className="ph-kv">
                <span className="ph-cap">Profit</span>
                <Count className="ph-kv__val ph-pnl" value={s.pnl} format={(n) => `+$${n.toFixed(2)}`} duration={900} />
              </div>
            </section>
          </>
        )
      }}
    </Stage>
  )
}
