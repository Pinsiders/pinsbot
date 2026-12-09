//! Where a trade is executed: PopDEX, on the user's own account through their own agent. A
//! venue knows its own markets: it sizes, checks and sends orders for a [`Market`] in its own
//! terms.

pub mod paper;
pub mod popdex;

use async_trait::async_trait;

use crate::command::Exchange;
use crate::markets::Market;

/// What a venue did with an order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fill {
    /// Base quantity, signed (+ bought, - sold).
    pub qty: f64,
    /// The fill price where the venue reports it, else the touch when the order was sent.
    pub px: f64,
    /// Transaction hash, for live orders.
    pub tx: Option<String>,
    /// False when a live order was sent but its confirmation did not arrive in time.
    pub confirmed: bool,
    /// The leverage the position really has, when it is not the one asked for (PopDEX keeps
    /// a higher leverage under an open position).
    pub leverage: Option<u32>,
    /// When the order filled, in ms since the epoch: the venue's own time where it gives one,
    /// else when the bot learned of it. The reply says how long after the post that was.
    pub filled_at_ms: Option<i64>,
    /// A close's profit or loss, where the venue gives what it takes.
    pub pnl: Option<Pnl>,
}

/// What a closed position made or lost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pnl {
    /// In USD, after the trading fees of the open and the close (the Builder fee included);
    /// funding is left out.
    pub usd: f64,
    /// As a share of the margin the position held (its return on equity), in percent.
    pub roe_pct: Option<f64>,
}

/// A limit order once placed: on the book, or filled at once because it crossed the price.
#[derive(Debug, Clone, PartialEq)]
pub enum Placed {
    Resting(Resting),
    Filled(Fill),
}

/// A limit order on the book, as the limit watcher (`watch.rs`) follows it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Resting {
    pub order_id: u128,
    /// Signed: + buy, - sell.
    pub qty: f64,
    pub price: f64,
    /// When the venue took it (ms since the epoch).
    pub placed_at_ms: i64,
    /// A take-profit close (reduce-only).
    pub closing: bool,
    /// The leverage it opens at, when it opens.
    pub leverage: Option<u32>,
    /// For a close: the position it closes, for the PnL when it fills.
    pub entry: Option<Entry>,
}

/// A position as it stood before a close, enough for that close's PnL.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    /// Signed: + long, - short.
    pub qty: f64,
    pub avg_open: f64,
    /// The opening fees as the venue reports them (PopDEX: a fee paid is negative).
    pub open_fee: f64,
    pub leverage: f64,
    pub margin: f64,
}

/// Where a resting limit order stands.
#[derive(Debug, Clone, PartialEq)]
pub enum LimitState {
    /// Still on the book.
    Open,
    Filled(Fill),
    /// Gone without filling in full: the venue's reason, and what did fill, if anything.
    Cancelled {
        reason: String,
        filled: Option<Fill>,
    },
}

/// Market making waits while trades need the venue's request budget.
pub const BUDGET_BUSY: &str = "the request budget is busy with trades";

/// One quote of a market making run (`maker.rs`): post-only, so it never takes and can never
/// match another order of ours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MakerOrder {
    /// +1 buy, -1 sell.
    pub side: i8,
    /// Base quantity.
    pub qty: f64,
    pub price: f64,
}

/// Where one quote stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrderState {
    pub id: u128,
    /// Base quantity filled so far (unsigned).
    pub filled: f64,
    /// Still on the book.
    pub live: bool,
    /// What it took in fees (trading and Builder, in USD), once it is done; None while it is
    /// live or when the venue does not say.
    pub fee: Option<f64>,
}

/// What a run's closing order did: what it bought (+) or sold (-), at what price, for what fee.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reduced {
    pub qty: f64,
    pub px: f64,
    pub fee: f64,
}

