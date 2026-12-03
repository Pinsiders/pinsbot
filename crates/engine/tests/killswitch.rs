//! Session + paper venue + scheduler, stepped on a synthetic clock: quoting, fills, the
//! kill switch (user stop, loss limit, divergence, feed silence), the verified-flat stop,
//! and pauses for closed sessions and a missing reference.

use std::path::Path;

use pinmaker_core::oms::TxKind;
use pinmaker_engine::EngineConfig;
use pinmaker_engine::paper::{PaperConfig, PaperVenue};
use pinmaker_engine::scheduler::{Scheduler, SchedulerConfig};
use pinmaker_engine::session::{Action, SessionCore, SessionState, VenueCheck};
use pinmaker_engine::types::{SessionConfig, SessionMode};
use pinmaker_popdex::feeds::MarketEvent;

const W: &str = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8";
/// Tuesday 2026-11-24 15:00 UTC: US index perps open.
const T0: i64 = 1_795_532_400_000;

fn engine_cfg() -> EngineConfig {
    EngineConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap()
}

fn plan(markets: &[&str], margin: f64) -> SessionConfig {
    SessionConfig {
        markets: markets.iter().map(|s| s.to_string()).collect(),
        margin_usd: margin,
        leverage: 3,
        order_usd: 25.0,
        daily_loss_limit_pct: 5.0,
        mode: SessionMode::Paper,
        target_volume_usd: None,
        origin: Default::default(),
        kind: Default::default(),
    }
}

struct Sim {
    core: SessionCore,
    venue: PaperVenue,
    sched: Scheduler,
    now: i64,
    log: Vec<Action>,
    sent: Vec<TxKind>,
}

impl Sim {
    fn new(markets: &[&str], margin: f64, t0: i64) -> Self {
        let cfg = engine_cfg();
        let core = SessionCore::new(1, W, plan(markets, margin), &cfg, t0);
        let venue = PaperVenue::new(1, PaperConfig { order_latency_ms: 100, event_latency_ms: 50, ..Default::default() });
        Self { core, venue, sched: Scheduler::new(SchedulerConfig::default()), now: t0, log: vec![], sent: vec![] }
    }

    fn market(&mut self, ev: MarketEvent) {
        self.venue.on_market(&ev);
        self.core.on_market(&ev);
    }

    fn book(&mut self, m: &str, bid: f64, ask: f64) {
        let ev =
            MarketEvent::Book { market: m.into(), recv_ms: self.now, block_ts_ms: None, block: None, best_bid: bid, bid_sz: 0.5, best_ask: ask, ask_sz: 0.5 };
        self.market(ev);
    }

    fn trade(&mut self, m: &str, px: f64, sz: f64, side: i8) {
        let ev = MarketEvent::Trade { market: m.into(), recv_ms: self.now, block_ts_ms: None, exec_id: self.now as u64, px, sz, side };
        self.market(ev);
    }

    fn apply(&mut self, acts: Vec<Action>) {
        let mut work = acts;
        while !work.is_empty() {
            let mut next = vec![];
            for a in work {
                match &a {
                    Action::Tx(tx) => self.sched.enqueue(1, self.now, tx.clone()),
                    Action::Verify => next.extend(self.core.on_verify(self.now, &self.venue.check())),
                    _ => {}
                }
                self.log.push(a);
            }
            work = next;
        }
    }

    /// Advance the clock in 50 ms ticks, exactly as the runtime does.
    fn run(&mut self, ms: i64) {
        let end = self.now + ms;
        while self.now < end {
            self.now += 50;
            for ev in self.venue.poll(self.now) {
                let acts = self.core.on_venue(&ev);
                self.apply(acts);
            }
            let can_send = !self.sched.backed_up(1);
            let acts = self.core.tick(self.now, can_send);
            self.apply(acts);
            while let Some(q) = self.sched.next(self.now) {
                self.sent.push(q.tx.kind);
                self.venue.submit(self.now, &q.tx);
            }
            for (_, oids) in self.sched.take_dropped() {
                self.core.on_dropped(&oids);
            }
        }
    }

