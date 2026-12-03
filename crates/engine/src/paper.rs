//! Paper venue: a simulated PopDEX account driven by live market data, with the queue
//! model from the Phase 2 backtester.
//!
//! - Orders arrive after `order_latency_ms`; events come back after `event_latency_ms`.
//! - Same arrival time: post-only places, then cancels, then takers (PopDEX block order).
//! - Post-only: a bid at or above the ask (or an ask at or below the bid) is rejected.
//! - Queue: joining the best level puts the order behind its displayed size; only trades
//!   at that price move it forward, and the displayed size caps what is ahead. A trade
//!   through the price fills it. Book moves alone never fill (conservative).
//! - Exits: reduce-only market orders fill at the opposite touch, plus slippage when
//!   larger than the displayed size, at the taker fee.

use std::collections::{BTreeMap, HashMap, VecDeque};

use pinmaker_core::oms::{Tx, TxKind};
use pinmaker_popdex::feeds::MarketEvent;
use serde::Serialize;

use crate::session::VenueCheck;
use crate::types::VenueEvent;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct PaperConfig {
    pub order_latency_ms: i64,
    pub event_latency_ms: i64,
    pub maker_rate: f64,
    pub taker_rate: f64,
    pub exit_slippage_bps: f64,
}

impl Default for PaperConfig {
    fn default() -> Self {
        // VIP 0 fees; latencies as measured in Phases 1 and 2
        Self { order_latency_ms: 150, event_latency_ms: 150, maker_rate: 0.000_10, taker_rate: 0.000_32, exit_slippage_bps: 1.0 }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct L1 {
    bid: f64,
    bid_sz: f64,
    ask: f64,
    ask_sz: f64,
}

#[derive(Debug, Clone)]
struct Resting {
    market: String,
    side: i8,
    px: f64,
    remaining: f64,
    queue_ahead: f64,
}

/// What the venue is asked to do. `Taker` is a reduce-only exit; `Market` may open a position.
#[derive(Debug, Clone)]
enum Op {
    Place { oid: u64, market: String, side: i8, px: f64, sz: f64 },
    Cancel { oids: Vec<u64> },
    CancelAll,
    Taker { market: String, side: i8, size: f64 },
    Market { market: String, side: i8, size: f64 },
}

impl Op {
    fn priority(&self) -> u8 {
        match self {
            Self::Place { .. } => 0,
            Self::Cancel { .. } | Self::CancelAll => 1,
            Self::Taker { .. } | Self::Market { .. } => 2,
        }
    }
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct PaperStats {
    pub accepted: u64,
    pub rejected_post_only: u64,
    pub cancelled: u64,
    pub maker_fills: u64,
    pub trade_through_fills: u64,
    pub taker_fills: u64,
}

#[derive(Debug)]
pub struct PaperVenue {
    pub cfg: PaperConfig,
    books: HashMap<String, L1>,
    inflight: Vec<(i64, u8, u64, Op)>,
    resting: BTreeMap<u64, Resting>,
    positions: BTreeMap<String, f64>,
    outbox: VecDeque<(i64, VenueEvent)>,
    session: i64,
    seq: u64,
    exec_seq: u64,
    pub stats: PaperStats,
}

const EPS: f64 = 1e-9;

impl PaperVenue {
    pub fn new(session: i64, cfg: PaperConfig) -> Self {
        Self {
            cfg,
            books: HashMap::new(),
            inflight: Vec::new(),
            resting: BTreeMap::new(),
            positions: BTreeMap::new(),
            outbox: VecDeque::new(),
            session,
            seq: 0,
            exec_seq: 0,
            stats: PaperStats::default(),
        }
    }

    fn push_op(&mut self, arrive_ms: i64, op: Op) {
        self.seq += 1;
        self.inflight.push((arrive_ms, op.priority(), self.seq, op));
        self.inflight.sort_by_key(|(t, p, s, _)| (*t, *p, *s));
    }

    pub fn submit(&mut self, now_ms: i64, tx: &Tx) {
        let at = now_ms + self.cfg.order_latency_ms;
        match tx.kind {
            TxKind::Place => {
                let market = tx.market.clone().unwrap_or_default();
                for &(oid, side, px, sz) in &tx.places {
                    self.push_op(at, Op::Place { oid, market: market.clone(), side, px, sz });
                }
            }
            TxKind::Cancel => self.push_op(at, Op::Cancel { oids: tx.cancels.clone() }),
            TxKind::CancelAll => self.push_op(at, Op::CancelAll),
            TxKind::Taker => {
                if let (Some(market), Some((side, size))) = (tx.market.clone(), tx.taker) {
                    self.push_op(at, Op::Taker { market, side, size });
                }
            }
            TxKind::Market => {
                if let (Some(market), Some((side, size))) = (tx.market.clone(), tx.taker) {
                    self.push_op(at, Op::Market { market, side, size });
                }
            }
        }
    }

    fn emit(&mut self, t_ms: i64, ev: VenueEvent) {
        self.outbox.push_back((t_ms + self.cfg.event_latency_ms, ev));
    }

    #[allow(clippy::too_many_arguments)]
    fn fill(&mut self, t_ms: i64, oid: Option<u64>, market: &str, side: i8, px: f64, qty: f64, maker: bool) {
        self.exec_seq += 1;
        let fee = px * qty * if maker { self.cfg.maker_rate } else { self.cfg.taker_rate };
        let pos = self.positions.entry(market.to_string()).or_insert(0.0);
        *pos += f64::from(side) * qty;
        let pos = *pos;
        let exec_id = format!("paper-{}-{}", self.session, self.exec_seq);
        self.emit(t_ms, VenueEvent::Filled { oid, exec_id, market: market.to_string(), side, px, qty, fee, maker, ts_ms: t_ms });
        self.emit(t_ms, VenueEvent::Position { market: market.to_string(), qty: pos });
    }

    /// Processes orders that have reached the venue by `now_ms`.
    pub fn advance(&mut self, now_ms: i64) {
        while self.inflight.first().is_some_and(|(t, ..)| *t <= now_ms) {
            let (t, _, _, op) = self.inflight.remove(0);
            self.arrive(t, op);
        }
    }

    fn arrive(&mut self, t: i64, op: Op) {
        match op {
            Op::Place { oid, market, side, px, sz } => {
                let Some(b) = self.books.get(&market).copied() else {
                    self.emit(t, VenueEvent::Rejected { oid, reason: "no book".into() });
                    return;
                };
                let crosses = if side > 0 { px >= b.ask - EPS } else { px <= b.bid + EPS };
                if crosses {
                    self.stats.rejected_post_only += 1;
                    self.emit(t, VenueEvent::Rejected { oid, reason: "PostOnlyWouldTrade".into() });
                    return;
                }
                let (best, best_sz) = if side > 0 { (b.bid, b.bid_sz) } else { (b.ask, b.ask_sz) };
                let better = if side > 0 { px > best + EPS } else { px < best - EPS };
                let queue_ahead = if better {
                    0.0
                } else if (px - best).abs() <= EPS {
                    best_sz
                } else {
                    f64::INFINITY // behind the touch; depth unknown with L1 data
                };
                self.stats.accepted += 1;
                self.resting.insert(oid, Resting { market, side, px, remaining: sz, queue_ahead });
                self.emit(t, VenueEvent::Accepted { oid });
            }
            Op::Cancel { oids } => {
                for oid in oids {
                    if self.resting.remove(&oid).is_some() {
                        self.stats.cancelled += 1;
                        self.emit(t, VenueEvent::Cancelled { oid });
                    }
                }
            }
            Op::CancelAll => {
                let all: Vec<u64> = self.resting.keys().copied().collect();
                for oid in all {
                    self.resting.remove(&oid);
                    self.stats.cancelled += 1;
                    self.emit(t, VenueEvent::Cancelled { oid });
                }
            }
            Op::Market { market, side, size } => {
                let Some(b) = self.books.get(&market).copied() else { return };
                let (touch, touch_sz) = if side > 0 { (b.ask, b.ask_sz) } else { (b.bid, b.bid_sz) };
                let slip = if size > touch_sz { self.cfg.exit_slippage_bps / 1e4 } else { 0.0 };
                let px = touch * (1.0 + f64::from(side) * slip);
                self.stats.taker_fills += 1;
                self.fill(t, None, &market, side, px, size, false);
            }
            Op::Taker { market, side, size } => {
                // reduce-only: never more than the position, never opening the other way
                let pos = self.positions.get(&market).copied().unwrap_or(0.0);
                let qty = if f64::from(side) * pos < 0.0 { size.min(pos.abs()) } else { 0.0 };
                let Some(b) = self.books.get(&market).copied() else { return };
                if qty <= EPS {
                    return;
                }
                let (touch, touch_sz) = if side > 0 { (b.ask, b.ask_sz) } else { (b.bid, b.bid_sz) };
                let slip = if qty > touch_sz { self.cfg.exit_slippage_bps / 1e4 } else { 0.0 };
                let px = touch * (1.0 + f64::from(side) * slip);
                self.stats.taker_fills += 1;
                self.fill(t, None, &market, side, px, qty, false);
            }
        }
    }

    pub fn on_market(&mut self, ev: &MarketEvent) {
        match ev {
            MarketEvent::Book { market, recv_ms, best_bid, bid_sz, best_ask, ask_sz, .. } => {
                self.advance(*recv_ms);
                self.books.insert(market.clone(), L1 { bid: *best_bid, bid_sz: *bid_sz, ask: *best_ask, ask_sz: *ask_sz });
                for o in self.resting.values_mut().filter(|o| &o.market == market) {
                    let (best, best_sz) = if o.side > 0 { (*best_bid, *bid_sz) } else { (*best_ask, *ask_sz) };
                    let ahead_of_touch = if o.side > 0 { o.px > best + EPS } else { o.px < best - EPS };
                    if ahead_of_touch {
                        o.queue_ahead = 0.0;
                    } else if (o.px - best).abs() <= EPS {
                        o.queue_ahead = o.queue_ahead.min(best_sz);
                    }
                }
            }
            MarketEvent::Trade { market, recv_ms, px, sz, side, .. } => {
                self.advance(*recv_ms);
                // a buy aggressor lifts asks, a sell aggressor hits bids
                let hit: Vec<u64> = self.resting.iter().filter(|(_, o)| &o.market == market && o.side == -*side).map(|(k, _)| *k).collect();
                for oid in hit {
                    let o = self.resting.get_mut(&oid).expect("listed");
                    let through = if o.side < 0 { *px > o.px + EPS } else { *px < o.px - EPS };
                    let at = (*px - o.px).abs() <= EPS;
                    let qty = if through {
                        o.remaining.min(*sz)
                    } else if at {
                        o.queue_ahead -= *sz;
                        if o.queue_ahead < 0.0 {
                            let q = o.remaining.min(-o.queue_ahead);
                            o.queue_ahead = 0.0;
                            q
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    };
                    if qty <= EPS {
                        continue;
                    }
                    let (mk, side_o, px_o) = (o.market.clone(), o.side, o.px);
                    o.remaining -= qty;
                    let done = o.remaining <= EPS;
                    if done {
                        self.resting.remove(&oid);
                    }
                    if through {
                        self.stats.trade_through_fills += 1;
                    }
                    self.stats.maker_fills += 1;
                    self.fill(*recv_ms, Some(oid), &mk, side_o, px_o, qty, true);
                }
            }
            _ => {}
        }
    }

    /// Events the session should have received by `now_ms`.
    pub fn poll(&mut self, now_ms: i64) -> Vec<VenueEvent> {
        self.advance(now_ms);
        let mut out = Vec::new();
        while self.outbox.front().is_some_and(|(t, _)| *t <= now_ms) {
            out.push(self.outbox.pop_front().expect("checked").1);
        }
        out
    }

    /// Venue truth for the stop check.
    pub fn check(&self) -> VenueCheck {
        let inflight_places = self.inflight.iter().filter(|(.., op)| matches!(op, Op::Place { .. })).count();
        VenueCheck { open_orders: self.resting.len() + inflight_places, positions: self.positions.iter().map(|(m, q)| (m.clone(), *q)).collect() }
    }

    pub fn resting_count(&self) -> usize {
        self.resting.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(t: i64, bid: f64, bsz: f64, ask: f64, asz: f64) -> MarketEvent {
        MarketEvent::Book { market: "BTC".into(), recv_ms: t, block_ts_ms: None, block: None, best_bid: bid, bid_sz: bsz, best_ask: ask, ask_sz: asz }
    }
    fn trade(t: i64, px: f64, sz: f64, side: i8) -> MarketEvent {
        MarketEvent::Trade { market: "BTC".into(), recv_ms: t, block_ts_ms: None, exec_id: t as u64, px, sz, side }
    }
    fn place(oid: u64, side: i8, px: f64, sz: f64) -> Tx {
        Tx { kind: TxKind::Place, market: Some("BTC".into()), send_ms: 0, places: vec![(oid, side, px, sz)], cancels: vec![], taker: None }
    }
    fn venue() -> PaperVenue {
        PaperVenue::new(1, PaperConfig { order_latency_ms: 100, event_latency_ms: 50, ..Default::default() })
    }

    #[test]
    fn post_only_rejects_and_queue_position_fills_only_after_the_queue_trades() {
        let mut v = venue();
        v.on_market(&book(0, 100.0, 2.0, 101.0, 2.0));
        v.submit(0, &place(1, 1, 101.0, 1.0)); // would cross
        v.submit(0, &place(2, 1, 100.0, 1.0)); // joins 2.0 at the bid
        assert!(v.poll(100).is_empty(), "events lag the arrival");
        let ev = v.poll(150);
        assert_eq!(ev, vec![VenueEvent::Rejected { oid: 1, reason: "PostOnlyWouldTrade".into() }, VenueEvent::Accepted { oid: 2 }]);
        v.on_market(&trade(200, 100.0, 1.5, -1)); // 0.5 still ahead of us
        assert!(v.poll(300).is_empty());
        v.on_market(&trade(400, 100.0, 1.0, -1)); // 0.5 fills us
        let ev = v.poll(500);
        assert!(
            matches!(&ev[0], VenueEvent::Filled { oid: Some(2), qty, maker: true, fee, .. } if (*qty - 0.5).abs() < 1e-12 && (*fee - 100.0 * 0.5 * 1e-4).abs() < 1e-12),
            "{ev:?}"
        );
        assert!(matches!(&ev[1], VenueEvent::Position { qty, .. } if (*qty - 0.5).abs() < 1e-12));
        // a trade through the price fills the rest
        v.on_market(&trade(600, 99.0, 3.0, -1));
        assert!(matches!(&v.poll(700)[0], VenueEvent::Filled { qty, .. } if (*qty - 0.5).abs() < 1e-12));
        assert_eq!(v.resting_count(), 0);
        assert_eq!(v.stats.trade_through_fills, 1);
    }

    #[test]
    fn displayed_size_caps_the_queue_and_book_moves_never_fill() {
        let mut v = venue();
        v.on_market(&book(0, 100.0, 5.0, 101.0, 1.0));
        v.submit(0, &place(1, -1, 101.0, 1.0)); // behind 1.0 on the ask
        v.poll(150);
        v.on_market(&book(200, 100.0, 5.0, 101.0, 0.2)); // size ahead cancelled down to 0.2
        v.on_market(&book(250, 100.0, 5.0, 100.5, 1.0)); // someone improves; we are behind, no fill
        v.on_market(&trade(300, 101.0, 0.5, 1)); // a buy at our price after the queue of 0.2
        let fills: Vec<_> = v.poll(400).into_iter().filter(|e| matches!(e, VenueEvent::Filled { .. })).collect();
        assert!(matches!(&fills[..], [VenueEvent::Filled { qty, side: -1, .. }] if (*qty - 0.3).abs() < 1e-12), "{fills:?}");
    }

    #[test]
    fn cancels_beat_takers_and_reduce_only_never_flips() {
        let mut v = venue();
        v.on_market(&book(0, 100.0, 1.0, 101.0, 1.0));
        v.submit(0, &place(1, 1, 100.0, 1.0));
        v.on_market(&trade(150, 99.0, 1.0, -1)); // fills: long 1.0
        assert_eq!(v.check().positions, vec![("BTC".into(), 1.0)]);
        // an exit for more than the position closes only the position
        let exit = Tx { kind: TxKind::Taker, market: Some("BTC".into()), send_ms: 200, places: vec![], cancels: vec![], taker: Some((-1, 5.0)) };
        v.submit(200, &exit);
        v.poll(400);
        let c = v.check();
        assert_eq!((c.open_orders, c.positions.clone()), (0, vec![("BTC".into(), 0.0)]));
        assert_eq!(v.stats.taker_fills, 1);
        // a second exit with no position does nothing
        v.submit(500, &exit);
        assert!(v.poll(700).is_empty());
    }

    #[test]
    fn market_orders_open_positions_at_the_touch() {
        let mut v = venue();
        v.on_market(&book(0, 100.0, 1.0, 101.0, 1.0));
        let buy = Tx { kind: TxKind::Market, market: Some("BTC".into()), send_ms: 0, places: vec![], cancels: vec![], taker: Some((1, 0.5)) };
        v.submit(0, &buy);
        let ev = v.poll(200);
        assert!(matches!(&ev[0], VenueEvent::Filled { oid: None, side: 1, px, qty, maker: false, .. } if *px == 101.0 && (*qty - 0.5).abs() < 1e-12), "{ev:?}");
        // larger than the displayed size: one step of slippage
        let sell = Tx { kind: TxKind::Market, market: Some("BTC".into()), send_ms: 300, places: vec![], cancels: vec![], taker: Some((-1, 2.0)) };
        v.submit(300, &sell);
        let ev = v.poll(500);
        assert!(matches!(&ev[0], VenueEvent::Filled { px, .. } if (*px - 100.0 * (1.0 - 1e-4)).abs() < 1e-9), "{ev:?}");
        assert_eq!(v.check().positions, vec![("BTC".into(), -1.5)], "a market order may flip the position");
    }

    #[test]
    fn same_arrival_places_then_cancels() {
        let mut v = venue();
        v.on_market(&book(0, 100.0, 1.0, 101.0, 1.0));
        v.submit(0, &place(1, 1, 100.0, 1.0));
        v.submit(0, &Tx { kind: TxKind::CancelAll, market: None, send_ms: 0, places: vec![], cancels: vec![], taker: None });
        let ev = v.poll(200);
        assert_eq!(ev, vec![VenueEvent::Accepted { oid: 1 }, VenueEvent::Cancelled { oid: 1 }]);
        assert_eq!(v.check().open_orders, 0);
    }
}
