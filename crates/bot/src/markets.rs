//! Markets: a canonical ticker per market, and PopDEX's catalog of every market it lists,
//! loaded from its API.
//!
//! - A [`Market`] is a canonical uppercase ticker, PopDEX's base token ("BTC", "TECH100",
//!   "KPEPE"). The catalog is keyed by it.
//! - The words a post may use for a market are the codes in `codes.rs` plus every ticker the
//!   catalog lists ([`Catalog`]), so a new PopDEX market works by its symbol at once.
//! - PopDEX's catalog comes from `GET /api/v1/config/symbols` (tick, lot, minimums) and
//!   `GET /api/v1/config/futures-tier` (the first tier's leverage is the maximum). It is
//!   loaded at start and refreshed every hour; a failed refresh keeps the last good list.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, RwLock};

use bot_popdex::calls::MarketRef;
use bot_popdex::rest::{FuturesTier, SymbolConfig};

use crate::venues::{self, Specs};

/// A market, by its canonical ticker: uppercase, without a quote token.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Market(Arc<str>);

/// What the parser asks the catalog: whether PopDEX lists a ticker (uppercase).
pub trait Catalog {
    fn lists(&self, ticker: &str) -> bool;
}

impl Market {
    pub fn new(ticker: &str) -> Self {
        Self(Arc::from(ticker.trim().to_uppercase().as_str()))
    }

    pub fn name(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Market {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One PopDEX futures market, with what an order needs.
#[derive(Debug, Clone, PartialEq)]
pub struct MarketInfo {
    pub market: Market,
    /// PopDEX's symbol ("BTCUSDT"), for its feeds.
    pub symbol: String,
    pub symbol_id: u16,
    pub tick: f64,
    pub lot: f64,
    pub min_qty: f64,
    /// PopDEX's own minimum position value.
    pub min_notional: f64,
    pub max_leverage: u32,
    /// The leverage an account has on this market until it sets one.
    pub default_leverage: u32,
}

impl MarketInfo {
    pub fn market_ref(&self) -> MarketRef {
        MarketRef { symbol_id: self.symbol_id, price_decimals: decimals(self.tick), qty_decimals: decimals(self.lot) }
    }
}

/// Digits after the point in a step such as 0.0001 (4) or 1.0 (0).
fn decimals(step: f64) -> usize {
    let mut d = 0;
    let mut x = step;
    while (x - x.round()).abs() > 1e-9 && d < 12 {
        x *= 10.0;
        d += 1;
    }
    d
}

fn num(s: &str, what: &str, symbol: &str) -> Result<f64, String> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).ok_or_else(|| format!("{symbol}: unreadable {what} {s:?}"))
}

/// Every market PopDEX lists, by canonical ticker.
pub struct Markets {
    by_market: RwLock<HashMap<Market, MarketInfo>>,
    /// `BOT_MIN_TRADE_USD`: a market's minimum is raised to it.
    min_trade_usd: f64,
}

impl Markets {
    pub fn new(min_trade_usd: f64) -> Self {
        Self { by_market: RwLock::default(), min_trade_usd }
    }

    /// Reads PopDEX's symbols and leverage tiers: every market that is trading, with its
    /// specs. Markets PopDEX lists twice under one ticker keep the first. Returns the markets.
    pub fn parse(symbols: &[SymbolConfig], tiers: &[FuturesTier]) -> Result<Vec<MarketInfo>, String> {
        let max_lev: HashMap<&str, u32> =
            tiers.iter().filter_map(|t| t.tiers.iter().filter_map(|r| r.leverage.trim().parse::<u32>().ok()).max().map(|l| (t.symbol.as_str(), l))).collect();
        let mut out: Vec<MarketInfo> = Vec::new();
        for s in symbols.iter().filter(|s| s.status == "Trading") {
            let base = if s.base_token.is_empty() { s.symbol.trim_end_matches("USDT") } else { s.base_token.as_str() };
            let market = Market::new(base);
            if out.iter().any(|m| m.market == market) {
                continue;
            }
            let symbol_id = s.symbol_id.trim().parse::<u16>().map_err(|_| format!("{}: symbol id {:?} is out of range", s.symbol, s.symbol_id))?;
            let default_lev = s.default_leverage.trim().parse::<u32>().unwrap_or(1);
            out.push(MarketInfo {
                market,
                symbol: s.symbol.clone(),
                symbol_id,
                tick: num(&s.tick_size, "tick", &s.symbol)?,
                lot: num(&s.lot_size, "lot", &s.symbol)?,
                min_qty: num(&s.min_qty, "minimum quantity", &s.symbol)?,
                min_notional: num(&s.min_notional, "minimum notional", &s.symbol)?,
                max_leverage: max_lev.get(s.symbol.as_str()).copied().unwrap_or(default_lev).max(1),
                default_leverage: default_lev.max(1),
            });
        }
        if out.is_empty() {
            return Err("PopDEX listed no trading futures market".into());
        }
        Ok(out)
    }

