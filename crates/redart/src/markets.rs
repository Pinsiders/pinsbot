//! The PopDEX markets a command may name, with the specs an order needs (lot size, minimum
//! notional, maximum leverage), read from `config/markets.toml`.

use std::collections::HashMap;
use std::path::Path;

use redart_popdex::calls::MarketRef;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Market {
    Btc,
    Eth,
    Us500,
    Us100,
}

impl Market {
    pub const ALL: [Market; 4] = [Market::Btc, Market::Eth, Market::Us500, Market::Us100];

    /// PopDEX's symbol.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Btc => "BTCUSDT",
            Self::Eth => "ETHUSDT",
            Self::Us500 => "US500USDT",
            Self::Us100 => "TECH100USDT",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Btc => "BTC",
            Self::Eth => "ETH",
            Self::Us500 => "US500",
            Self::Us100 => "US100",
        }
    }

    /// Every word `from_word` reads, for the Filtered Stream rule.
    pub const WORDS: [&str; 18] = [
        "btc", "bitcoin", "xbt", "eth", "ether", "ethereum", "us500", "spx", "sp500", "s&p", "s&p500", "us100", "ndx", "nasdaq", "nas100", "tech100",
        // cashtags are their own token on X, so they are matched as cashtags too
        "$btc", "$eth",
    ];

    /// The words a post may use for it (lowercase, without a leading `$`).
    pub fn from_word(w: &str) -> Option<Market> {
        Some(match w {
            "btc" | "bitcoin" | "xbt" => Self::Btc,
            "eth" | "ether" | "ethereum" => Self::Eth,
            "us500" | "spx" | "sp500" | "s&p" | "s&p500" => Self::Us500,
            "us100" | "ndx" | "nasdaq" | "nas100" | "tech100" => Self::Us100,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MarketInfo {
    pub market: Market,
    pub symbol_id: u16,
    pub tick: f64,
    pub lot: f64,
    pub min_notional: f64,
    pub max_leverage: u32,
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

#[derive(Deserialize)]
struct File {
    markets: HashMap<String, Spec>,
}

#[derive(Deserialize)]
struct Spec {
    symbol_id: u16,
    tick: f64,
    lot: f64,
    min_notional: f64,
    max_leverage: u32,
}

#[derive(Debug, Clone)]
pub struct Markets(HashMap<Market, MarketInfo>);

impl Markets {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|e| format!("markets file: {e}"))?;
        let mut out = HashMap::new();
        for m in Market::ALL {
            let s = file.markets.get(m.symbol()).ok_or_else(|| format!("markets file has no {}", m.symbol()))?;
            out.insert(
                m,
                MarketInfo { market: m, symbol_id: s.symbol_id, tick: s.tick, lot: s.lot, min_notional: s.min_notional, max_leverage: s.max_leverage },
            );
        }
        Ok(Self(out))
    }

    /// Raises every market's minimum position to at least `usd` (`REDART_MIN_TRADE_USD`).
    pub fn raise_min(&mut self, usd: f64) {
        for m in self.0.values_mut() {
            m.min_notional = m.min_notional.max(usd);
        }
    }

    pub fn get(&self, m: Market) -> &MarketInfo {
        &self.0[&m]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_repo_markets_file() {
        let m = Markets::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/markets.toml")).unwrap();
        let btc = m.get(Market::Btc);
        assert_eq!((btc.symbol_id, btc.max_leverage), (20000, 100));
        assert_eq!(btc.market_ref(), MarketRef { symbol_id: 20000, price_decimals: 0, qty_decimals: 4 });
        assert_eq!(m.get(Market::Us100).max_leverage, 20);
        assert_eq!(Market::from_word("nasdaq"), Some(Market::Us100));
    }
}
