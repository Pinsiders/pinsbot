//! The latest touch per market, one book per venue, kept in memory from the venue's public
//! feed, so sizing an order costs no request at trade time.
//!
//! - PopDEX: the book channel of each symbol.
//!   quotes fresh (`bbo` pushes only on a change).

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use redart_popdex::Network;
use redart_popdex::feeds::{MarketEvent, spawn_market_feeds};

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

#[derive(Clone)]
pub struct PriceBook {
    venue: &'static str,
    quotes: Arc<RwLock<HashMap<String, Quote>>>,
}

impl Default for PriceBook {
    fn default() -> Self {
        Self::new("PopDEX")
    }
}

impl PriceBook {
    /// An empty book for `venue` (named in refusals).
    pub fn new(venue: &'static str) -> Self {
        Self { venue, quotes: Arc::default() }
    }

    /// Follows PopDEX's public book feed of each symbol in the background, into this book.
    pub fn follow_popdex(&self, network: Network, symbols: &[String]) {
        let mut rx = spawn_market_feeds(network, symbols);
        let b = self.clone();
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
    }

    /// into this book.
        let names: Vec<&str> = coins.iter().map(String::as_str).collect();
        let mut rx = spawn_bbo(ws_url, &names);
        let b = self.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    FeedEvent::Bbo(q) => b.set(&q.coin, q.bid, q.ask, q.recv_ms),
                    FeedEvent::Alive { recv_ms } => b.heard_all(recv_ms),
                }
            }
        });
    }

    pub fn set(&self, key: &str, bid: f64, ask: f64, at_ms: i64) {
        self.quotes.write().expect("prices lock").insert(key.to_string(), Quote { bid, ask, heard_ms: at_ms });
    }

    fn heard(&self, key: &str, at_ms: i64) {
        if let Some(q) = self.quotes.write().expect("prices lock").get_mut(key) {
            q.heard_ms = q.heard_ms.max(at_ms);
        }
    }

    /// The feed of every market in this book is alive at `at_ms`.
    pub fn heard_all(&self, at_ms: i64) {
        for q in self.quotes.write().expect("prices lock").values_mut() {
            q.heard_ms = q.heard_ms.max(at_ms);
        }
    }

    pub fn quote(&self, key: &str, now_ms: i64) -> Result<Quote, String> {
        let q = self.quotes.read().expect("prices lock").get(key).copied().ok_or_else(|| format!("no {} price for this market yet", self.venue))?;
        if now_ms - q.heard_ms > MAX_QUOTE_AGE_MS {
            return Err(format!("the {} price feed for this market is stale", self.venue));
        }
        Ok(q)
    }
}
