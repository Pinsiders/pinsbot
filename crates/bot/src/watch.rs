//! The limit watcher: follows each limit order PINS placed until it fills or ends, then hands
//! the news to the reply queue (`lanes.rs`). A service of its own beside the two queues: a
//! limit's first execution and first reply ("on the book") go through them like any trade,
//! and the order is handed here; nothing here ever holds up a trade.
//!
//! When to look, cheaply:
//! - **The price**, polled every 2 s anyway (`prices.rs`), costs nothing: an order is checked
//!   as soon as the price reaches its limit (a buy when the ask is at or under it, a sell when
//!   the bid is at or over it), then at most every [`RECHECK_REACHED_MS`] while it stays there.
//! - **A backup timer** by how far the price is from the limit ([`backup_interval`]), for what
//!   the price cannot show: a spike between two polls, a partial fill, a cancel on PopDEX's site.
//! - **The budget**: one account checked per tick at most, with background reads that give way
//!   to trades (`open_orders_quiet`, weight 5, covers all of that account's orders; the order
//!   history, weight 20, only for an order that left the open list).
//!
//! The orders are kept in a JSON file beside the users store, so a restart or a deploy loses
//! none. An order is followed for [`WATCH_FOR_MS`] at most; it is left on PopDEX after that.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::venues::Resting;

/// How long an order is followed (7 days).
pub const WATCH_FOR_MS: i64 = 7 * 24 * 3_600_000;
/// While the price stays at or past a limit, how often that order is checked again.
pub const RECHECK_REACHED_MS: i64 = 10_000;
/// After a read that could not settle an order (the budget was hot, the history was late).
pub const RETRY_MS: i64 = 30_000;

/// The backup check's interval, from how far the price is from the limit (a share of it).
pub fn backup_interval_ms(distance: f64) -> i64 {
    if distance > 0.05 {
        600_000
    } else if distance > 0.01 {
        90_000
    } else {
        20_000
    }
}

/// Whether the price has reached the limit: a buy when the ask is at or under it, a sell when
/// the bid is at or over it.
pub fn reached(r: &Resting, bid: f64, ask: f64) -> bool {
    if r.qty > 0.0 { ask > 0.0 && ask <= r.price } else { bid >= r.price }
}

/// How far the price is from the limit, as a share of the limit (0 when reached).
pub fn distance(r: &Resting, bid: f64, ask: f64) -> f64 {
    let px = if r.qty > 0.0 { ask } else { bid };
    if px <= 0.0 || r.price <= 0.0 || reached(r, bid, ask) { 0.0 } else { (px - r.price).abs() / r.price }
}

/// One order followed, with what its replies need.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Watched {
    /// The post to reply under, and its author.
    pub post_id: String,
    pub author_id: String,
    /// Who stays out of "Replying to".
    pub exclude: Vec<String>,
    pub market: String,
    pub venue: String,
    pub posted_ms: Option<i64>,
    pub resting: Resting,
    /// The backup timer's next check (ms since the epoch).
    pub next_check_ms: i64,
    /// The last check of any kind (ms since the epoch).
    pub checked_ms: i64,
    /// The last check made while the price was at or past the limit: those repeat at most
    /// every [`RECHECK_REACHED_MS`], and the first one is at once.
    #[serde(default)]
    pub reached_checked_ms: i64,
}

impl Watched {
    /// Due now: the price reached the limit (at once the first time, then at most every few
    /// seconds while it stays there), or the backup timer ran out.
    pub fn due(&self, now_ms: i64, price: Option<(f64, f64)>) -> bool {
        let reached_now = price.is_some_and(|(bid, ask)| reached(&self.resting, bid, ask));
        (reached_now && now_ms - self.reached_checked_ms >= RECHECK_REACHED_MS) || now_ms >= self.next_check_ms
    }
}

/// How often the watcher looks at the prices.
pub const TICK: std::time::Duration = std::time::Duration::from_secs(2);

/// The orders followed, kept on disk.
pub struct Watch {
    orders: Mutex<Vec<Watched>>,
    file: Option<PathBuf>,
    tick: std::time::Duration,
}

impl Default for Watch {
    fn default() -> Self {
        Self { orders: Mutex::new(Vec::new()), file: None, tick: TICK }
    }
}

impl Watch {
    /// A faster look at the prices (tests).
    pub fn with_tick(self, tick: std::time::Duration) -> Self {
        Self { tick, ..self }
    }

    pub fn tick(&self) -> std::time::Duration {
        self.tick
    }

