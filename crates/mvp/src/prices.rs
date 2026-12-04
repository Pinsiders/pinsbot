//! The latest PopDEX touch per market, kept in memory from the public book feed, so sizing
//! an order costs no request at trade time.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use pinmaker_popdex::Network;
use pinmaker_popdex::feeds::{MarketEvent, spawn_market_feeds};

/// A quote older than this is not used: an order is refused rather than sized on a stale price.
pub const MAX_QUOTE_AGE_MS: i64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quote {
    pub bid: f64,
    pub ask: f64,
    /// Last message of any kind from this market's feed.
    pub heard_ms: i64,
}

impl Quote {
    pub fn mid(&self) -> f64 {
        (self.bid + self.ask) / 2.0
    }
    /// The price a market order on `side` (+1 buy, -1 sell) meets first.
    pub fn touch(&self, side: i8) -> f64 {
        if side > 0 { self.ask } else { self.bid }
    }
}

#[derive(Clone, Default)]
pub struct PriceBook(Arc<RwLock<HashMap<String, Quote>>>);

impl PriceBook {
    /// Follows the public book feed of each symbol in the background.
    pub fn spawn(network: Network, symbols: &[&str]) -> Self {
        let book = Self::default();
        let mut rx = spawn_market_feeds(network, &symbols.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let b = book.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    MarketEvent::Book { market, recv_ms, best_bid, best_ask, .. } if best_bid > 0.0 && best_ask >= best_bid => {
                        b.set(&market, best_bid, best_ask, recv_ms)
                    }
                    MarketEvent::Trade { market, recv_ms, .. } | MarketEvent::Ticker { market, recv_ms, .. } => b.heard(&market, recv_ms),
                    MarketEvent::Status { market, connected: false, detail } => tracing::warn!("price feed {market} disconnected: {detail}"),
                    _ => {}
                }
            }
        });
        book
    }

    pub fn set(&self, symbol: &str, bid: f64, ask: f64, at_ms: i64) {
        self.0.write().expect("prices lock").insert(symbol.to_string(), Quote { bid, ask, heard_ms: at_ms });
    }

    fn heard(&self, symbol: &str, at_ms: i64) {
        if let Some(q) = self.0.write().expect("prices lock").get_mut(symbol) {
            q.heard_ms = q.heard_ms.max(at_ms);
        }
    }

    pub fn quote(&self, symbol: &str, now_ms: i64) -> Result<Quote, String> {
        let q = self.0.read().expect("prices lock").get(symbol).copied().ok_or("no PopDEX price for this market yet")?;
        if now_ms - q.heard_ms > MAX_QUOTE_AGE_MS {
            return Err("the PopDEX price feed for this market is stale".into());
        }
        Ok(q)
    }
}
