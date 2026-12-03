//! Quote placement (spec v1), tick and lot aware. Pure function of its inputs.

use serde::{Deserialize, Serialize};

use crate::num::{ceil_to, decimals, floor_to, round_dp};
use crate::params::StrategyParams;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub px: f64,
    pub sz: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Quotes {
    pub bid: Option<Quote>,
    pub ask: Option<Quote>,
}

impl Quotes {
    pub fn none() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct QuoteInputs {
    pub best_bid: f64,
    pub best_ask: f64,
    pub tick: f64,
    pub lot: f64,
    pub min_notional: f64,
    /// Smoothed half-spread, in price units.
    pub half_spread: f64,
    /// Own position in base units (signed).
    pub position: f64,
    /// Inventory used for skew, incl. the cross-market term (signed, USD).
    pub q_eff_usd: f64,
    #[serde(default)]
    pub high_vol: bool,
    #[serde(default)]
    pub pull_bid: bool,
    #[serde(default)]
    pub pull_ask: bool,
}

pub fn compute_quotes(p: &StrategyParams, x: &QuoteInputs) -> Quotes {
    let mid = (x.best_bid + x.best_ask) / 2.0;
    let hs = x.half_spread.max(p.min_half_spread_ticks * x.tick);
    let d = p.mult * hs * if x.high_vol { p.highvol_widen } else { 1.0 };
    let ratio = if p.qmax_usd > 0.0 { (x.q_eff_usd / p.qmax_usd).clamp(-1.0, 1.0) } else { 0.0 };
    let shift = -p.skew_k * hs * ratio;

    let tick_dp = decimals(x.tick);
    // Round away from fair, then never cross the visible opposite touch (post-only safety).
    let bid_px = floor_to(mid - d + shift, x.tick).min(round_dp(x.best_ask - x.tick, tick_dp));
    let ask_px = ceil_to(mid + d + shift, x.tick).max(round_dp(x.best_bid + x.tick, tick_dp));

    let q_usd = x.position * mid;
    let base = floor_to(p.order_usd / mid, x.lot);
    let sized = |room_usd: f64| -> Option<f64> {
        let sz = base.min(floor_to(room_usd.max(0.0) / mid, x.lot));
        (sz > 0.0 && sz * mid >= x.min_notional).then_some(sz)
    };

    // At |q| = qmax drop the side that would grow the position; otherwise cap the size
    // so a fill cannot push |q| past qmax.
    let bid = (!x.pull_bid && q_usd < p.qmax_usd)
        .then(|| sized(p.qmax_usd - q_usd))
        .flatten()
        .map(|sz| Quote { px: bid_px, sz });
    let ask = (!x.pull_ask && q_usd > -p.qmax_usd)
        .then(|| sized(p.qmax_usd + q_usd))
        .flatten()
        .map(|sz| Quote { px: ask_px, sz });
    Quotes { bid, ask }
}