/// What sizing an order in one market needs, in the venue's own terms.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// The market's name on this venue ("BTC", "BTCUSDT"), for its price feed.
    pub quote_key: String,
    /// Size step, in base units.
    pub lot: f64,
    /// Smallest size, in base units.
    pub min_qty: f64,
    /// Smallest position in USD: the venue's own minimum raised to `BOT_MIN_TRADE_USD`.
    pub min_notional: f64,
    pub max_leverage: u32,
    /// Price step; 0 when the venue does not say.
    pub tick: f64,
}

/// A venue's markets.
pub trait Specs: Send + Sync {
    /// The spec for `m`, or why it cannot be traded here (for the reply).
    fn spec(&self, m: &Market) -> Result<Spec, String>;
}

#[async_trait]
pub trait Venue: Send + Sync {
    /// "PopDEX", or "PopDEX paper".
    fn label(&self) -> &'static str;
    fn exchange(&self) -> Exchange;
    /// The account's address, where its orders can come pushed (PopDEX live); None otherwise.
    fn account_address(&self) -> Option<String> {
        None
    }
    /// The market's spec here, or why it cannot be traded here.
    fn spec(&self, m: &Market) -> Result<Spec, String>;
    /// USD available to open a position with.
    async fn available_usd(&self) -> Result<f64, String>;
    /// Reads ahead what `open` on `m` will need, at the same time as the caller reads the
    /// balance, so the two reads cost one wait. Nothing where there is nothing to read.
    async fn prepare(&self, _m: &Market) {}
    /// A market order of `usd` notional on `side` (+1 long, -1 short) at `leverage`.
    async fn open(&self, m: &Market, side: i8, usd: f64, leverage: u32) -> Result<Fill, String>;
    /// Closes the whole position in `m` with a reduce-only market order.
    async fn close(&self, m: &Market) -> Result<Fill, String>;

    /// The best bid and ask in `m`, from prices already polled (no call): the limit watcher
    /// times its checks by how far the price is from a limit.
    fn price(&self, _m: &Market) -> Option<(f64, f64)> {
        None
    }
    /// A limit order of `usd` at `price` on `side`, at `leverage`.
    async fn open_limit(&self, _m: &Market, _side: i8, _usd: f64, _leverage: u32, _price: f64) -> Result<Placed, String> {
        Err(format!("limit orders are not available on {}", self.label()))
    }
    /// A take-profit close: a reduce-only limit order for the whole position at `price`.
    async fn close_limit(&self, _m: &Market, _price: f64) -> Result<Placed, String> {
        Err(format!("limit orders are not available on {}", self.label()))
    }
    /// Cancels every open order in `m`.
    async fn cancel_all(&self, _m: &Market) -> Result<(), String> {
        Err(format!("cancelling is not available on {}", self.label()))
    }
    /// The ids of the account's open orders, as a background read that gives way to trades.
    async fn open_order_ids(&self) -> Result<Vec<u128>, String> {
        Ok(Vec::new())
    }
    /// How a resting order that left the open list ended (a background read).
    async fn limit_outcome(&self, _m: &Market, _r: &Resting) -> Result<LimitState, String> {
        Err(format!("limit orders are not available on {}", self.label()))
    }

