//! Global transaction scheduler.
//!
//! PopDEX allows about 120 write transactions per minute **per IP**, shared by every user
//! on this server. The scheduler decides who sends next:
//!
//! 1. Priority: risk transactions (cancel all, reduce-only exits) first, then cancels,
//!    then new quotes. A stale quote is worse than none, so places wait, cancels do not.
//! 2. Fairness: round robin across sessions within each priority class.
//! 3. Limits: the per-IP budget for everything; a per-user budget for quotes and cancels;
//!    a user whose PopDEX write quota runs low may only cancel.
//! 4. Waste: a cancel for orders whose place is still queued removes both before
//!    either is sent, and a place that waits longer than `max_place_age_ms` is dropped.
//!    The session is told about every dropped order.

use std::collections::{BTreeMap, VecDeque};

use pinmaker_core::oms::{Tx, TxBudget, TxKind};
use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct SchedulerConfig {
    /// Leaves room for REST and RPC reads inside PopDEX's 1,200 weight per minute (a send is 10).
    pub ip_tx_per_min: usize,
    pub user_tx_per_min: usize,
    pub max_place_age_ms: i64,
    /// Below this PopDEX write quota a user may only cancel.
    pub low_write_quota: u32,
    /// Sessions with this many queued transactions stop requoting until it drains.
    pub max_user_queue: usize,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self { ip_tx_per_min: 100, user_tx_per_min: 60, max_place_age_ms: 1_500, low_write_quota: 200, max_user_queue: 4 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Queued {
    pub session: i64,
    pub tx: Tx,
    pub enq_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SchedulerStats {
    pub sent: u64,
    pub sent_risk: u64,
    pub sent_cancel: u64,
    pub sent_place: u64,
    pub dropped_stale: u64,
    pub annihilated: u64,
    pub ip_blocked: u64,
    pub paused: u64,
}

#[derive(Debug)]
struct UserQueue {
    budget: TxBudget,
    queue: VecDeque<Queued>,
    write_quota: Option<u32>,
}

#[derive(Debug)]
pub struct Scheduler {
    pub cfg: SchedulerConfig,
    ip: TxBudget,
    users: BTreeMap<i64, UserQueue>,
    last_served: [Option<i64>; 3],
    dropped: Vec<(i64, Vec<u64>)>,
    paused_until_ms: i64,
    pub stats: SchedulerStats,
}

pub fn class(kind: TxKind) -> usize {
    match kind {
        TxKind::CancelAll | TxKind::Taker | TxKind::Market => 0,
        TxKind::Cancel => 1,
        TxKind::Place => 2,
    }
}

impl Scheduler {
    pub fn new(cfg: SchedulerConfig) -> Self {
        Self {
            ip: TxBudget::new(cfg.ip_tx_per_min),
            cfg,
            users: BTreeMap::new(),
            last_served: [None; 3],
            dropped: Vec::new(),
            paused_until_ms: 0,
            stats: SchedulerStats::default(),
        }
    }

    fn user(&mut self, session: i64) -> &mut UserQueue {
        let per_min = self.cfg.user_tx_per_min;
        self.users.entry(session).or_insert_with(|| UserQueue { budget: TxBudget::new(per_min), queue: VecDeque::new(), write_quota: None })
    }

    pub fn queue_len(&self, session: i64) -> usize {
        self.users.get(&session).map_or(0, |u| u.queue.len())
    }

    pub fn backed_up(&self, session: i64) -> bool {
        self.queue_len(session) >= self.cfg.max_user_queue
    }

    pub fn total_queued(&self) -> usize {
        self.users.values().map(|u| u.queue.len()).sum()
    }

    pub fn set_write_quota(&mut self, session: i64, quota: u32) {
        self.user(session).write_quota = Some(quota);
    }

    /// Stop sending until `until_ms` (PopDEX rate limited us).
    pub fn pause_until(&mut self, until_ms: i64) {
        self.paused_until_ms = self.paused_until_ms.max(until_ms);
    }

    pub fn enqueue(&mut self, session: i64, now_ms: i64, mut tx: Tx) {
        if tx.kind == TxKind::Cancel {
            // orders still waiting in our queue never reach the venue: drop them on both sides
            let mut gone = Vec::new();
            let q = &mut self.user(session).queue;
            for item in q.iter_mut().filter(|i| i.tx.kind == TxKind::Place && i.tx.market == tx.market) {
                item.tx.places.retain(|(oid, ..)| {
                    let hit = tx.cancels.contains(oid);
                    if hit {
                        gone.push(*oid);
                    }
                    !hit
                });
            }
            q.retain(|i| !(i.tx.kind == TxKind::Place && i.tx.places.is_empty()));
            tx.cancels.retain(|oid| !gone.contains(oid));
            if !gone.is_empty() {
                self.stats.annihilated += gone.len() as u64;
                self.dropped.push((session, gone));
            }
            if tx.cancels.is_empty() {
                return;
            }
            // merge with a queued cancel for the same market
            if let Some(prev) = self.user(session).queue.iter_mut().find(|i| i.tx.kind == TxKind::Cancel && i.tx.market == tx.market) {
                prev.tx.cancels.extend(tx.cancels);
                return;
            }
        }
        if tx.kind == TxKind::CancelAll {
            // supersedes every queued quote and cancel for this session
            let q = std::mem::take(&mut self.user(session).queue);
            let mut gone = Vec::new();
            let mut keep = VecDeque::new();
            for i in q {
                match i.tx.kind {
                    TxKind::Place => gone.extend(i.tx.places.iter().map(|p| p.0)),
                    TxKind::Cancel | TxKind::CancelAll => {}
                    TxKind::Taker | TxKind::Market => keep.push_back(i),
                }
            }
            self.user(session).queue = keep;
            if !gone.is_empty() {
                self.stats.annihilated += gone.len() as u64;
                self.dropped.push((session, gone));
            }
        }
        self.user(session).queue.push_back(Queued { session, tx, enq_ms: now_ms });
    }

    /// Orders dropped since the last call, per session.
    pub fn take_dropped(&mut self) -> Vec<(i64, Vec<u64>)> {
        std::mem::take(&mut self.dropped)
    }

    fn drop_stale(&mut self, now_ms: i64) {
        let max_age = self.cfg.max_place_age_ms;
        for (&session, u) in &mut self.users {
            let mut gone = Vec::new();
            u.queue.retain(|i| {
                let stale = i.tx.kind == TxKind::Place && now_ms - i.enq_ms > max_age;
                if stale {
                    gone.extend(i.tx.places.iter().map(|p| p.0));
                }
                !stale
            });
            if !gone.is_empty() {
                self.stats.dropped_stale += gone.len() as u64;
                self.dropped.push((session, gone));
            }
        }
    }

    /// The next transaction to send now, if any.
    pub fn next(&mut self, now_ms: i64) -> Option<Queued> {
        self.drop_stale(now_ms);
        if now_ms < self.paused_until_ms {
            if self.total_queued() > 0 {
                self.stats.paused += 1;
            }
            return None;
        }
        if self.total_queued() == 0 {
            return None;
        }
        if self.ip.available(now_ms) <= 0 {
            self.stats.ip_blocked += 1;
            return None;
        }
        let low = self.cfg.low_write_quota;
        for c in 0..3 {
            let sessions: Vec<i64> = self.users.keys().copied().collect();
            let start = self.last_served[c].and_then(|s| sessions.iter().position(|&x| x > s)).unwrap_or(0);
            for k in 0..sessions.len() {
                let s = sessions[(start + k) % sessions.len()];
                let u = self.users.get_mut(&s).expect("listed");
                let Some(pos) = u.queue.iter().position(|i| class(i.tx.kind) == c) else { continue };
                if c == 2 && u.write_quota.is_some_and(|q| q < low) {
                    continue;
                }
                // risk transactions skip the per-user budget, but still count against it
                if c > 0 && u.budget.available(now_ms) <= 0 {
                    continue;
                }
                // counts when there is room; a risk transaction goes even when there is not
                let _ = u.budget.take(now_ms);
                let item = u.queue.remove(pos).expect("position is valid");
                self.ip.take(now_ms);
                self.last_served[c] = Some(s);
                self.stats.sent += 1;
                match c {
                    0 => self.stats.sent_risk += 1,
                    1 => self.stats.sent_cancel += 1,
                    _ => self.stats.sent_place += 1,
                }
                return Some(item);
            }
        }
        None
    }

    /// Forget a finished session; returns anything still queued (never sent).
    pub fn remove(&mut self, session: i64) -> Vec<Queued> {
        self.users.remove(&session).map(|u| u.queue.into_iter().collect()).unwrap_or_default()
    }

    pub fn ip_available(&mut self, now_ms: i64) -> i64 {
        self.ip.available(now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(market: &str, oids: &[u64]) -> Tx {
        Tx {
            kind: TxKind::Place,
            market: Some(market.into()),
            send_ms: 0,
            places: oids.iter().map(|&o| (o, 1, 100.0, 1.0)).collect(),
            cancels: vec![],
            taker: None,
        }
    }
    fn cancel(market: &str, oids: &[u64]) -> Tx {
        Tx { kind: TxKind::Cancel, market: Some(market.into()), send_ms: 0, places: vec![], cancels: oids.to_vec(), taker: None }
    }
    fn cancel_all() -> Tx {
        Tx { kind: TxKind::CancelAll, market: None, send_ms: 0, places: vec![], cancels: vec![], taker: None }
    }

    #[test]
    fn risk_then_cancels_then_places() {
        let mut s = Scheduler::new(SchedulerConfig::default());
        s.enqueue(1, 0, place("BTC", &[1]));
        s.enqueue(2, 0, cancel("BTC", &[9]));
        s.enqueue(3, 0, cancel_all());
        let kinds: Vec<TxKind> = std::iter::from_fn(|| s.next(1)).map(|q| q.tx.kind).collect();
        assert_eq!(kinds, vec![TxKind::CancelAll, TxKind::Cancel, TxKind::Place]);
    }

    #[test]
    fn round_robin_shares_the_ip_budget_fairly() {
        let cfg = SchedulerConfig { ip_tx_per_min: 30, user_tx_per_min: 1_000, max_place_age_ms: 1_000_000, ..Default::default() };
        let mut s = Scheduler::new(cfg);
        // user 1 floods the queue, users 2 and 3 each want a few
        for i in 0..100 {
            s.enqueue(1, 0, place(&format!("M{i}"), &[i]));
        }
        for i in 0..10 {
            s.enqueue(2, 0, place(&format!("M{i}"), &[1000 + i]));
            s.enqueue(3, 0, place(&format!("M{i}"), &[2000 + i]));
        }
        let mut per = BTreeMap::new();
        while let Some(q) = s.next(5) {
            *per.entry(q.session).or_insert(0) += 1;
        }
        assert_eq!(per.values().sum::<i32>(), 30, "never more than the IP budget");
        assert_eq!(per[&1], 10);
        assert_eq!(per[&2], 10);
        assert_eq!(per[&3], 10);
        // the window slides: one minute later the budget is back
        assert!(s.next(30).is_none());
        assert!(s.next(60_006).is_some());
    }

    #[test]
    fn per_user_budget_but_risk_always_goes() {
        let cfg = SchedulerConfig { user_tx_per_min: 2, max_place_age_ms: 1_000_000, ..Default::default() };
        let mut s = Scheduler::new(cfg);
        for i in 0..4 {
            s.enqueue(1, 0, place(&format!("M{i}"), &[i]));
        }
        assert!(s.next(1).is_some() && s.next(1).is_some());
        assert!(s.next(1).is_none(), "user budget spent");
        s.enqueue(1, 2, cancel_all());
        assert_eq!(s.next(3).map(|q| q.tx.kind), Some(TxKind::CancelAll), "risk bypasses the user budget");
        // cancel all removed the queued places and reported them
        assert_eq!(s.take_dropped(), vec![(1, vec![2, 3])]);
        assert_eq!(s.queue_len(1), 0);
    }

    #[test]
    fn cancelling_a_queued_place_drops_both() {
        let mut s = Scheduler::new(SchedulerConfig::default());
        s.enqueue(1, 0, place("BTC", &[1, 2]));
        s.enqueue(1, 1, cancel("BTC", &[1, 7]));
        assert_eq!(s.take_dropped(), vec![(1, vec![1])]);
        let a = s.next(2).unwrap();
        assert_eq!((a.tx.kind, a.tx.cancels.clone()), (TxKind::Cancel, vec![7]));
        let b = s.next(2).unwrap();
        assert_eq!(b.tx.places.iter().map(|p| p.0).collect::<Vec<_>>(), vec![2]);
        // a cancel that only targets queued orders is not sent at all
        s.enqueue(1, 3, place("ETH", &[5]));
        s.enqueue(1, 3, cancel("ETH", &[5]));
        assert!(s.next(4).is_none());
        assert_eq!(s.stats.annihilated, 2);
    }

    #[test]
    fn stale_places_are_dropped_and_low_quota_users_only_cancel() {
        let mut s = Scheduler::new(SchedulerConfig::default());
        s.enqueue(1, 0, place("BTC", &[1]));
        assert!(s.next(1_501).is_none());
        assert_eq!(s.take_dropped(), vec![(1, vec![1])]);
        s.set_write_quota(2, 50);
        s.enqueue(2, 2_000, place("BTC", &[3]));
        s.enqueue(2, 2_000, cancel("BTC", &[4]));
        assert_eq!(s.next(2_001).map(|q| q.tx.kind), Some(TxKind::Cancel));
        assert!(s.next(2_001).is_none(), "quote held back while the write quota is low");
    }

    #[test]
    fn a_rate_limit_pause_holds_everything() {
        let mut s = Scheduler::new(SchedulerConfig::default());
        s.pause_until(10_000);
        s.enqueue(1, 9_000, cancel_all());
        assert!(s.next(9_500).is_none());
        assert!(s.next(10_000).is_some());
    }
}
