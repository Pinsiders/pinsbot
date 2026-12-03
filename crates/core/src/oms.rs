//! Order management under PopDEX's limits.
//!
//! Every write is an on-chain transaction, about 120 per minute per IP. A batch place
//! or batch cancel is one transaction for one symbol; `cancelAllOrders(symbol=0)` is one
//! transaction for every market. There is no amend, so a quote move costs a cancel tx
//! plus a place tx. The manager tracks what the bot *believes* about its orders; beliefs
//! change only on notifications (ack, fill, done) that arrive with feed latency.

use std::collections::{BTreeMap, HashMap, VecDeque};

use crate::quoting::Quotes;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrderState {
    Sent,
    Live,
    CancelSent,
    Done,
}

impl OrderState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::Live => "live",
            Self::CancelSent => "cancel_sent",
            Self::Done => "done",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BotOrder {
    pub oid: u64,
    pub market: String,
    /// +1 bid, -1 ask
    pub side: i8,
    pub px: f64,
    pub sz: f64,
    pub remaining: f64,
    pub state: OrderState,
    pub sent_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxKind {
    Place,
    Cancel,
    CancelAll,
    Taker,
}

impl TxKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Place => "place",
            Self::Cancel => "cancel",
            Self::CancelAll => "cancel_all",
            Self::Taker => "taker",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tx {
    pub kind: TxKind,
    pub market: Option<String>,
    pub send_ms: i64,
    /// (oid, side, px, sz)
    pub places: Vec<(u64, i8, f64, f64)>,
    pub cancels: Vec<u64>,
    /// (side, size)
    pub taker: Option<(i8, f64)>,
}

/// Sliding-window transaction limit (default 120 per 60 s).
#[derive(Debug, Clone)]
pub struct TxBudget {
    pub per_min: usize,
    window_ms: i64,
    sent: VecDeque<i64>,
}

impl TxBudget {
    pub fn new(per_min: usize) -> Self {
        Self { per_min, window_ms: 60_000, sent: VecDeque::new() }
    }

    fn evict(&mut self, now: i64) {
        while self.sent.front().is_some_and(|&t| t <= now - self.window_ms) {
            self.sent.pop_front();
        }
    }

    pub fn available(&mut self, now: i64) -> i64 {
        self.evict(now);
        self.per_min as i64 - self.sent.len() as i64
    }

    pub fn take(&mut self, now: i64) -> bool {
        if self.available(now) <= 0 {
            return false;
        }
        self.sent.push_back(now);
        true
    }
}

#[derive(Debug, Clone)]
pub struct OrderManager {
    pub budget: TxBudget,
    ticks: HashMap<String, f64>,
    requote_ticks: u32,
    /// Ordered by oid, which is also creation order (matches the reference's dict order).
    pub orders: BTreeMap<u64, BotOrder>,
    next_oid: u64,
    pub tx_count: u64,
    /// Reconciles that wanted to act but had no budget.
    pub budget_blocked: u64,
    /// oid -> time the bot first wanted the order gone.
    pub stale_since: HashMap<u64, i64>,
}

impl OrderManager {
    pub fn new(budget: TxBudget, ticks: HashMap<String, f64>, requote_ticks: u32) -> Self {
        Self {
            budget,
            ticks,
            requote_ticks,
            orders: BTreeMap::new(),
            next_oid: 1,
            tx_count: 0,
            budget_blocked: 0,
            stale_since: HashMap::new(),
        }
    }

    pub fn working(&self, market: &str, side: Option<i8>) -> Vec<u64> {
        self.orders
            .values()
            .filter(|o| {
                o.market == market
                    && matches!(o.state, OrderState::Sent | OrderState::Live)
                    && side.is_none_or(|s| o.side == s)
            })
            .map(|o| o.oid)
            .collect()
    }

    pub fn open_orders(&self) -> impl Iterator<Item = &BotOrder> {
        self.orders.values().filter(|o| o.state != OrderState::Done)
    }

    fn send(&mut self, tx: Tx) -> Tx {
        self.tx_count += 1;
        tx
    }

    pub fn reconcile(&mut self, now: i64, market: &str, quotes: &Quotes) -> Vec<Tx> {
        let tick = self.ticks.get(market).copied().unwrap_or(1.0);
        let mut to_cancel: Vec<u64> = Vec::new();
        let mut to_place: Vec<(i8, f64, f64)> = Vec::new();
        for (side, target) in [(1_i8, quotes.bid), (-1_i8, quotes.ask)] {
            let mut keep: Option<u64> = None;
            for oid in self.working(market, Some(side)) {
                let o = &self.orders[&oid];
                let same = match target {
                    Some(t) => {
                        keep.is_none()
                            && (o.px - t.px).abs() < f64::from(self.requote_ticks) * tick - 1e-12
                            && o.remaining >= 0.5 * t.sz
                    }
                    None => false,
                };
                if same {
                    keep = Some(oid);
                } else {
                    to_cancel.push(oid);
                }
            }
            if let (Some(t), None) = (target, keep) {
                to_place.push((side, t.px, t.sz));
            }
        }
        let mut txs = Vec::new();
        for &oid in &to_cancel {
            self.stale_since.entry(oid).or_insert(now);
        }
        if !to_cancel.is_empty() {
            if !self.budget.take(now) {
                self.budget_blocked += 1;
                return txs; // cannot move: never stack a new quote on an uncancelled one
            }
            for oid in &to_cancel {
                if let Some(o) = self.orders.get_mut(oid) {
                    o.state = OrderState::CancelSent;
                }
            }
            let tx = Tx {
                kind: TxKind::Cancel,
                market: Some(market.to_string()),
                send_ms: now,
                places: vec![],
                cancels: to_cancel,
                taker: None,
            };
            txs.push(self.send(tx));
        }
        if !to_place.is_empty() {
            if !self.budget.take(now) {
                self.budget_blocked += 1;
                return txs;
            }
            let mut places = Vec::with_capacity(to_place.len());
            for (side, px, sz) in to_place {
                let oid = self.next_oid;
                self.next_oid += 1;
                self.orders.insert(
                    oid,
                    BotOrder {
                        oid,
                        market: market.to_string(),
                        side,
                        px,
                        sz,
                        remaining: sz,
                        state: OrderState::Sent,
                        sent_ms: now,
                    },
                );
                places.push((oid, side, px, sz));
            }
            let tx = Tx {
                kind: TxKind::Place,
                market: Some(market.to_string()),
                send_ms: now,
                places,
                cancels: vec![],
                taker: None,
            };
            txs.push(self.send(tx));
        }
        txs
    }

    pub fn cancel_all(&mut self, now: i64) -> Vec<Tx> {
        let live: Vec<u64> = self
            .orders
            .values()
            .filter(|o| matches!(o.state, OrderState::Sent | OrderState::Live))
            .map(|o| o.oid)
            .collect();
        if live.is_empty() {
            return vec![];
        }
        if !self.budget.take(now) {
            self.budget_blocked += 1;
            return vec![];
        }
        for oid in &live {
            if let Some(o) = self.orders.get_mut(oid) {
                o.state = OrderState::CancelSent;
            }
            self.stale_since.entry(*oid).or_insert(now);
        }
        let tx = Tx { kind: TxKind::CancelAll, market: None, send_ms: now, places: vec![], cancels: live, taker: None };
        vec![self.send(tx)]
    }

    pub fn taker(&mut self, now: i64, market: &str, side: i8, size: f64) -> Vec<Tx> {
        if size <= 0.0 || !self.budget.take(now) {
            return vec![];
        }
        let tx = Tx {
            kind: TxKind::Taker,
            market: Some(market.to_string()),
            send_ms: now,
            places: vec![],
            cancels: vec![],
            taker: Some((side, size)),
        };
        vec![self.send(tx)]
    }

    // -- notifications (arrive with feed latency) --------------------------------------

    pub fn on_ack(&mut self, oid: u64) {
        if let Some(o) = self.orders.get_mut(&oid)
            && o.state == OrderState::Sent
        {
            o.state = OrderState::Live;
        }
    }

    pub fn on_fill(&mut self, oid: u64, size: f64) {
        if let Some(o) = self.orders.get_mut(&oid) {
            o.remaining = (o.remaining - size).max(0.0);
            if o.remaining <= 1e-12 {
                o.state = OrderState::Done;
            }
        }
    }

    /// Cancelled or rejected.
    pub fn on_done(&mut self, oid: u64) {
        if let Some(o) = self.orders.get_mut(&oid) {
            o.state = OrderState::Done;
        }
    }
}
