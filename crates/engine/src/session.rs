//! One user's session: the strategy core, the order manager, the risk guard and the
//! stop procedure, with no IO. The runtime feeds it market data and venue events and
//! carries out the actions it returns.
//!
//! Stop (user, loss limit, feed loss, divergence, position cap):
//!   Stopping   cancel everything (one cancelAllOrders), wait for the venue to confirm
//!   Flattening close what is left with reduce-only market orders
//!   Verifying  ask the venue itself for open orders and positions
//!   Stopped    only when the venue shows no orders and no position; after three failed
//!              attempts the session is marked NeedsAttention instead.

use std::collections::{BTreeMap, HashMap, HashSet};

use pinmaker_core::oms::{OrderManager, OrderState, Tx, TxBudget};
use pinmaker_core::risk::{RiskGuard, RiskLimits};
use pinmaker_core::{MakerStrategy, Quotes, StrategyParams};
use pinmaker_popdex::feeds::MarketEvent;
use pinmaker_store::FillRecord;
use serde::Serialize;
use serde_json::{Value, json};

use crate::config::EngineConfig;
use crate::stats::{Stats, Totals};
use crate::types::{SessionConfig, SessionMode, VenueEvent};

pub const CANCEL_CONFIRM_MS: i64 = 5_000;
/// A market with no feed message for this long stops quoting until data returns.
pub const FEED_PAUSE_MS: i64 = 3_000;
pub const EXIT_CONFIRM_MS: i64 = 5_000;
pub const MAX_VERIFY_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Starting,
    Quoting,
    Stopping,
    Flattening,
    Verifying,
    Stopped,
    NeedsAttention,
}

impl SessionState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Quoting => "quoting",
            Self::Stopping => "stopping",
            Self::Flattening => "flattening",
            Self::Verifying => "verifying",
            Self::Stopped => "stopped",
            Self::NeedsAttention => "needs_attention",
        }
    }
    pub fn is_final(self) -> bool {
        matches!(self, Self::Stopped | Self::NeedsAttention)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Tx(Tx),
    /// Live only: set the account's leverage on a market before quoting.
    SetLeverage {
        market: String,
        leverage: u8,
    },
    Fill(FillRecord),
    Markout {
        exec_id: String,
        markout_usd: f64,
    },
    /// Ask the venue for open orders and positions (answer with `on_verify`).
    Verify,
    State {
        state: SessionState,
        reason: String,
    },
    Audit {
        kind: &'static str,
        detail: Value,
    },
}

/// Venue truth used to confirm a stop.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VenueCheck {
    pub open_orders: usize,
    /// (market, signed base quantity)
    pub positions: Vec<(String, f64)>,
}

