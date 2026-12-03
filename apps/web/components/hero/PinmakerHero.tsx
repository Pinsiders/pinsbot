'use client'

// Built with the Stageshow skill (.claude/skills/stageshow/examples/pinmaker-hero, filmed
// and gated there; see its REHEARSAL.md). An illustration of the cabinet, not live data.

import type { Act } from '../stageshow/kit/act'
import { Badge } from '../stageshow/kit/controls/Badge'
import { Collapse } from '../stageshow/kit/motion/Collapse'
import { Count } from '../stageshow/kit/motion/Count'
import { Roll } from '../stageshow/kit/motion/Roll'
import { Stage } from '../stageshow/kit/stage'
import { Bar } from '../stageshow/kit/window'
import './hero.css'

// Pinmaker's cabinet, the landing hero. The agent quotes three markets; a
// seller trades through the BTC bid and the fill drops into the list as
// Maker; volume this epoch rolls past $390,000 and the Pop Ticket count
// rolls from 12 to 13; US500's ask tightens; an ETH fill lands; the frame
// holds. Plays once in view; the poster is that final frame.
//
// What makes it read:
// - The product's own surface: the Pinsider glass card (22px, hairline
//   border, inset light), no browser chrome, cropped off the right and the
//   bottom like a real panel, on the page's dark ground.
// - One lit color per meaning: green for the live pill and the Maker fills,
//   brand purple only for the ticket progress. Everything else is grays.
// - One big number (volume). Every figure is mono with tabular digits, and
//   only the changed digits roll.
// - The fills list moves by the new row's height, so the rows below slide.
//
// Real strings: the markets with their quotes, the two new fills, volume,
// tickets. The rest is placeholder at real line heights.

type S = { btc: number; us500: number; fill1: boolean; fill2: boolean; vol: number; tickets: number }

const initial: S = { btc: 0, us500: 0, fill1: false, fill2: false, vol: 389_976, tickets: 12 }
const poster: S = { btc: 1, us500: 1, fill1: true, fill2: true, vol: 390_025, tickets: 13 }

async function script(a: Act<S>) {
  await a.wait(900)
  a.mark('quote')
  a.put({ btc: 1 })
  await a.wait(1100)
  a.mark('fill')
  a.put({ fill1: true })
  await a.wait(500)
  a.put({ vol: 390_000, tickets: 13 })
  await a.wait(1500)
  a.put({ us500: 1 })
  await a.wait(1000)
  a.mark('fill2')
  a.put({ fill2: true })
  await a.wait(500)
  a.put({ vol: 390_025 })
}

const usd = (n: number) => `$${Math.round(n).toLocaleString('en-US')}`

type Pair = readonly [string, string]
type Mk = { name: string; bid: Pair; ask: Pair; pos: Pair }
const MARKETS: Mk[] = [
  { name: 'BTC', bid: ['61,238', '61,240'], ask: ['61,242', '61,244'], pos: ['$0', '+$24'] },
  { name: 'ETH', bid: ['3,071.2', '3,071.2'], ask: ['3,071.6', '3,071.6'], pos: ['$0', '-$25'] },
  { name: 'US500', bid: ['7,209.4', '7,209.4'], ask: ['7,209.8', '7,209.6'], pos: ['$0', '$0'] },
  { name: 'US100', bid: ['26,271', '26,271'], ask: ['26,275', '26,275'], pos: ['$0', '$0'] },
]

