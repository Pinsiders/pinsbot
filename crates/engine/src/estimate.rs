//! Pre-start estimate: expected volume, fees, cashback, execution cost and tickets for a
//! plan, from the Phase 2 measurements in `config/estimate.toml`. Shown as a range and
//! labelled as an estimate; the cabinet then shows the user's real numbers.

use pinmaker_core::fees;
use serde::Serialize;

use crate::config::EngineConfig;
use crate::types::SessionConfig;

#[derive(Debug, Clone, Serialize)]
pub struct MarketEstimate {
    pub market: String,
    pub fills_per_hour: f64,
    pub open_hours_per_day: f64,
    pub volume_per_day_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Estimate {
    pub source: String,
    pub vip_level: usize,
    pub maker_fee_bps: f64,
    pub cashback_rate: f64,
    pub volume_per_day_usd: f64,
    pub fees_per_day_usd: f64,
    pub cashback_per_day_usd: f64,
    pub net_fees_per_day_usd: f64,
    /// [low, high]
    pub execution_cost_per_day_usd: [f64; 2],
    pub total_cost_per_day_usd: [f64; 2],
    pub cost_per_million_usd: [f64; 2],
    pub fees_per_million_usd: f64,
    pub tickets_per_week: f64,
    pub cost_per_ticket_usd: [f64; 2],
    pub ticket_ev_usd: f64,
    pub markets: Vec<MarketEstimate>,
}

/// Share of the next week each market is quotable (sampled every 5 minutes).
pub fn open_hours_per_day(cfg: &EngineConfig, market: &str, from_ms: i64) -> f64 {
    let step = 300_000;
    let n = 7 * 24 * 12;
    let open = (0..n).filter(|i| cfg.session_open(market, from_ms + i * step)).count();
    open as f64 / n as f64 * 24.0
}

pub fn estimate(cfg: &EngineConfig, plan: &SessionConfig, vip_level: usize, now_ms: i64) -> Estimate {
    let e = &cfg.estimate;
    let maker = fees::maker_rate(vip_level.min(fees::VIP_TIERS.len() - 1));
    let cashback_rate = cfg.fees.referral.cashback_rate();
    let markets: Vec<MarketEstimate> = plan
        .markets
        .iter()
        .map(|m| {
            let fills_per_hour = e.fills_per_hour.get(m).copied().unwrap_or(0.0);
            let hours = open_hours_per_day(cfg, m, now_ms);
            MarketEstimate { market: m.clone(), fills_per_hour, open_hours_per_day: hours, volume_per_day_usd: fills_per_hour * hours * plan.order_usd }
        })
        .collect();
    let vol: f64 = markets.iter().map(|m| m.volume_per_day_usd).sum();
    let fees_day = vol * maker;
    let cashback = fees_day.max(0.0) * cashback_rate;
    let net = fees_day - cashback;
    let exec = e.execution_cost_bps.map(|b| vol * b / 1e4);
    let total = exec.map(|x| x + net);
    let per_m = |x: f64| if vol > 0.0 { x / vol * 1e6 } else { 0.0 };
    let cost_per_million = total.map(per_m);
    Estimate {
        source: e.source.clone(),
        vip_level,
        maker_fee_bps: maker * 1e4,
        cashback_rate,
        volume_per_day_usd: vol,
        fees_per_day_usd: fees_day,
        cashback_per_day_usd: cashback,
        net_fees_per_day_usd: net,
        execution_cost_per_day_usd: exec,
        total_cost_per_day_usd: total,
        cost_per_million_usd: cost_per_million,
        fees_per_million_usd: per_m(net),
        tickets_per_week: (vol * 7.0 / e.usd_per_ticket).min(10_000.0),
        cost_per_ticket_usd: cost_per_million.map(|c| c * e.usd_per_ticket / 1e6),
        ticket_ev_usd: e.ticket_ev_usd,
        markets,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::types::SessionMode;

    #[test]
    fn btc_eth_at_25_dollars() {
        let cfg = EngineConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap();
        let plan = SessionConfig {
            markets: vec!["BTCUSDT".into(), "ETHUSDT".into()],
            margin_usd: 1_000.0,
            leverage: 3,
            order_usd: 25.0,
            daily_loss_limit_pct: 5.0,
            mode: SessionMode::Paper,
            target_volume_usd: None,
            origin: Default::default(),
            kind: Default::default(),
        };
        let e = estimate(&cfg, &plan, 0, 1_795_723_200_000);
        // 2 markets x 122 fills/h x 24 h x $25
        assert!((e.volume_per_day_usd - 146_400.0).abs() < 1e-6, "{}", e.volume_per_day_usd);
        assert!((e.fees_per_million_usd - 76.0).abs() < 1e-9, "fees after 24% cashback");
        assert!((e.cost_per_million_usd[0] - 186.0).abs() < 1e-9 && (e.cost_per_million_usd[1] - 286.0).abs() < 1e-9);
        assert!((e.cost_per_ticket_usd[0] - 186.0 * 0.03).abs() < 1e-9);
        // US index perps are quotable about 22 hours on a normal weekday, none on Saturday
        let us = open_hours_per_day(&cfg, "US500USDT", 1_795_723_200_000);
        assert!(us > 12.0 && us < 22.0, "{us}");
    }
}
