//! `config/*.toml`: fee terms, markets and sessions, risk defaults, estimate inputs.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use pinmaker_core::MarketSpec;
use pinmaker_core::sessions::SessionCalendar;
use pinmaker_popdex::calls::MarketRef;
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Platform {
    pub builder_fee_bps: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Referral {
    pub code: String,
    pub rebate_rate: f64,
    pub megapop_share: f64,
    pub share_back: f64,
    pub share_back_min: f64,
    pub share_back_max: f64,
}

impl Referral {
    /// Share of each PopDEX fee that comes back to the user: share_back x rebate x (1 - MegaPop).
    pub fn cashback_rate(&self) -> f64 {
        self.cashback_rate_with(self.share_back)
    }
    pub fn cashback_rate_with(&self, share_back: f64) -> f64 {
        share_back * self.rebate_rate * (1.0 - self.megapop_share)
    }
    /// What Pinsider keeps of each fee.
    pub fn pinsider_rate(&self) -> f64 {
        (1.0 - self.share_back) * self.rebate_rate * (1.0 - self.megapop_share)
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FeesFile {
    pub platform: Platform,
    pub referral: Referral,
}

#[derive(Debug, Clone, Deserialize)]
struct MarketFile {
    symbol_id: u16,
    tick: f64,
    lot: f64,
    min_notional: f64,
    max_leverage: u8,
    session: String,
    reference: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct SessionFile {
    tz: String,
    buffer_minutes: i64,
    weekly: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    holidays: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
struct MarketsFile {
    markets: BTreeMap<String, MarketFile>,
    #[serde(default)]
    sessions: HashMap<String, SessionFile>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct RiskDefaults {
    pub leverage: u8,
    pub max_leverage: u8,
    pub order_usd: f64,
    pub daily_loss_limit_pct: f64,
    pub max_feed_silence_ms: i64,
    pub max_mark_index_bps: f64,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct AgentTerms {
    pub expiry_days: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct RiskFile {
    defaults: RiskDefaults,
    agents: AgentTerms,
}

/// Inputs for the pre-start estimate panel (labelled as estimates in the UI).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EstimateFile {
    pub source: String,
    /// Maker fills per hour per market while quoting, measured in Phase 2.
    pub fills_per_hour: BTreeMap<String, f64>,
    /// Execution cost beyond fees (adverse selection minus edge), bps of volume: [low, high].
    pub execution_cost_bps: [f64; 2],
    pub usd_per_ticket: f64,
    pub ticket_ev_usd: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MarketInfo {
    pub symbol: String,
    pub symbol_id: u16,
    pub tick: f64,
    pub lot: f64,
    pub min_notional: f64,
    pub max_leverage: u8,
    pub session: String,
    pub reference: Option<String>,
    pub price_decimals: usize,
    pub qty_decimals: usize,
}

impl MarketInfo {
    pub fn spec(&self) -> MarketSpec {
        MarketSpec { tick: self.tick, lot: self.lot, min_notional: self.min_notional }
    }
    pub fn market_ref(&self) -> MarketRef {
        MarketRef { symbol_id: self.symbol_id, price_decimals: self.price_decimals, qty_decimals: self.qty_decimals }
    }
}

/// Decimal places of a step such as 0.0001 (4) or 1.0 (0).
pub fn step_decimals(step: f64) -> usize {
    (0..=12).find(|&d| ((step * 10f64.powi(d as i32)).round() - step * 10f64.powi(d as i32)).abs() < 1e-9).unwrap_or(12)
}

#[derive(Debug, Clone)]
pub struct Calendar {
    pub calendar: SessionCalendar,
    pub buffer_ms: i64,
}

#[derive(Debug, Clone)]
pub struct EngineConfig {
    pub fees: FeesFile,
    pub markets: BTreeMap<String, MarketInfo>,
    pub calendars: HashMap<String, Calendar>,
    pub risk: RiskDefaults,
    pub agents: AgentTerms,
    pub estimate: EstimateFile,
}

fn read<T: serde::de::DeserializeOwned>(dir: &Path, name: &str) -> Result<T> {
    let p = dir.join(name);
    let s = std::fs::read_to_string(&p).map_err(|e| Error::Config(format!("{}: {e}", p.display())))?;
    toml::from_str(&s).map_err(|e| Error::Config(format!("{}: {e}", p.display())))
}

impl EngineConfig {
    pub fn load(dir: &Path) -> Result<Self> {
        let fees: FeesFile = read(dir, "fees.toml")?;
        let mf: MarketsFile = read(dir, "markets.toml")?;
        let rf: RiskFile = read(dir, "risk.toml")?;
        let estimate: EstimateFile = read(dir, "estimate.toml")?;
        let mut calendars = HashMap::new();
        for (name, s) in &mf.sessions {
            let weekly: Vec<(&str, Vec<&str>)> = s.weekly.iter().map(|(d, v)| (d.as_str(), v.iter().map(String::as_str).collect())).collect();
            let holidays: Vec<(&str, Vec<&str>)> = s.holidays.iter().map(|(d, v)| (d.as_str(), v.iter().map(String::as_str).collect())).collect();
            let calendar = SessionCalendar::from_spec(&s.tz, &weekly, &holidays).map_err(|e| Error::Config(format!("session {name}: {e}")))?;
            calendars.insert(name.clone(), Calendar { calendar, buffer_ms: s.buffer_minutes * 60_000 });
        }
        let markets = mf
            .markets
            .into_iter()
            .map(|(symbol, m)| {
                if m.session != "crypto" && !calendars.contains_key(&m.session) {
                    return Err(Error::Config(format!("{symbol}: unknown session {:?}", m.session)));
                }
                let info = MarketInfo {
                    price_decimals: step_decimals(m.tick),
                    qty_decimals: step_decimals(m.lot),
                    symbol: symbol.clone(),
                    symbol_id: m.symbol_id,
                    tick: m.tick,
                    lot: m.lot,
                    min_notional: m.min_notional,
                    max_leverage: m.max_leverage,
                    session: m.session,
                    reference: m.reference,
                };
                Ok((symbol, info))
            })
            .collect::<Result<BTreeMap<_, _>>>()?;
        let cfg = Self { fees, markets, calendars, risk: rf.defaults, agents: rf.agents, estimate };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        let r = &self.fees.referral;
        if !(r.share_back_min..=r.share_back_max).contains(&r.share_back) || r.share_back_min < 0.0 || r.share_back_max > 1.0 {
            return Err(Error::Config(format!(
                "referral share_back {} must be inside [{}, {}] and [0, 1]",
                r.share_back, r.share_back_min, r.share_back_max
            )));
        }
        if !(0.0..=1.0).contains(&r.rebate_rate) || !(0.0..1.0).contains(&r.megapop_share) {
            return Err(Error::Config("referral rebate_rate and megapop_share must be fractions".into()));
        }
        if self.fees.platform.builder_fee_bps != 0.0 {
            // the builder-fee path exists in calldata but is off until the owner decides otherwise
            return Err(Error::Config("builder_fee_bps must be 0 at launch".into()));
        }
        if self.risk.leverage == 0 || self.risk.leverage > self.risk.max_leverage {
            return Err(Error::Config("risk.defaults.leverage must be 1 to max_leverage".into()));
        }
        Ok(())
    }

    /// Whether a market may be quoted now (crypto: always; RWA: open and not near a change).
    pub fn tradeable_fn(&self, market: &str) -> Option<Box<dyn Fn(i64) -> bool + Send + Sync>> {
        let m = self.markets.get(market)?;
        let cal = self.calendars.get(&m.session)?.clone();
        Some(Box::new(move |t| cal.calendar.tradeable(t, cal.buffer_ms)))
    }

    pub fn session_open(&self, market: &str, t_ms: i64) -> bool {
        match self.markets.get(market).and_then(|m| self.calendars.get(&m.session)) {
            Some(c) => c.calendar.tradeable(t_ms, c.buffer_ms),
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals_from_steps() {
        assert_eq!([step_decimals(1.0), step_decimals(0.1), step_decimals(0.001), step_decimals(0.0001)], [0, 1, 3, 4]);
    }

    #[test]
    fn repo_config_loads_and_cashback_is_24_percent() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
        let c = EngineConfig::load(&dir).unwrap();
        assert_eq!(c.markets.len(), 4);
        let btc = &c.markets["BTCUSDT"];
        assert_eq!((btc.symbol_id, btc.price_decimals, btc.qty_decimals), (20000, 0, 4));
        let r = &c.fees.referral;
        assert!((r.cashback_rate() - 0.24).abs() < 1e-12, "{}", r.cashback_rate());
        assert!((r.pinsider_rate() - 0.06).abs() < 1e-12);
        assert!((r.cashback_rate_with(1.0) - 0.30).abs() < 1e-12);
        // VIP 0 maker: $100 per $1M, $76 after cashback
        assert!((100.0 * (1.0 - r.cashback_rate()) - 76.0).abs() < 1e-9);
        // US index perps pause on Thanksgiving afternoon (2026-11-26 13:00 to 18:00 New York)
        let t = 1_795_723_200_000; // 2026-11-26 15:00 New York (20:00 UTC)
        assert!(!c.session_open("US500USDT", t) && c.session_open("BTCUSDT", t));
    }

    #[test]
    fn share_back_outside_the_owner_range_is_refused() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
        let mut c = EngineConfig::load(&dir).unwrap();
        c.fees.referral.share_back = 0.5;
        assert!(c.validate().is_err());
        c.fees.referral.share_back = 1.0;
        assert!(c.validate().is_ok());
    }
}