    /// A market making run's quotes in `m`: cancels `cancel` (order ids), then places `place`
    /// as post-only orders, back to back. Each placed order's id, or None for one the venue
    /// refused (a post-only order that would have traded at once). Background work: it gives
    /// way to trades when the request budget runs hot (`budget_free`).
    async fn maker_orders(&self, _m: &Market, _cancel: &[u128], _place: &[MakerOrder]) -> Result<Vec<Option<u128>>, String> {
        Err(format!("market making is not available on {}", self.label()))
    }
    /// Where these orders stand, as background reads. An order the venue cannot find yet is
    /// left out.
    async fn order_states(&self, _m: &Market, _ids: &[u128]) -> Result<Vec<OrderState>, String> {
        Err(format!("market making is not available on {}", self.label()))
    }
    /// The position held in `m`, signed base quantity (+ long, - short; 0 when flat).
    async fn position_qty(&self, _m: &Market) -> Result<f64, String> {
        Err(format!("market making is not available on {}", self.label()))
    }
    /// Sets the leverage on `m` where it can; the leverage the account has there afterwards
    /// (PopDEX keeps a higher one under an open position).
    async fn set_leverage(&self, _m: &Market, _leverage: u32) -> Result<u32, String> {
        Err(format!("market making is not available on {}", self.label()))
    }
    /// A reduce-only market order for `qty` (signed: + buys, - sells), to close what a run
    /// holds when it ends.
    async fn reduce_by(&self, _m: &Market, _qty: f64) -> Result<Reduced, String> {
        Err(format!("market making is not available on {}", self.label()))
    }
    /// Whether the account has open orders in `m` other than `own` (the user's own limit
    /// orders): a run never closes into them.
    async fn others_open(&self, _m: &Market, _own: &[u128]) -> Result<bool, String> {
        Ok(false)
    }
    /// Whether background work may use the venue's request budget now: false while trades
    /// need it.
    fn budget_free(&self) -> bool {
        true
    }
}

/// Base quantity for `usd` at `px`, floored to the lot, and its notional.
pub fn size(usd: f64, px: f64, lot: f64) -> (f64, f64) {
    let qty = ((usd / px) / lot + 1e-9).floor() * lot;
    (qty, qty * px)
}

/// The position after rounding down to the lot must reach the market's minimum (its minimum
/// value, and its minimum size at this price). The refusal names the smallest amount that
/// works at this price.
pub fn check_notional(notional: f64, spec: &Spec, px: f64, name: &str) -> Result<(), String> {
    let need = spec.min_notional.max(spec.min_qty * px);
    if notional + 1e-9 < need {
        let step = spec.lot * px;
        // rounded up to the cent, so the amount named really is enough
        let smallest = ((need / step - 1e-9).ceil() * step * 100.0 - 1e-6).ceil() / 100.0;
        let min = if (need - need.round()).abs() < 1e-9 { format!("{need:.0}") } else { format!("{need:.2}") };
        return Err(format!("the smallest {name} trade is ${min}; {name} trades in steps of ${step:.2} at this price, so use ${smallest:.2} or more"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_floor_to_the_lot() {
        let (q, n) = size(10.0, 61_240.0, 0.0001);
        assert!((q - 0.0001).abs() < 1e-12 && (n - 6.124).abs() < 1e-9);
        let (q, _) = size(100.0, 3_000.0, 0.001);
        assert!((q - 0.033).abs() < 1e-12);
    }

    #[test]
    fn the_minimum_names_the_smallest_amount_that_works() {
        let spec = Spec { quote_key: "BTC".into(), lot: 0.0001, min_qty: 0.0001, min_notional: 15.0, max_leverage: 40, tick: 1.0 };
        let e = check_notional(12.0, &spec, 60_000.0, "BTC").unwrap_err();
        assert_eq!(e, "the smallest BTC trade is $15; BTC trades in steps of $6.00 at this price, so use $18.00 or more");
        assert!(check_notional(18.0, &spec, 60_000.0, "BTC").is_ok());
        let e = check_notional(12.0, &spec, 60_010.0, "BTC").unwrap_err();
        assert!(e.ends_with("so use $18.01 or more"), "$18.00 would floor to 0.0002 BTC: {e}");
        // a minimum size worth more than the minimum value sets the floor
        let pepe = Spec { quote_key: "kPEPEUSDT".into(), lot: 1.0, min_qty: 1000.0, min_notional: 15.0, max_leverage: 20, tick: 0.000001 };
        let e = check_notional(16.0, &pepe, 0.02, "KPEPE").unwrap_err();
        assert_eq!(e, "the smallest KPEPE trade is $20; KPEPE trades in steps of $0.02 at this price, so use $20.00 or more");
    }
}
