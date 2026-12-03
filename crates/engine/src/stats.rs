//! Per-session analytics from the user's own fills: volume, fees, cashback, 5 s markouts,
//! mark-to-market P&L, cost per $1M and per ticket.

use std::collections::{BTreeMap, VecDeque};

use serde::Serialize;

pub const MARKOUT_MS: i64 = 5_000;

#[derive(Debug, Clone, Default, Serialize)]
pub struct MarketStats {
    pub fills: u64,
    pub maker_fills: u64,
    pub volume_usd: f64,
    pub maker_volume_usd: f64,
    pub taker_volume_usd: f64,
    /// USD paid to PopDEX (negative = rebate).
    pub fees_usd: f64,
    /// Base units, signed.
    pub position: f64,
    /// -sum(side * px * qty): cash from trading, before fees.
    pub cash_usd: f64,
    pub markout_usd: f64,
    pub markout_fills: u64,
    pub markout_volume_usd: f64,
    pub markout_fees_usd: f64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Totals {
    pub fills: u64,
    pub volume_usd: f64,
    pub maker_share: f64,
    pub fees_usd: f64,
    /// Estimated: fees x the referral cashback rate. Paid by PopDEX, not by Pinmaker.
    pub cashback_usd: f64,
    pub net_fees_usd: f64,
    /// Mark-to-market P&L on the venue (excludes cashback).
    pub pnl_usd: f64,
    pub pnl_with_cashback_usd: f64,
    /// From realized P&L including open inventory; noisy over short runs.
    pub cost_per_million_usd: Option<f64>,
    /// From 5 s markouts minus net fees; the steadier estimate.
    pub markout_cost_per_million_usd: Option<f64>,
    pub tickets_est: f64,
    pub cost_per_ticket_usd: Option<f64>,
}

#[derive(Debug, Clone)]
struct PendingMarkout {
    due_ms: i64,
    exec_id: String,
    market: String,
    side: i8,
    px: f64,
    qty: f64,
    fee: f64,
}

#[derive(Debug, Clone)]
pub struct Stats {
    pub markets: BTreeMap<String, MarketStats>,
    pub cashback_rate: f64,
    pub usd_per_ticket: f64,
    pending: VecDeque<PendingMarkout>,
}

impl Stats {
    pub fn new(markets: &[String], cashback_rate: f64, usd_per_ticket: f64) -> Self {
        Self {
            markets: markets.iter().map(|m| (m.clone(), MarketStats::default())).collect(),
            cashback_rate,
            usd_per_ticket,
            pending: VecDeque::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_fill(&mut self, ts_ms: i64, exec_id: &str, market: &str, side: i8, px: f64, qty: f64, fee: f64, maker: bool) {
        let s = self.markets.entry(market.to_string()).or_default();
        let notional = px * qty;
        s.fills += 1;
        s.volume_usd += notional;
        if maker {
            s.maker_fills += 1;
            s.maker_volume_usd += notional;
        } else {
            s.taker_volume_usd += notional;
        }
        s.fees_usd += fee;
        s.position += f64::from(side) * qty;
        s.cash_usd -= f64::from(side) * notional;
        self.pending.push_back(PendingMarkout { due_ms: ts_ms + MARKOUT_MS, exec_id: exec_id.to_string(), market: market.to_string(), side, px, qty, fee });
    }

    /// Resolves markouts that are due, using the current mid of each market.
    /// Returns (exec_id, markout USD) for each resolved fill.
    pub fn resolve_markouts(&mut self, now_ms: i64, mid: impl Fn(&str) -> Option<f64>) -> Vec<(String, f64)> {
        let mut out = Vec::new();
        let mut keep = VecDeque::new();
        while let Some(p) = self.pending.pop_front() {
            if p.due_ms > now_ms {
                keep.push_back(p);
                continue;
            }
            let Some(m) = mid(&p.market) else {
                keep.push_back(p);
                continue;
            };
            let mo = f64::from(p.side) * (m - p.px) * p.qty;
            let s = self.markets.entry(p.market.clone()).or_default();
            s.markout_usd += mo;
            s.markout_fills += 1;
            s.markout_volume_usd += p.px * p.qty;
            s.markout_fees_usd += p.fee;
            out.push((p.exec_id, mo));
        }
        self.pending = keep;
        out
    }

    pub fn pending_markouts(&self) -> usize {
        self.pending.len()
    }

    pub fn totals(&self, mid: impl Fn(&str) -> Option<f64>) -> Totals {
        let (mut fills, mut vol, mut maker_vol, mut fees, mut pnl) = (0, 0.0, 0.0, 0.0, 0.0);
        let (mut mo, mut mo_vol, mut mo_fees) = (0.0, 0.0, 0.0);
        for (m, s) in &self.markets {
            fills += s.fills;
            vol += s.volume_usd;
            maker_vol += s.maker_volume_usd;
            fees += s.fees_usd;
            let inv = if s.position == 0.0 { 0.0 } else { mid(m).map_or(0.0, |p| s.position * p) };
            pnl += s.cash_usd + inv - s.fees_usd;
            mo += s.markout_usd;
            mo_vol += s.markout_volume_usd;
            mo_fees += s.markout_fees_usd;
        }
        let cashback = fees.max(0.0) * self.cashback_rate;
        let per_m = |cost: f64, v: f64| (v > 0.0).then(|| cost / v * 1e6);
        let cost_per_million = per_m(-(pnl + cashback), vol);
        let mo_cashback = mo_fees.max(0.0) * self.cashback_rate;
        Totals {
            fills,
            volume_usd: vol,
            maker_share: if vol > 0.0 { maker_vol / vol } else { 0.0 },
            fees_usd: fees,
            cashback_usd: cashback,
            net_fees_usd: fees - cashback,
            pnl_usd: pnl,
            pnl_with_cashback_usd: pnl + cashback,
            cost_per_million_usd: cost_per_million,
            markout_cost_per_million_usd: per_m(-(mo - mo_fees + mo_cashback), mo_vol),
            tickets_est: vol / self.usd_per_ticket,
            cost_per_ticket_usd: cost_per_million.map(|c| c * self.usd_per_ticket / 1e6),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_costs_spread_fees_and_markouts() {
        let mut s = Stats::new(&["BTCUSDT".into()], 0.24, 30_000.0);
        // buy 0.01 at 100, sell 0.01 at 101: +0.01 trading, fees 1 bps of each side
        s.on_fill(0, "1", "BTCUSDT", 1, 100.0, 0.01, 0.0001, true);
        s.on_fill(1_000, "2", "BTCUSDT", -1, 101.0, 0.01, 0.000101, true);
        let t = s.totals(|_| Some(100.5));
        assert!((t.volume_usd - 2.01).abs() < 1e-12);
        assert!((t.pnl_usd - (0.01 - 0.000201)).abs() < 1e-12);
        assert!((t.cashback_usd - 0.000201 * 0.24).abs() < 1e-15);
        assert_eq!(t.maker_share, 1.0);
        assert!(t.cost_per_million_usd.unwrap() < 0.0, "a profitable round trip has negative cost");
        // markouts resolve only once due and only with a mid
        assert!(s.resolve_markouts(4_999, |_| Some(99.0)).is_empty());
        assert!(s.resolve_markouts(5_000, |_| None).is_empty());
        let r = s.resolve_markouts(6_000, |_| Some(99.0));
        assert_eq!(r.len(), 2);
        assert!((r[0].1 - (99.0 - 100.0) * 0.01).abs() < 1e-12); // bought, price fell
        assert!((r[1].1 - (101.0 - 99.0) * 0.01).abs() < 1e-12); // sold, price fell
        assert_eq!(s.pending_markouts(), 0);
    }

    #[test]
    fn open_inventory_is_marked_to_mid() {
        let mut s = Stats::new(&["ETHUSDT".into()], 0.24, 30_000.0);
        s.on_fill(0, "1", "ETHUSDT", 1, 3_000.0, 0.01, 0.003, true);
        let t = s.totals(|_| Some(2_990.0));
        assert!((t.pnl_usd - (-0.1 - 0.003)).abs() < 1e-9);
        assert!((t.tickets_est - 30.0 / 30_000.0).abs() < 1e-15);
    }
}
