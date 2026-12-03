//! Shared engine types: user session settings, venue events, client order ids.

use serde::{Deserialize, Serialize};

use crate::config::EngineConfig;
use crate::{Error, Result};

pub use pinmaker_store::SessionMode;

/// Where a session was started from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    #[default]
    Web,
    X,
}

/// A volume session quotes maker orders; a trades session holds positions the user opened by
/// post (market orders) and quotes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionKind {
    #[default]
    Volume,
    Trades,
}

/// What the user sets in the wizard, or what a command on X asks for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionConfig {
    pub markets: Vec<String>,
    /// Margin the session may use, USD.
    pub margin_usd: f64,
    pub leverage: u8,
    /// Size of each quote, USD.
    pub order_usd: f64,
    /// Stop and flatten when the session loses this share of its margin.
    pub daily_loss_limit_pct: f64,
    pub mode: SessionMode,
    /// Stop (cancel, close, verify) once this much volume is done. None runs until stopped.
    #[serde(default)]
    pub target_volume_usd: Option<f64>,
    #[serde(default)]
    pub origin: Origin,
    #[serde(default)]
    pub kind: SessionKind,
}

/// Smallest volume target: a few fills of the smallest order.
pub const MIN_TARGET_USD: f64 = 100.0;
pub const MAX_TARGET_USD: f64 = 10_000_000.0;

pub const MIN_ORDER_USD: f64 = 12.0; // PopDEX's $10 minimum notional plus rounding room
pub const MAX_ORDER_USD: f64 = 250.0;
pub const MAX_LOSS_LIMIT_PCT: f64 = 20.0;

impl SessionConfig {
    pub fn validate(&self, cfg: &EngineConfig) -> Result<()> {
        if self.markets.is_empty() {
            return Err(Error::Invalid("pick at least one market".into()));
        }
        let mut seen = std::collections::HashSet::new();
        for m in &self.markets {
            let Some(info) = cfg.markets.get(m) else {
                return Err(Error::Invalid(format!("unknown market {m}")));
            };
            if !seen.insert(m) {
                return Err(Error::Invalid(format!("{m} is listed twice")));
            }
            if self.leverage > info.max_leverage {
                return Err(Error::Invalid(format!("{m} allows at most {}x", info.max_leverage)));
            }
        }
        if self.leverage == 0 || self.leverage > cfg.risk.max_leverage {
            return Err(Error::Invalid(format!("leverage must be 1x to {}x", cfg.risk.max_leverage)));
        }
        if !(MIN_ORDER_USD..=MAX_ORDER_USD).contains(&self.order_usd) {
            return Err(Error::Invalid(format!("order size must be ${MIN_ORDER_USD:.0} to ${MAX_ORDER_USD:.0}")));
        }
        // a trades session quotes nothing; its exposure cap is margin x leverage
        let quotes = match self.kind {
            SessionKind::Volume => 2.0 * self.order_usd * self.markets.len() as f64,
            SessionKind::Trades => MIN_ORDER_USD,
        };
        if !(self.margin_usd.is_finite() && self.margin_usd >= quotes / f64::from(self.leverage)) {
            return Err(Error::Invalid("margin is too small for two quotes per market at this leverage".into()));
        }
        if !(self.daily_loss_limit_pct > 0.0 && self.daily_loss_limit_pct <= MAX_LOSS_LIMIT_PCT) {
            return Err(Error::Invalid(format!("daily loss limit must be above 0% and at most {MAX_LOSS_LIMIT_PCT:.0}%")));
        }
        if let Some(t) = self.target_volume_usd
            && !(t.is_finite() && (MIN_TARGET_USD..=MAX_TARGET_USD).contains(&t))
        {
            return Err(Error::Invalid(format!("volume target must be ${MIN_TARGET_USD:.0} to ${MAX_TARGET_USD:.0}")));
        }
        Ok(())
    }

    pub fn max_loss_usd(&self) -> f64 {
        self.margin_usd * self.daily_loss_limit_pct / 100.0
    }

    /// Inventory scale for skew: half the leveraged margin per market, within [4 quotes, $2k].
    pub fn qmax_usd(&self) -> f64 {
        let per_market = self.margin_usd * f64::from(self.leverage) / self.markets.len() as f64 * 0.5;
        per_market.clamp(4.0 * self.order_usd, 2_000.0_f64.max(4.0 * self.order_usd))
    }

    /// Hard position cap per market (kill switch): 1.5 x the skew scale, or for a trades
    /// session 1.5 x the exposure cap.
    pub fn max_position_usd(&self) -> f64 {
        match self.kind {
            SessionKind::Volume => self.qmax_usd() * 1.5,
            SessionKind::Trades => self.trade_exposure_usd() * 1.5,
        }
    }

    /// Most a trades session may hold in open positions, all markets together.
    pub fn trade_exposure_usd(&self) -> f64 {
        self.margin_usd * f64::from(self.leverage)
    }
}

/// What the venue (paper or PopDEX) tells a session about its orders.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum VenueEvent {
    Accepted { oid: u64 },
    Rejected { oid: u64, reason: String },
    Cancelled { oid: u64 },
    Filled { oid: Option<u64>, exec_id: String, market: String, side: i8, px: f64, qty: f64, fee: f64, maker: bool, ts_ms: i64 },
    Position { market: String, qty: f64 },
    Connected { connected: bool },
}

/// `pm-{session}-{oid}` for quotes, `pm-{session}-x{n}` for exits, `pm-{session}-m{n}` for
/// trades the user asked for (PopDEX allows 32 chars).
pub fn quote_cloid(session: i64, oid: u64) -> String {
    format!("pm-{session}-{oid}")
}

pub fn exit_cloid(session: i64, n: u64) -> String {
    format!("pm-{session}-x{n}")
}

/// (session, Some(oid)) for a quote, (session, None) for an exit order; None if not ours.
pub fn parse_cloid(s: &str) -> Option<(i64, Option<u64>)> {
    let rest = s.strip_prefix("pm-")?;
    let (sid, tail) = rest.split_once('-')?;
    let sid = sid.parse().ok()?;
    if let Some(n) = tail.strip_prefix('x').or_else(|| tail.strip_prefix('m')) {
        n.parse::<u64>().ok()?;
        return Some((sid, None));
    }
    Some((sid, Some(tail.parse().ok()?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_ids_round_trip_and_fit_popdex() {
        let s = quote_cloid(9_999_999_999, 99_999_999_999_999_999);
        assert!(s.len() <= 32, "{s}");
        assert_eq!(parse_cloid(&s), Some((9_999_999_999, Some(99_999_999_999_999_999))));
        assert_eq!(parse_cloid(&exit_cloid(7, 2)), Some((7, None)));
        assert_eq!(parse_cloid("pm-7-m3"), Some((7, None)));
        assert_eq!(parse_cloid("vesper-1-2"), None);
        assert_eq!(parse_cloid("pm-1-abc"), None);
        assert!(pinmaker_popdex::calls::client_order_id(&s).is_ok());
    }
}