    /// Replaces the catalog. Returns how many markets it holds.
    pub fn set(&self, markets: Vec<MarketInfo>) -> usize {
        let map: HashMap<Market, MarketInfo> = markets.into_iter().map(|m| (m.market.clone(), m)).collect();
        let n = map.len();
        *self.by_market.write().expect("markets lock") = map;
        n
    }

    pub fn len(&self) -> usize {
        self.by_market.read().expect("markets lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, m: &Market) -> Result<MarketInfo, String> {
        let all = self.by_market.read().expect("markets lock");
        if all.is_empty() {
            return Err("PopDEX's markets are not loaded yet; try again in a moment".into());
        }
        all.get(m).cloned().ok_or_else(|| format!("{m} is not traded on PopDEX"))
    }

    /// The symbol of every market listed now.
    pub fn symbols(&self) -> Vec<String> {
        let mut all: Vec<String> = self.by_market.read().expect("markets lock").values().map(|m| m.symbol.clone()).collect();
        all.sort();
        all
    }

    /// PopDEX's symbols for these tickers, where it lists them.
    pub fn symbols_for(&self, tickers: &[&str]) -> Vec<String> {
        let all = self.by_market.read().expect("markets lock");
        tickers.iter().filter_map(|t| all.get(&Market::new(t)).map(|m| m.symbol.clone())).collect()
    }
}

impl Catalog for Markets {
    fn lists(&self, ticker: &str) -> bool {
        self.by_market.read().expect("markets lock").contains_key(&Market::new(ticker))
    }
}

impl Specs for Markets {
    fn spec(&self, m: &Market) -> Result<venues::Spec, String> {
        let i = self.get(m)?;
        Ok(venues::Spec {
            quote_key: i.symbol.clone(),
            lot: i.lot,
            min_qty: i.min_qty,
            min_notional: i.min_notional.max(self.min_trade_usd),
            max_leverage: i.max_leverage,
            tick: i.tick,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A catalog that lists exactly these tickers.
    pub(crate) struct Listed(pub &'static [&'static str]);

    impl Catalog for Listed {
        fn lists(&self, ticker: &str) -> bool {
            self.0.iter().any(|t| t.eq_ignore_ascii_case(ticker))
        }
    }

    /// PopDEX's answers, trimmed to the fields PINS reads (testnet, 2026-11-28).
    pub(crate) const SYMBOLS: &str = r#"[
        {"symbolId": "20000", "symbol": "BTCUSDT", "baseToken": "BTC", "status": "Trading", "tickSize": "1", "lotSize": "0.0001", "minQty": "0.0001", "minNotional": "10", "defaultLeverage": "20", "fundingInterval": "1", "assetClass": "Crypto"},
        {"symbolId": "20001", "symbol": "ETHUSDT", "baseToken": "ETH", "status": "Trading", "tickSize": "0.1", "lotSize": "0.001", "minQty": "0.001", "minNotional": "10", "defaultLeverage": "20", "fundingInterval": "1", "assetClass": "Crypto"},
        {"symbolId": "20007", "symbol": "kPEPEUSDT", "baseToken": "kPEPE", "status": "Trading", "tickSize": "0.000001", "lotSize": "1", "minQty": "1000", "minNotional": "10", "defaultLeverage": "20", "fundingInterval": "1", "assetClass": "Crypto"},
        {"symbolId": "21005", "symbol": "US500USDT", "baseToken": "US500", "status": "Trading", "tickSize": "0.1", "lotSize": "0.0001", "minQty": "0.0001", "minNotional": "10", "defaultLeverage": "20", "fundingInterval": "1", "assetClass": "Rwa"},
        {"symbolId": "21006", "symbol": "TECH100USDT", "baseToken": "TECH100", "status": "Trading", "tickSize": "1", "lotSize": "0.0001", "minQty": "0.0001", "minNotional": "10", "defaultLeverage": "20", "fundingInterval": "1", "assetClass": "Rwa"},
        {"symbolId": "21123", "symbol": "TSLAUSDT", "baseToken": "TSLA", "status": "Trading", "tickSize": "0.01", "lotSize": "0.01", "minQty": "0.01", "minNotional": "10", "defaultLeverage": "20", "fundingInterval": "1", "assetClass": "Rwa"},
        {"symbolId": "21999", "symbol": "OLDUSDT", "baseToken": "OLD", "status": "Delisted", "tickSize": "1", "lotSize": "1", "minQty": "1", "minNotional": "10", "defaultLeverage": "20", "fundingInterval": "1"}
    ]"#;

    pub(crate) const TIERS: &str = r#"[
        {"symbol": "BTCUSDT", "symbolId": "20000", "tiers": [{"leverage": "100"}, {"leverage": "75"}, {"leverage": "50"}]},
        {"symbol": "ETHUSDT", "symbolId": "20001", "tiers": [{"leverage": "100"}, {"leverage": "50"}]},
        {"symbol": "US500USDT", "symbolId": "21005", "tiers": [{"leverage": "20"}, {"leverage": "10"}]},
        {"symbol": "TECH100USDT", "symbolId": "21006", "tiers": [{"leverage": "20"}]},
        {"symbol": "TSLAUSDT", "symbolId": "21123", "tiers": [{"leverage": "20"}, {"leverage": "10"}]}
    ]"#;