    fn states(&self) -> Vec<SessionState> {
        self.log.iter().filter_map(|a| if let Action::State { state, .. } = a { Some(*state) } else { None }).collect()
    }
}

#[test]
fn quotes_fill_and_a_user_stop_ends_flat_and_verified() {
    let mut s = Sim::new(&["BTCUSDT"], 1_000.0, T0);
    s.book("BTCUSDT", 61_000.0, 61_002.0);
    s.run(300);
    assert_eq!(s.core.state, SessionState::Quoting);
    let snap = s.core.snapshot(s.now);
    let (bid, ask) = (snap.markets[0].bid.expect("bid quoted"), snap.markets[0].ask.expect("ask quoted"));
    assert!(bid.0 < ask.0 && bid.0 <= 61_000.0 && ask.0 >= 61_002.0, "post-only at or behind the touch: {bid:?} {ask:?}");
    assert!((bid.1 - 0.0004).abs() < 1e-12, "$25 at 61k rounds to 0.0004 BTC");
    // a seller trades through our bid
    s.trade("BTCUSDT", bid.0 - 5.0, 1.0, -1);
    s.run(300);
    assert!(s.core.position("BTCUSDT") > 0.0);
    let fills = s.log.iter().filter(|a| matches!(a, Action::Fill(_))).count();
    assert_eq!(fills, 1);
    // user stop: cancel everything, sell the position at the bid, check the venue
    let acts = s.core.request_stop(s.now, "user stop", true);
    s.apply(acts);
    s.run(2_000);
    assert_eq!(s.core.state, SessionState::Stopped, "{:?}", s.states());
    assert_eq!(s.states(), vec![SessionState::Quoting, SessionState::Stopping, SessionState::Flattening, SessionState::Verifying, SessionState::Stopped]);
    let check = s.venue.check();
    assert_eq!(check.open_orders, 0);
    assert!(check.positions.iter().all(|(_, q)| q.abs() < 1e-12));
    let snap = s.core.snapshot(s.now);
    assert!(snap.flat_verified);
    assert_eq!(snap.totals.fills, 2);
    assert!(snap.totals.maker_share > 0.4 && snap.totals.maker_share < 0.6, "one maker fill, one taker exit");
    assert!(s.sent.contains(&TxKind::CancelAll) && s.sent.contains(&TxKind::Taker));
    // nothing is sent after the stop
    let n = s.sent.len();
    s.run(2_000);
    assert_eq!(s.sent.len(), n);
}

#[test]
fn loss_limit_trips_the_kill_switch() {
    // $100 margin, 5% limit = $5; hold $24 of BTC and let the price fall 25%
    let mut s = Sim::new(&["BTCUSDT"], 100.0, T0);
    s.book("BTCUSDT", 61_000.0, 61_002.0);
    s.run(300);
    let bid = s.core.snapshot(s.now).markets[0].bid.unwrap();
    s.trade("BTCUSDT", bid.0 - 5.0, 1.0, -1);
    s.run(300);
    assert!(s.core.position("BTCUSDT") > 0.0);
    s.book("BTCUSDT", 45_000.0, 45_002.0);
    s.run(2_000);
    assert_eq!(s.core.state, SessionState::Stopped);
    let snap = s.core.snapshot(s.now);
    assert!(snap.reason.contains("loss limit"), "{}", snap.reason);
    assert!(snap.risk.tripped.is_some() && snap.flat_verified);
    assert!(s.log.iter().any(|a| matches!(a, Action::Audit { kind: "risk.trip", .. })));
}

#[test]
fn mark_index_divergence_and_feed_silence_trip_it_too() {
    let mut s = Sim::new(&["ETHUSDT"], 1_000.0, T0);
    s.book("ETHUSDT", 3_000.0, 3_000.2);
    s.run(200);
    s.market(MarketEvent::Ticker { market: "ETHUSDT".into(), recv_ms: s.now, mark: Some(3_030.0), index: Some(3_000.0), funding_rate: None });
    s.run(500);
    assert!(s.core.state.is_final());
    assert!(s.core.snapshot(s.now).reason.contains("divergence"));
}