export function PinmakerHero() {
  return (
    <Stage<S>
      width={960}
      height={400}
      compact={{ below: 760, width: 358, height: 470 }}
      theme="dark"
      initial={initial}
      poster={poster}
      play="once"
      script={script}
      className="pmh"
    >
      {(s, _rect, layout) => {
        const compact = layout === 'compact'
        const markets = compact ? MARKETS.slice(0, 2) : MARKETS
        const pick = (m: Mk, k: 'bid' | 'ask' | 'pos') => {
          const changed = m.name === 'BTC' ? s.btc : m.name === 'US500' ? s.us500 : s.fill2 ? 1 : 0
          const pair = m[k]
          if (k === 'pos') {
            const on = m.name === 'BTC' ? s.fill1 : m.name === 'ETH' ? s.fill2 : false
            return on ? pair[1] : pair[0]
          }
          return changed ? pair[1] : pair[0]
        }
        return (
          <div className="pmh-card ss-fade-b">
            <div className="pmh-head">
              <div className="pmh-title">Session</div>
              <Badge tone="success" dot className="pmh-live">Quoting</Badge>
            </div>
            <div className="pmh-grid">
              <div className="pmh-markets">
                <div className="pmh-thead">
                  <span>Market</span>
                  <span className="pmh-num">Bid</span>
                  <span className="pmh-num">Ask</span>
                  {compact ? null : <span className="pmh-num">Position</span>}
                </div>
                {markets.map((m) => (
                  <div key={m.name} className="pmh-mrow">
                    <span className="pmh-mname">
                      <i className="pmh-dot" />
                      {m.name}
                    </span>
                    <span className="pmh-num pmh-mono"><Swapped text={pick(m, 'bid')} /></span>
                    <span className="pmh-num pmh-mono"><Swapped text={pick(m, 'ask')} /></span>
                    {compact ? null : (
                      <span className="pmh-num pmh-mono pmh-pos" data-on={pick(m, 'pos') !== '$0' || undefined}>
                        <Swapped text={pick(m, 'pos')} />
                      </span>
                    )}
                  </div>
                ))}
                {compact ? null : (
                  <div className="pmh-risk">
                    <div className="pmh-risk-line">
                      <span className="pmh-cap">Daily loss limit</span>
                      <span className="pmh-mono pmh-risk-val">$1.20 of $50</span>
                    </div>
                    <div className="pmh-track"><i style={{ width: '2.4%' }} /></div>
                  </div>
                )}
              </div>
              <div className="pmh-side">
                <div className="pmh-stats">
                  <div className="pmh-stat">
                    <span className="pmh-cap">Volume this epoch</span>
                    <Count className="pmh-big" value={s.vol} format={usd} />
                  </div>
                  <div className="pmh-stat pmh-stat--tickets">
                    <span className="pmh-cap">Pop Tickets</span>
                    <Count className="pmh-mid" value={s.tickets} />
                  </div>
                </div>
                <div className="pmh-fills">
                  <span className="pmh-cap">Fills</span>
                  <div className="pmh-list">
                    <Collapse open={s.fill2} reveal="drop">
                      <Fill side="Sell" market="ETH" qty="0.008" px="3,071.6" />
                    </Collapse>
                    <Collapse open={s.fill1} reveal="drop">
                      <Fill side="Buy" market="BTC" qty="0.0004" px="61,240" />
                    </Collapse>
                    {[[96, 70], [84, 62], [104, 66]].map(([a, b], i) => (
                      <div key={i} className="pmh-frow pmh-frow--filler">
                        <span className="pmh-flines">
                          <Bar w={a!} h={8} r={4} tone={2} />
                          <Bar w={b!} h={7} r={3.5} tone={1} />
                        </span>
                        <Bar w={46} h={18} r={6} tone={1} />
                      </div>
                    ))}
                  </div>
                </div>
              </div>
            </div>
          </div>
        )
      }}
    </Stage>
  )
}

// A quote that changes rolls only its changed digits, in a mono cell, so the
// columns never shift.
function Swapped({ text }: { text: string }) {
  return <Roll>{text}</Roll>
}

function Fill({ side, market, qty, px }: { side: 'Buy' | 'Sell'; market: string; qty: string; px: string }) {
  return (
    <div className="pmh-frow">
      <span className="pmh-flines">
        <span className="pmh-ftitle">{side} {market}</span>
        <span className="pmh-fmeta pmh-mono">{qty} at {px}</span>
      </span>
      <Badge tone="success" className="pmh-maker">Maker</Badge>
    </div>
  )
}
