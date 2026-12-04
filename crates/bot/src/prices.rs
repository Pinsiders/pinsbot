//! The latest touch per market, one book per venue, kept in memory so a trade reads no price.
//!
//! - PopDEX: every market's ticker in one REST request (`GET /api/v1/market/tickers`, weight 2)
//!   every 2 s, about 5% of PopDEX's 1,200 weight a minute per IP. No WebSocket: PopDEX allows
//!   10 connections per IP. Orders are sized in USD and need no price; the book serves paper
//!   trading, the minimum after lot rounding and the estimate in a reply.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use std::time::Duration;

use bot_popdex::rest::{RestClient, Ticker};

/// How often PopDEX's tickers are read.
pub const POPDEX_TICKERS_EVERY: Duration = Duration::from_secs(2);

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

    /// Reads PopDEX's tickers for every market every [`POPDEX_TICKERS_EVERY`] in the
    /// background, into this book. A failed read keeps the last quotes, which age out.
    pub fn poll_popdex(&self, rest: RestClient) {
        let b = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(POPDEX_TICKERS_EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut failing = false;
            loop {
                tick.tick().await;
                match rest.tickers().await {
                    Ok(list) => {
                        let n = b.set_tickers(&list, bot_popdex::ws::now_ms());
                        if failing {
                            tracing::info!("PopDEX tickers are back ({n} markets)");
                        }
                        failing = false;
                    }
                    Err(e) if !failing => {
                        failing = true;
                        tracing::warn!("could not read PopDEX's tickers ({e}); keeping the last quotes");
                    }
                    Err(_) => {}
                }
            }
        });
    }

    /// Takes every ticker with a two-sided book. Returns how many were taken.
    pub fn set_tickers(&self, list: &[Ticker], at_ms: i64) -> usize {
        let mut n = 0;
        for t in list {
            let (bid, ask) = (t.bid1_price.parse::<f64>().unwrap_or(0.0), t.ask1_price.parse::<f64>().unwrap_or(0.0));
            if bid > 0.0 && ask >= bid {
                self.set(&t.symbol, bid, ask, at_ms);
                n += 1;
            }
        }
        n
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

    /// The feed of every market in this book is alive at `at_ms`.
    pub fn heard_all(&self, at_ms: i64) {
        for q in self.quotes.write().expect("prices lock").values_mut() {
            q.heard_ms = q.heard_ms.max(at_ms);
        }
    }

    pub fn quote(&self, key: &str, now_ms: i64) -> Result<Quote, String> {
        let q = self.quotes.read().expect("prices lock").get(key).copied().ok_or_else(|| format!("no {} price for this market yet", self.venue))?;
        if now_ms - q.heard_ms > MAX_QUOTE_AGE_MS {
            return Err(format!("the {} price for this market is stale", self.venue));
        }
        Ok(q)
    }
}