#[test]
fn a_dark_feed_pauses_its_market_and_trips_only_while_exposed() {
    // flat: after 3 s of silence the market's quotes are cancelled, the session keeps going
    let mut s = Sim::new(&["ETHUSDT"], 1_000.0, T0);
    s.book("ETHUSDT", 3_000.0, 3_000.2);
    s.run(1_000);
    assert!(s.core.snapshot(s.now).markets[0].bid.is_some());
    s.run(12_000);
    let snap = s.core.snapshot(s.now);
    assert_eq!((s.core.state, snap.markets[0].status.as_str()), (SessionState::Quoting, "feed_down"), "{}", snap.reason);
    assert_eq!(snap.open_orders, 0, "quotes pulled while blind");
    // data returns: quoting resumes
    s.book("ETHUSDT", 3_000.0, 3_000.2);
    s.run(500);
    let snap = s.core.snapshot(s.now);
    assert_eq!(snap.markets[0].status, "quoting");
    assert!(snap.markets[0].bid.is_some());

    // holding a position: 10 s dark trips the kill switch and flattens
    let mut s = Sim::new(&["ETHUSDT"], 1_000.0, T0);
    s.book("ETHUSDT", 3_000.0, 3_000.2);
    s.run(300);
    let bid = s.core.snapshot(s.now).markets[0].bid.unwrap();
    s.trade("ETHUSDT", bid.0 - 0.5, 1.0, -1);
    s.run(300);
    assert!(s.core.position("ETHUSDT") > 0.0);
    s.run(11_000);
    let snap = s.core.snapshot(s.now);
    assert!(snap.reason.contains("feed silent"), "{}", snap.reason);
    assert_eq!(s.core.state, SessionState::Stopped);
    assert!(snap.flat_verified);
}

#[test]
fn tickers_keep_a_quiet_book_alive() {
    // a thin market whose top of book does not change, but whose feed is healthy
    let mut s = Sim::new(&["ETHUSDT"], 1_000.0, T0);
    s.book("ETHUSDT", 3_000.0, 3_000.2);
    for _ in 0..30 {
        s.run(1_000);
        let now = s.now;
        s.market(MarketEvent::Ticker { market: "ETHUSDT".into(), recv_ms: now, mark: Some(3_000.1), index: Some(3_000.1), funding_rate: None });
    }
    let snap = s.core.snapshot(s.now);
    assert_eq!((s.core.state, snap.markets[0].status.as_str()), (SessionState::Quoting, "quoting"));
}

#[test]
fn a_venue_that_stays_unflat_ends_in_needs_attention() {
    let cfg = engine_cfg();
    let mut core = SessionCore::new(9, W, plan(&["BTCUSDT"], 1_000.0), &cfg, T0);
    let mut t = T0;
    core.tick(t, true);
    core.request_stop(t, "user stop", true);
    let stuck = VenueCheck { open_orders: 1, positions: vec![("BTCUSDT".into(), 0.001)] };
    for attempt in 1..=3 {
        // walk the state machine to Verifying without any venue progress
        for _ in 0..400 {
            t += 50;
            core.tick(t, true);
            if core.state == SessionState::Verifying {
                break;
            }
        }
        assert_eq!(core.state, SessionState::Verifying, "attempt {attempt}");
        let acts = core.on_verify(t, &stuck);
        if attempt < 3 {
            assert_eq!(core.state, SessionState::Stopping);
            // the venue's position is now the session's belief, so the retry closes it
            assert!((core.position("BTCUSDT") - 0.001).abs() < 1e-12);
        } else {
            assert_eq!(core.state, SessionState::NeedsAttention);
            assert!(acts.iter().any(|a| matches!(a, Action::Audit { kind: "session.needs_attention", .. })));
        }
    }
}