    /// PopDEX's catalog as the fixtures above describe it, with a $15 minimum.
    pub(crate) fn fixture(min_trade_usd: f64) -> Markets {
        let m = Markets::new(min_trade_usd);
        m.set(Markets::parse(&serde_json::from_str::<Vec<SymbolConfig>>(SYMBOLS).unwrap(), &serde_json::from_str::<Vec<FuturesTier>>(TIERS).unwrap()).unwrap());
        m
    }

    #[test]
    fn the_catalog_is_every_trading_market_popdex_lists() {
        let m = fixture(15.0);
        assert_eq!(m.len(), 6, "the delisted market is left out");
        let btc = m.get(&Market::new("btc")).unwrap();
        assert_eq!((btc.symbol.as_str(), btc.symbol_id, btc.max_leverage), ("BTCUSDT", 20000, 100), "the first tier's leverage is the maximum");
        assert_eq!(btc.market_ref(), MarketRef { symbol_id: 20000, price_decimals: 0, qty_decimals: 4 });
        let tech = m.get(&Market::new("TECH100")).unwrap();
        assert_eq!((tech.symbol.as_str(), tech.max_leverage), ("TECH100USDT", 20));
        assert!(m.lists("tech100") && m.lists("KPEPE") && !m.lists("SOL"), "the parser's catalog");
        let pepe = m.get(&Market::new("KPEPE")).unwrap();
        assert_eq!((pepe.min_qty, pepe.max_leverage), (1000.0, 20), "no tiers listed: PopDEX's default leverage");
        assert_eq!(m.get(&Market::new("TSLA")).unwrap().lot, 0.01);
        assert_eq!(m.get(&Market::new("SOL")).unwrap_err(), "SOL is not traded on PopDEX");
        let s = m.spec(&Market::new("ETH")).unwrap();
        assert_eq!((s.quote_key.as_str(), s.min_notional), ("ETHUSDT", 15.0), "PopDEX's $10 minimum raised to BOT_MIN_TRADE_USD");
        assert_eq!(m.symbols_for(&["BTC", "ETH", "US500", "TECH100"]), ["BTCUSDT", "ETHUSDT", "US500USDT", "TECH100USDT"]);
        assert!(Markets::new(15.0).get(&Market::new("BTC")).unwrap_err().contains("not loaded yet"));
    }
}
