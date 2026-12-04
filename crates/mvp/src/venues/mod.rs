//! Where a trade is executed. Only PopDEX is active; the other exchanges a command may name

pub mod popdex;

use async_trait::async_trait;

use crate::command::Exchange;
use crate::markets::MarketInfo;

/// What a venue did with an order.
#[derive(Debug, Clone, PartialEq)]
pub struct Fill {
    /// Base quantity, signed (+ bought, - sold).
    pub qty: f64,
    /// Approximate price (the touch when the order was sent).
    pub px: f64,
    /// Transaction hash, for live orders.
    pub tx: Option<String>,
    /// False when a live order was sent but its receipt did not arrive in time.
    pub confirmed: bool,
}

#[async_trait]
pub trait Venue: Send + Sync {
    /// "PopDEX" or "PopDEX paper".
    fn label(&self) -> &'static str;
    /// USD available to open a position with.
    async fn available_usd(&self) -> Result<f64, String>;
    /// A market order of `usd` notional on `side` (+1 long, -1 short) at `leverage`.
    async fn open(&self, m: &MarketInfo, side: i8, usd: f64, leverage: u32) -> Result<Fill, String>;
    /// Closes the whole position in `m` with a reduce-only market order.
    async fn close(&self, m: &MarketInfo) -> Result<Fill, String>;
}

/// Whether trades on this exchange are executed. Only PopDEX, for now.
pub fn is_active(e: Exchange) -> bool {
    e == Exchange::PopDex
}

/// Base quantity for `usd` at `px`, floored to the lot, and its notional.
pub fn size(usd: f64, px: f64, lot: f64) -> (f64, f64) {
    let qty = ((usd / px) / lot + 1e-9).floor() * lot;
    (qty, qty * px)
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
}