#[test]
fn closed_sessions_and_a_missing_reference_pause_us_indices() {
    // Saturday 2026-11-28 15:00 UTC: closed all day
    let sat = 1_795_878_000_000;
    let mut s = Sim::new(&["US500USDT", "BTCUSDT"], 1_000.0, sat);
    s.core.on_ref_status("tradingview:SP:SPX", true);
    s.book("US500USDT", 7_250.0, 7_250.2);
    s.book("BTCUSDT", 61_000.0, 61_002.0);
    s.run(300);
    let snap = s.core.snapshot(s.now);
    assert_eq!(snap.markets[0].status, "closed_session");
    assert!(snap.markets[0].bid.is_none() && snap.markets[0].ask.is_none());
    assert_eq!(snap.markets[1].status, "quoting");
    assert!(snap.markets[1].bid.is_some(), "crypto keeps quoting at weekends");
    assert_eq!(s.core.state, SessionState::Quoting, "a quiet closed market is not a feed failure");

    // open session, but the TradingView reference is down: US500 pauses
    let mut s = Sim::new(&["US500USDT"], 1_000.0, T0);
    s.book("US500USDT", 7_250.0, 7_250.2);
    s.run(300);
    assert_eq!(s.core.snapshot(s.now).markets[0].status, "reference_down");
    assert!(s.sent.is_empty());
    s.core.on_ref_status("tradingview:SP:SPX", true);
    s.run(300);
    let snap = s.core.snapshot(s.now);
    assert_eq!(snap.markets[0].status, "quoting");
    assert!(snap.markets[0].bid.is_some());
}

#[test]
fn requotes_follow_the_book_inside_the_budget() {
    let mut s = Sim::new(&["BTCUSDT"], 1_000.0, T0);
    let mut px = 61_000.0;
    for _ in 0..120 {
        px += 4.0; // more than the 3-tick hysteresis each time
        s.book("BTCUSDT", px, px + 2.0);
        s.run(500);
    }
    // 60 s of a market that moves every 500 ms: every move needs a cancel and a place, but
    // the session never sends more than the per-user budget allows
    assert!(s.sent.len() <= 60 + 2, "sent {}", s.sent.len());
    assert!(s.sent.len() >= 40, "still requoting: sent {}", s.sent.len());
    let snap = s.core.snapshot(s.now);
    let bid = snap.markets[0].bid;
    assert!(bid.is_none_or(|b| px - b.0 < 20.0), "quotes track the market: {bid:?} vs {px}");
    assert!(s.sched.stats.dropped_stale + s.sched.stats.annihilated < 200);
}

#[test]
fn a_volume_target_stops_the_session_flat_and_verified() {
    let cfg = engine_cfg();
    let mut p = plan(&["BTCUSDT"], 1_000.0);
    p.target_volume_usd = Some(100.0);
    let core = SessionCore::new(1, W, p, &cfg, T0);
    let venue = PaperVenue::new(1, PaperConfig { order_latency_ms: 100, event_latency_ms: 50, ..Default::default() });
    let mut s = Sim { core, venue, sched: Scheduler::new(SchedulerConfig::default()), now: T0, log: vec![], sent: vec![] };
    s.book("BTCUSDT", 61_000.0, 61_002.0);
    s.run(300);
    // sellers and buyers trade through our quotes in turn: about $24 a fill
    for i in 0..12 {
        if s.core.state != SessionState::Quoting {
            break;
        }
        let snap = s.core.snapshot(s.now);
        if i % 2 == 0 {
            if let Some((px, _)) = snap.markets[0].bid {
                s.trade("BTCUSDT", px - 5.0, 1.0, -1);
            }
        } else if let Some((px, _)) = snap.markets[0].ask {
            s.trade("BTCUSDT", px + 5.0, 1.0, 1);
        }
        s.run(600);
    }
    s.run(3_000);
    let snap = s.core.snapshot(s.now);
    assert_eq!(s.core.state, SessionState::Stopped, "{}", snap.reason);
    assert_eq!(snap.reason, "volume target reached");
    assert!(snap.totals.volume_usd >= 100.0 && snap.flat_verified);
    assert!(s.log.iter().any(|a| matches!(a, Action::Audit { kind: "session.target_reached", .. })));
    // a target outside the allowed range is refused up front
    let mut bad = plan(&["BTCUSDT"], 1_000.0);
    bad.target_volume_usd = Some(5.0);
    assert!(bad.validate(&cfg).is_err());
}