    /// The orders kept in `file`, if any (a missing file is an empty list).
    pub fn open(file: &Path) -> Result<Self, String> {
        let orders = match std::fs::read(file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        Ok(Self { orders: Mutex::new(orders), file: Some(file.to_path_buf()), tick: TICK })
    }

    pub fn len(&self) -> usize {
        self.orders.lock().expect("watch lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn all(&self) -> Vec<Watched> {
        self.orders.lock().expect("watch lock").clone()
    }

    pub fn add(&self, w: Watched) {
        let mut o = self.orders.lock().expect("watch lock");
        o.push(w);
        self.save(&o);
    }

    /// Stops following `author_id`'s orders in `market` (they cancelled them); how many.
    pub fn drop_market(&self, author_id: &str, market: &str) -> usize {
        let mut o = self.orders.lock().expect("watch lock");
        let before = o.len();
        o.retain(|w| !(w.author_id == author_id && w.market == market));
        let n = before - o.len();
        if n > 0 {
            self.save(&o);
        }
        n
    }

    /// Stops following one order.
    pub fn remove(&self, order_id: u128) {
        self.take(order_id);
    }

    /// Stops following one order and gives it back, if it was still followed.
    pub fn take(&self, order_id: u128) -> Option<Watched> {
        let mut o = self.orders.lock().expect("watch lock");
        let at = o.iter().position(|w| w.resting.order_id == order_id)?;
        let w = o.remove(at);
        self.save(&o);
        Some(w)
    }

    /// The orders followed longer than [`WATCH_FOR_MS`], now dropped.
    pub fn expire(&self, now_ms: i64) -> Vec<Watched> {
        let mut o = self.orders.lock().expect("watch lock");
        let (old, kept): (Vec<Watched>, Vec<Watched>) = std::mem::take(&mut *o).into_iter().partition(|w| now_ms - w.resting.placed_at_ms > WATCH_FOR_MS);
        *o = kept;
        if !old.is_empty() {
            self.save(&o);
        }
        old
    }

    /// Records a check of `order_id`, made with the price at or past the limit or not, and
    /// when the backup timer looks next.
    pub fn checked(&self, order_id: u128, now_ms: i64, next_ms: i64, reached_now: bool) {
        let mut o = self.orders.lock().expect("watch lock");
        if let Some(w) = o.iter_mut().find(|w| w.resting.order_id == order_id) {
            w.checked_ms = now_ms;
            w.next_check_ms = next_ms;
            if reached_now {
                w.reached_checked_ms = now_ms;
            }
        }
        self.save(&o);
    }

    /// Writes the list beside the users store, whole, through a temporary file.
    fn save(&self, orders: &[Watched]) {
        let Some(file) = &self.file else { return };
        let tmp = file.with_extension("json.tmp");
        let written = serde_json::to_vec(orders).map_err(|e| e.to_string()).and_then(|b| std::fs::write(&tmp, b).map_err(|e| e.to_string()));
        if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, file).map_err(|e| e.to_string())) {
            tracing::error!("could not save the limit orders followed ({}): {e}", file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resting(qty: f64, price: f64) -> Resting {
        Resting { order_id: 7, qty, price, placed_at_ms: 0, closing: false, leverage: Some(5), entry: None }
    }

    fn watched(qty: f64, price: f64) -> Watched {
        Watched {
            post_id: "1".into(),
            author_id: "ana".into(),
            exclude: vec![],
            market: "BTC".into(),
            venue: "PopDEX".into(),
            posted_ms: Some(0),
            resting: resting(qty, price),
            next_check_ms: 1_000_000,
            checked_ms: 0,
            reached_checked_ms: 0,
        }
    }

    #[test]
    fn a_limit_is_reached_on_its_own_side() {
        let buy = resting(0.01, 60_000.0);
        assert!(reached(&buy, 59_990.0, 60_000.0) && !reached(&buy, 60_000.0, 60_010.0), "a buy: the ask at or under it");
        let sell = resting(-0.01, 62_000.0);
        assert!(reached(&sell, 62_000.0, 62_010.0) && !reached(&sell, 61_990.0, 62_000.0), "a sell: the bid at or over it");
        assert!((distance(&buy, 62_990.0, 63_000.0) - 0.05).abs() < 1e-9);
        assert_eq!(distance(&buy, 59_000.0, 59_010.0), 0.0);
    }

    #[test]
    fn the_backup_timer_follows_the_distance() {
        assert_eq!((backup_interval_ms(0.2), backup_interval_ms(0.03), backup_interval_ms(0.004)), (600_000, 90_000, 20_000));
    }

    #[test]
    fn an_order_is_due_when_the_price_reaches_it_or_its_timer_runs_out() {
        let w = watched(0.01, 60_000.0);
        assert!(!w.due(50_000, Some((61_000.0, 61_010.0))), "far, timer running");
        assert!(w.due(50_000, Some((59_990.0, 60_000.0))), "the price reached it");
        assert!(Watched { checked_ms: 49_990, ..w.clone() }.due(50_000, Some((59_990.0, 60_000.0))), "at once, however recent the last check");
        assert!(!Watched { reached_checked_ms: 45_000, ..w.clone() }.due(50_000, Some((59_990.0, 60_000.0))), "checked a moment ago, already reached");
        assert!(w.due(1_000_000, None), "the backup timer, even without a price");
    }

    #[test]
    fn the_list_survives_a_restart() {
        let file = std::env::temp_dir().join(format!("pins-watch-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let w = Watch::open(&file).unwrap();
        w.add(watched(0.01, 60_000.0));
        w.add(Watched { market: "ETH".into(), resting: Resting { order_id: 8, ..resting(0.1, 1_500.0) }, ..watched(0.1, 1_500.0) });
        w.checked(7, 5, 99, false);
        let again = Watch::open(&file).unwrap();
        assert_eq!(again.len(), 2);
        assert_eq!(again.all()[0].next_check_ms, 99, "the timer kept");
        assert_eq!(again.drop_market("ana", "ETH"), 1);
        assert_eq!(again.take(8), None, "dropped already: a late result says nothing");
        assert_eq!(Watch::open(&file).unwrap().len(), 1);
        assert_eq!(again.expire(WATCH_FOR_MS + 1).len(), 1, "after 7 days it is let go");
        assert!(Watch::open(&file).unwrap().is_empty());
        let _ = std::fs::remove_file(&file);
    }
}