#[derive(Debug, Clone)]
struct StopPlan {
    reason: String,
    flatten: bool,
    cancel_sent_ms: Option<i64>,
    exit_sent_ms: Option<i64>,
    verify_attempts: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct MarketView {
    pub market: String,
    pub status: String,
    pub mid: Option<f64>,
    pub position: f64,
    pub position_usd: f64,
    pub bid: Option<(f64, f64)>,
    pub ask: Option<(f64, f64)>,
    pub fills: u64,
    pub volume_usd: f64,
    pub fees_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RiskView {
    pub max_loss_usd: f64,
    pub loss_used_pct: f64,
    pub max_position_usd: f64,
    pub tripped: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionSnapshot {
    pub id: i64,
    pub wallet: String,
    pub mode: SessionMode,
    pub state: SessionState,
    pub reason: String,
    pub started_ms: i64,
    pub updated_ms: i64,
    pub config: SessionConfig,
    pub markets: Vec<MarketView>,
    pub totals: Totals,
    pub risk: RiskView,
    pub open_orders: usize,
    pub txs: u64,
    pub flat_verified: bool,
}

pub struct SessionCore {
    pub id: i64,
    pub wallet: String,
    pub mode: SessionMode,
    pub cfg: SessionConfig,
    strat: MakerStrategy,
    pub oms: OrderManager,
    risk: RiskGuard,
    pub state: SessionState,
    reason: String,
    stop: Option<StopPlan>,
    started_ms: i64,
    updated_ms: i64,
    stats: Stats,
    marks: HashMap<String, (Option<f64>, Option<f64>)>,
    feed_connected: HashMap<String, bool>,
    /// Last message of any kind (book, trade, ticker) per market.
    last_msg_ms: HashMap<String, i64>,
    venue_connected: bool,
    refs: HashMap<String, String>,
    ref_connected: HashMap<String, bool>,
    session_open: HashMap<String, Box<dyn Fn(i64) -> bool + Send + Sync>>,
    lots: HashMap<String, f64>,
    seen_exec: HashSet<String>,
    venue_positions: BTreeMap<String, f64>,
    flat_verified: bool,
}

impl SessionCore {
    pub fn new(id: i64, wallet: &str, cfg: SessionConfig, engine: &EngineConfig, now_ms: i64) -> Self {
        let params = StrategyParams { order_usd: cfg.order_usd, qmax_usd: cfg.qmax_usd(), ..StrategyParams::pinmaker_v1() };
        let specs: Vec<(&str, pinmaker_core::MarketSpec)> = cfg.markets.iter().map(|m| (m.as_str(), engine.markets[m].spec())).collect();
        let mut tradeable = HashMap::new();
        let mut session_open = HashMap::new();
        for m in &cfg.markets {
            if let Some(f) = engine.tradeable_fn(m) {
                tradeable.insert(m.clone(), f);
            }
            if let Some(f) = engine.tradeable_fn(m) {
                session_open.insert(m.clone(), f);
            }
        }
        let refs: HashMap<String, String> = cfg.markets.iter().filter_map(|m| Some((m.clone(), engine.markets[m].reference.clone()?))).collect();
        let strat = MakerStrategy::new(params.clone(), &specs, tradeable, HashMap::new(), refs.clone());
        let ticks = cfg.markets.iter().map(|m| (m.clone(), engine.markets[m].tick)).collect();
        // The global scheduler enforces the per-IP and per-user transaction limits, so the
        // session's own budget only guards against runaway loops.
        let oms = OrderManager::new(TxBudget::new(600), ticks, params.requote_ticks);
        let risk = RiskGuard::new(RiskLimits {
            max_loss_usd: cfg.max_loss_usd(),
            max_feed_silence_ms: engine.risk.max_feed_silence_ms,
            max_mark_index_bps: engine.risk.max_mark_index_bps,
            max_position_usd: cfg.max_position_usd(),
        });
        let stats = Stats::new(&cfg.markets, engine.fees.referral.cashback_rate(), engine.estimate.usd_per_ticket);
        let lots = cfg.markets.iter().map(|m| (m.clone(), engine.markets[m].lot)).collect();
        Self {
            id,
            wallet: wallet.to_string(),
            mode: cfg.mode,
            strat,
            oms,
            risk,
            state: SessionState::Starting,
            reason: String::new(),
            stop: None,
            started_ms: now_ms,
            updated_ms: now_ms,
            stats,
            marks: HashMap::new(),
            feed_connected: HashMap::new(),
            last_msg_ms: HashMap::new(),
            venue_connected: true,
            refs,
            ref_connected: HashMap::new(),
            session_open,
            lots,
            seen_exec: HashSet::new(),
            venue_positions: BTreeMap::new(),
            flat_verified: false,
            cfg,
        }
    }

    pub fn markets(&self) -> &[String] {
        &self.cfg.markets
    }

    pub fn mid(&self, market: &str) -> Option<f64> {
        self.strat.mid(market)
    }

    pub fn position(&self, market: &str) -> f64 {
        self.strat.position(market)
    }

    // -- inputs ---------------------------------------------------------------------------

    pub fn on_market(&mut self, ev: &MarketEvent) {
        match ev {
            MarketEvent::Book { market, recv_ms, .. } | MarketEvent::Trade { market, recv_ms, .. } | MarketEvent::Ticker { market, recv_ms, .. } => {
                let t = self.last_msg_ms.entry(market.clone()).or_insert(*recv_ms);
                *t = (*t).max(*recv_ms);
            }
            _ => {}
        }
        match ev {
            MarketEvent::Book { market, recv_ms, best_bid, best_ask, .. } => self.strat.on_book(market, *recv_ms, *best_bid, *best_ask),
            MarketEvent::Ticker { market, mark, index, .. } => {
                let e = self.marks.entry(market.clone()).or_default();
                if mark.is_some() {
                    e.0 = *mark;
                }
                if index.is_some() {
                    e.1 = *index;
                }
            }
            MarketEvent::Status { market, connected, .. } => {
                self.feed_connected.insert(market.clone(), *connected);
            }
            MarketEvent::Trade { .. } | MarketEvent::Resync { .. } => {}
        }
    }

    pub fn on_ref(&mut self, key: &str, t_ms: i64, mid: f64) {
        self.ref_connected.insert(key.to_string(), true);
        self.strat.on_ref(key, t_ms, mid);
    }

    pub fn on_ref_status(&mut self, key: &str, connected: bool) {
        self.ref_connected.insert(key.to_string(), connected);
    }

    pub fn on_venue(&mut self, ev: &VenueEvent) -> Vec<Action> {
        match ev {
            VenueEvent::Accepted { oid } => self.oms.on_ack(*oid),
            VenueEvent::Rejected { oid, .. } | VenueEvent::Cancelled { oid } => self.oms.on_done(*oid),
            VenueEvent::Filled { oid, exec_id, market, side, px, qty, fee, maker, ts_ms } => {
                if !self.seen_exec.insert(exec_id.clone()) {
                    return vec![];
                }
                if let Some(oid) = oid {
                    self.oms.on_fill(*oid, *qty);
                }
                self.strat.on_fill(market, *side, *qty);
                self.stats.on_fill(*ts_ms, exec_id, market, *side, *px, *qty, *fee, *maker);
                return vec![Action::Fill(FillRecord {
                    session_id: self.id,
                    exec_id: exec_id.clone(),
                    wallet: self.wallet.clone(),
                    market: market.clone(),
                    side: *side,
                    px: *px,
                    qty: *qty,
                    fee: *fee,
                    maker: *maker,
                    ts_ms: *ts_ms,
                    mid: self.strat.mid(market),
                    markout_5s: None,
                })];
            }
            VenueEvent::Position { market, qty } => {
                self.venue_positions.insert(market.clone(), *qty);
            }
            VenueEvent::Connected { connected } => self.venue_connected = *connected,
        }
        vec![]
    }

    /// The scheduler dropped these orders before sending them (stale or cancelled in queue).
    pub fn on_dropped(&mut self, oids: &[u64]) {
        for oid in oids {
            self.oms.on_done(*oid);
        }
    }

    /// A transaction failed to send: its orders never reached the venue.
    pub fn on_send_failed(&mut self, tx: &Tx) {
        for (oid, ..) in &tx.places {
            self.oms.on_done(*oid);
        }
        // a failed cancel leaves the orders where they were: let the next reconcile retry
        for oid in &tx.cancels {
            if let Some(o) = self.oms.orders.get_mut(oid)
                && o.state == OrderState::CancelSent
            {
                o.state = OrderState::Live;
            }
        }
        if let Some(stop) = self.stop.as_mut() {
            match tx.kind {
                pinmaker_core::oms::TxKind::CancelAll => stop.cancel_sent_ms = None,
                pinmaker_core::oms::TxKind::Taker => stop.exit_sent_ms = None,
                _ => {}
            }
        }
    }

    // -- control --------------------------------------------------------------------------

    pub fn request_stop(&mut self, now_ms: i64, reason: &str, flatten: bool) -> Vec<Action> {
        if self.state.is_final() || self.stop.is_some() {
            return vec![];
        }
        self.stop = Some(StopPlan { reason: reason.to_string(), flatten, cancel_sent_ms: None, exit_sent_ms: None, verify_attempts: 0 });
        self.set_state(SessionState::Stopping, reason, now_ms)
    }

    fn set_state(&mut self, s: SessionState, reason: &str, now_ms: i64) -> Vec<Action> {
        if self.state == s {
            return vec![];
        }
        self.state = s;
        self.reason = reason.to_string();
        self.updated_ms = now_ms;
        vec![
            Action::State { state: s, reason: reason.to_string() },
            Action::Audit { kind: "session.state", detail: json!({"session": self.id, "state": s.as_str(), "reason": reason}) },
        ]
    }

    fn open_now(&self, market: &str, now_ms: i64) -> bool {
        self.session_open.get(market).is_none_or(|f| f(now_ms))
    }

    fn reference_down(&self, market: &str) -> bool {
        // US500/US100 need the TradingView reference; crypto quotes on without Binance
        // (lead-lag just switches off)
        self.refs.get(market).filter(|k| k.starts_with("tradingview:")).is_some_and(|k| !self.ref_connected.get(k).copied().unwrap_or(false))
    }

    fn market_status(&self, market: &str, now_ms: i64) -> &'static str {
        if self.state != SessionState::Quoting {
            return "stopped";
        }
        if !self.open_now(market, now_ms) {
            return "closed_session";
        }
        if !self.feed_ok(market, now_ms) {
            return "feed_down";
        }
        if self.reference_down(market) {
            return "reference_down";
        }
        if self.strat.mid(market).is_none() {
            return "waiting_for_book";
        }
        "quoting"
    }

    /// Connected and heard from within `FEED_PAUSE_MS` (before the first message: not yet known).
    fn feed_ok(&self, market: &str, now_ms: i64) -> bool {
        self.feed_connected.get(market) != Some(&false) && self.last_msg_ms.get(market).is_none_or(|t| now_ms - t <= FEED_PAUSE_MS)
    }

    /// A market where a dark feed is a risk: we hold a position or still have orders there.
    fn exposed(&self, market: &str) -> bool {
        self.strat.position(market).abs() >= self.lots[market] / 2.0 || self.oms.open_orders().any(|o| o.market == market)
    }

    pub fn volume_usd(&self) -> f64 {
        self.stats.markets.values().map(|m| m.volume_usd).sum()
    }

    fn pnl(&self) -> f64 {
        self.stats.totals(|m| self.strat.mid(m)).pnl_usd
    }

    fn is_flat(&self) -> bool {
        self.cfg.markets.iter().all(|m| self.strat.position(m).abs() < self.lots[m] / 2.0)
    }

    /// One decision step. `can_send` is false while this user's queue is backed up.
    pub fn tick(&mut self, now_ms: i64, can_send: bool) -> Vec<Action> {
        let mut out = Vec::new();
        for (exec_id, markout_usd) in self.stats.resolve_markouts(now_ms, |m| self.strat.mid(m)) {
            out.push(Action::Markout { exec_id, markout_usd });
        }
        match self.state {
            SessionState::Starting => {
                if self.mode == SessionMode::Live {
                    for m in self.cfg.markets.clone() {
                        out.push(Action::SetLeverage { market: m, leverage: self.cfg.leverage });
                    }
                }
                out.extend(self.set_state(SessionState::Quoting, "started", now_ms));
            }
            SessionState::Quoting => out.extend(self.quote(now_ms, can_send)),
            SessionState::Stopping => out.extend(self.stopping(now_ms)),
            SessionState::Flattening => {
                let waited = self.stop.as_ref().and_then(|s| s.exit_sent_ms).is_none_or(|t| now_ms - t >= EXIT_CONFIRM_MS);
                if self.is_flat() || waited {
                    out.extend(self.set_state(SessionState::Verifying, "checking the venue", now_ms));
                    out.push(Action::Verify);
                }
            }
            SessionState::Verifying | SessionState::Stopped | SessionState::NeedsAttention => {}
        }
        self.updated_ms = now_ms;
        out
    }

    fn quote(&mut self, now_ms: i64, can_send: bool) -> Vec<Action> {
        let open: Vec<String> = self.cfg.markets.iter().filter(|m| self.open_now(m, now_ms)).cloned().collect();
        // Feed loss: a market that goes quiet first stops quoting (below); the kill switch
        // fires only if it stays dark while we still hold a position or orders there.
        let last_feed: Vec<(&str, Option<i64>)> =
            open.iter().filter(|m| self.exposed(m)).map(|m| (m.as_str(), self.last_msg_ms.get(m.as_str()).copied())).collect();
        let div: Vec<(&str, Option<f64>)> = open
            .iter()
            .map(|m| {
                let d = self.marks.get(m).and_then(|&(mark, index)| match (mark, index) {
                    (Some(a), Some(b)) if b > 0.0 => Some((a - b) / b * 1e4),
                    _ => None,
                });
                (m.as_str(), d)
            })
            .collect();
        let pos: Vec<(&str, f64)> = self.cfg.markets.iter().map(|m| (m.as_str(), self.strat.position_usd(m))).collect();
        // market-feed reconnects are covered by the feed-silence check; the venue flag is the
        // account channel, which the runtime reports only after a grace period
        let decision = self.risk.check(now_ms, self.pnl(), &last_feed, &div, &pos, self.venue_connected);
        if decision.halt {
            let reason = format!("risk: {}", decision.reason);
            let mut out = self.request_stop(now_ms, &reason, decision.flatten);
            out.push(Action::Audit { kind: "risk.trip", detail: json!({"session": self.id, "reason": decision.reason}) });
            out.extend(self.stopping(now_ms));
            return out;
        }
        if let Some(target) = self.cfg.target_volume_usd
            && self.volume_usd() >= target
        {
            let mut out = self.request_stop(now_ms, "volume target reached", true);
            out.push(Action::Audit {
                kind: "session.target_reached",
                detail: json!({"session": self.id, "target_usd": target, "volume_usd": self.volume_usd()}),
            });
            out.extend(self.stopping(now_ms));
            return out;
        }
        if !can_send {
            return vec![];
        }
        let mut out = Vec::new();
        for m in self.cfg.markets.clone() {
            let q = if self.reference_down(&m) || !self.feed_ok(&m, now_ms) { Quotes::none() } else { self.strat.desired(now_ms, &m) };
            out.extend(self.oms.reconcile(now_ms, &m, &q).into_iter().map(Action::Tx));
        }
        out
    }

    fn stopping(&mut self, now_ms: i64) -> Vec<Action> {
        let mut out = Vec::new();
        let Some(stop) = self.stop.clone() else { return out };
        let believed_open = self.oms.open_orders().count();
        match stop.cancel_sent_ms {
            None => {
                // cancelAllOrders(symbol 0) clears every market in one transaction, including
                // orders the session does not know about
                let mut txs = self.oms.cancel_all(now_ms);
                if txs.is_empty() {
                    txs.push(Tx { kind: pinmaker_core::oms::TxKind::CancelAll, market: None, send_ms: now_ms, places: vec![], cancels: vec![], taker: None });
                    self.oms.tx_count += 1;
                }
                out.extend(txs.into_iter().map(Action::Tx));
                if let Some(s) = self.stop.as_mut() {
                    s.cancel_sent_ms = Some(now_ms);
                }
            }
            Some(t) => {
                let all_done = self.oms.orders.values().all(|o| o.state == OrderState::Done) || believed_open == 0;
                if all_done || now_ms - t >= CANCEL_CONFIRM_MS {
                    for o in self.oms.orders.values_mut() {
                        if o.state != OrderState::Done && now_ms - t >= CANCEL_CONFIRM_MS {
                            o.state = OrderState::Done; // venue check below decides the truth
                        }
                    }
                    if stop.flatten && !self.is_flat() {
                        out.extend(self.flatten(now_ms));
                    } else {
                        out.extend(self.set_state(SessionState::Verifying, "checking the venue", now_ms));
                        out.push(Action::Verify);
                    }
                }
            }
        }
        out
    }

    fn flatten(&mut self, now_ms: i64) -> Vec<Action> {
        let mut out = self.set_state(SessionState::Flattening, "closing positions", now_ms);
        for m in self.cfg.markets.clone() {
            let q = self.strat.position(&m);
            if q.abs() >= self.lots[&m] / 2.0 {
                let side: i8 = if q > 0.0 { -1 } else { 1 };
                out.extend(self.oms.taker(now_ms, &m, side, q.abs()).into_iter().map(Action::Tx));
            }
        }
        if let Some(s) = self.stop.as_mut() {
            s.exit_sent_ms = Some(now_ms);
        }
        out
    }

    /// Venue truth after a stop. Positions on the venue override the session's belief.
    pub fn on_verify(&mut self, now_ms: i64, check: &VenueCheck) -> Vec<Action> {
        if self.state != SessionState::Verifying {
            return vec![];
        }
        for (m, q) in &check.positions {
            let believed = self.strat.position(m);
            if (q - believed).abs() > 1e-12 && self.lots.contains_key(m) {
                let diff = q - believed;
                self.strat.on_fill(m, if diff > 0.0 { 1 } else { -1 }, diff.abs());
            }
        }
        let dust = |m: &str, q: f64| q.abs() < self.lots.get(m).copied().unwrap_or(0.0) / 2.0;
        let flat = check.positions.iter().all(|(m, q)| dust(m, *q));
        let flatten = self.stop.as_ref().is_some_and(|s| s.flatten);
        let ok = check.open_orders == 0 && (flat || !flatten);
        let reason = self.stop.as_ref().map_or_else(String::new, |s| s.reason.clone());
        if ok {
            self.flat_verified = flat;
            let mut out = self.set_state(SessionState::Stopped, &reason, now_ms);
            out.push(Action::Audit {
                kind: "session.verified",
                detail: json!({"session": self.id, "open_orders": 0, "flat": flat, "positions": check.positions}),
            });
            return out;
        }
        let attempts = self.stop.as_ref().map_or(0, |s| s.verify_attempts) + 1;
        if attempts >= MAX_VERIFY_ATTEMPTS {
            let mut out = self.set_state(
                SessionState::NeedsAttention,
                &format!("{reason}; venue still shows {} orders, positions {:?}", check.open_orders, check.positions),
                now_ms,
            );
            out.push(Action::Audit {
                kind: "session.needs_attention",
                detail: json!({"session": self.id, "open_orders": check.open_orders, "positions": check.positions}),
            });
            return out;
        }
        if let Some(s) = self.stop.as_mut() {
            s.verify_attempts = attempts;
            s.cancel_sent_ms = None;
            s.exit_sent_ms = None;
        }
        let mut out = self.set_state(SessionState::Stopping, &format!("{reason} (retry {attempts})"), now_ms);
        out.extend(self.stopping(now_ms));
        out
    }

    // -- views ----------------------------------------------------------------------------

    pub fn totals(&self) -> Totals {
        self.stats.totals(|m| self.strat.mid(m))
    }

    pub fn snapshot(&self, now_ms: i64) -> SessionSnapshot {
        let totals = self.totals();
        let markets = self
            .cfg
            .markets
            .iter()
            .map(|m| {
                let s = self.stats.markets.get(m).cloned().unwrap_or_default();
                let order = |side: i8| {
                    self.oms.open_orders().filter(|o| &o.market == m && o.side == side && o.state != OrderState::CancelSent).map(|o| (o.px, o.remaining)).next()
                };
                MarketView {
                    market: m.clone(),
                    status: self.market_status(m, now_ms).to_string(),
                    mid: self.strat.mid(m),
                    position: self.strat.position(m),
                    position_usd: self.strat.position_usd(m),
                    bid: order(1),
                    ask: order(-1),
                    fills: s.fills,
                    volume_usd: s.volume_usd,
                    fees_usd: s.fees_usd,
                }
            })
            .collect();
        let max_loss = self.cfg.max_loss_usd();
        SessionSnapshot {
            id: self.id,
            wallet: self.wallet.clone(),
            mode: self.mode,
            state: self.state,
            reason: self.reason.clone(),
            started_ms: self.started_ms,
            updated_ms: now_ms,
            config: self.cfg.clone(),
            markets,
            risk: RiskView {
                max_loss_usd: max_loss,
                loss_used_pct: if max_loss > 0.0 { (-totals.pnl_usd).max(0.0) / max_loss * 100.0 } else { 0.0 },
                max_position_usd: self.cfg.max_position_usd(),
                tripped: self.risk.tripped.as_ref().map(|d| d.reason.clone()),
            },
            totals,
            open_orders: self.oms.open_orders().count(),
            txs: self.oms.tx_count,
            flat_verified: self.flat_verified,
        }
    }

    /// Final summary stored with the session.
    pub fn summary(&self, now_ms: i64) -> Value {
        serde_json::to_value(self.snapshot(now_ms)).unwrap_or(Value::Null)
    }
}
