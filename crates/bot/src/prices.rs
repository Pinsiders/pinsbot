//! The latest touch per market, kept in memory so a trade reads no price.
//!
//! - PopDEX: every market's ticker is pushed over one WebSocket (the `ticker` channel), on every
//!   trade and every change of the best bid or ask, at no weight. A price pushed on the
//!   connection that is up now is current however quiet its market is: PopDEX pushes any
//!   change, and the connection's own heartbeat (a ping every 5 s, 5 s for its pong) drops a
//!   dead one within about 10 s, which ends that trust at once. While the connection is down,
//!   or until it has pushed, the REST read of every ticker every 2 s (weight 2) takes over, and
//!   a price read that way counts for 15 s; with the push up, that read runs once a minute, for
//!   a market the push may have missed. A trade that still finds no current price for its
//!   market reads that one ticker at once (`venues/popdex.rs`), rather than being refused.
//!   Orders are sized in USD and need no exact price; the book serves the size after lot
//!   rounding, the minimum, the limit band, paper trading and the estimate in a reply.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use std::time::Duration;

use bot_popdex::rest::{RestClient, Ticker};
use bot_popdex::ws::{self, WsCommand, WsConfig, WsEvent};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// How often PopDEX's tickers are read while the push is not up.
pub const POPDEX_TICKERS_EVERY: Duration = Duration::from_secs(2);
/// How often they are read while the push is up: only a backstop for a market it missed.
pub const POPDEX_TICKERS_BACKSTOP: Duration = Duration::from_secs(60);
/// Tickers asked for in one subscribe message (PopDEX takes at most 4,096 bytes a message).
pub const TICKERS_PER_SUBSCRIBE: usize = 40;

/// A quote older than this is not used: an order is refused rather than sized on a stale price.
pub const MAX_QUOTE_AGE_MS: i64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quote {
    pub bid: f64,
    pub ask: f64,
    /// Last message of any kind from this market's feed.
    pub heard_ms: i64,
    /// The push connection that sent it (0: read over REST, or no longer the book's): current
    /// for as long as that connection is up.
    pub feed: u64,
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

/// The sides last pushed for a market on one connection, kept to merge updates that send only
/// what changed (NaN: not sent on this connection yet).
#[derive(Debug, Clone, Copy)]
struct Raw {
    feed: u64,
    bid: f64,
    ask: f64,
}

#[derive(Clone)]
pub struct PriceBook {
    venue: &'static str,
    quotes: Arc<RwLock<HashMap<String, Quote>>>,
    raw: Arc<RwLock<HashMap<String, Raw>>>,
    /// The push connection up now (0: none).
    live: Arc<AtomicU64>,
    /// The push connection that has pushed a price (0: none yet).
    pushed: Arc<AtomicU64>,
}

impl Default for PriceBook {
    fn default() -> Self {
        Self::new("PopDEX")
    }
}

impl PriceBook {
    /// An empty book for `venue` (named in refusals).
    pub fn new(venue: &'static str) -> Self {
        Self { venue, quotes: Arc::default(), raw: Arc::default(), live: Arc::default(), pushed: Arc::default() }
    }

    /// Whether the push is up and has pushed prices.
    pub fn pushing(&self) -> bool {
        let live = self.live.load(Ordering::SeqCst);
        live != 0 && self.pushed.load(Ordering::SeqCst) == live
    }

    /// Reads PopDEX's tickers for every market in the background, into this book: every
    /// [`POPDEX_TICKERS_EVERY`] while the push is not up, every [`POPDEX_TICKERS_BACKSTOP`]
    /// while it is. A failed read keeps the last quotes, which age out.
    pub fn poll_popdex(&self, rest: RestClient) {
        let b = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(POPDEX_TICKERS_EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut failing = false;
            let mut last_read = tokio::time::Instant::now() - POPDEX_TICKERS_BACKSTOP;
            loop {
                tick.tick().await;
                if b.pushing() && last_read.elapsed() < POPDEX_TICKERS_BACKSTOP {
                    continue;
                }
                last_read = tokio::time::Instant::now();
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

    /// Follows every PopDEX market's ticker over one WebSocket at `url`, into this book.
    /// `symbols` gives the markets to follow; looked at again every minute, so a market listed
    /// later is followed too.
    pub fn follow_popdex(&self, url: &str, symbols: Arc<dyn Fn() -> Vec<String> + Send + Sync>) {
        // a quick heartbeat: a dead connection is dropped within about 10 s, well inside the
        // 15 s a price may be trusted without one
        let cfg = WsConfig {
            ping_interval: Duration::from_secs(5),
            pong_timeout: Duration::from_secs(5),
            stale_after: Duration::from_secs(15),
            ..WsConfig::popdex(url)
        };
        let (tx, mut rx) = mpsc::channel(4096);
        let (cmd, _h) = ws::spawn(cfg, Vec::new(), tx);
        let b = self.clone();
        tokio::spawn(async move {
            let mut conn = 0u64;
            let mut subscribed: HashSet<String> = HashSet::new();
            let mut check = tokio::time::interval(Duration::from_secs(60));
            check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    ev = rx.recv() => match ev {
                        None => return,
                        Some(WsEvent::Connected { conn_id }) => {
                            conn = conn_id;
                            subscribed.clear();
                            b.live_up(conn_id);
                            let n = subscribe_missing(&cmd, &symbols(), &mut subscribed);
                            tracing::info!("PopDEX ticker push connected; following {n} market(s)");
                        }
                        Some(WsEvent::Disconnected { reason }) => {
                            conn = 0;
                            b.live_down();
                            tracing::warn!("PopDEX ticker push down ({reason}); prices read over REST meanwhile");
                        }
                        Some(WsEvent::Text { text, recv_ms }) => b.take_push(&text, conn, recv_ms),
                    },
                    _ = check.tick() => {
                        if conn != 0 {
                            let n = subscribe_missing(&cmd, &symbols(), &mut subscribed);
                            if n > 0 {
                                tracing::info!("PopDEX ticker push: following {n} more market(s)");
                            }
                        }
                    }
                }
            }
        });
    }

    /// Push connection `conn` is up: prices it pushes are current while it stays up. Prices of
    /// an earlier connection are not.
    pub fn live_up(&self, conn: u64) {
        self.live.store(conn, Ordering::SeqCst);
    }

    /// The push connection is down: its prices count by their age from here.
    pub fn live_down(&self) {
        self.live.store(0, Ordering::SeqCst);
    }

    /// One message of the push connection `feed`: a ticker (a snapshot, or an update with only
    /// what changed) goes into the book; anything else (a subscribe answer) is passed over, and
    /// a refused subscription is logged.
    pub fn take_push(&self, text: &str, feed: u64, at_ms: i64) {
        let Ok(v) = serde_json::from_str::<Value>(text) else { return };
        if v.get("event").is_some() {
            let failed = ["code", "errCode"].iter().any(|k| v.get(*k).and_then(code_of).is_some_and(|c| c != "0" && c != "200"));
            if failed {
                tracing::warn!("PopDEX ticker push refused a subscription: {}", text.chars().take(300).collect::<String>());
            }
            return;
        }
        if v.pointer("/arg/topic").and_then(Value::as_str) != Some("ticker") {
            return;
        }
        let items: Vec<&Value> = match v.get("data") {
            Some(Value::Array(a)) => a.iter().collect(),
            Some(d @ Value::Object(_)) => vec![d],
            _ => return,
        };
        for d in items {
            let Some(symbol) = d.get("symbol").and_then(Value::as_str).or_else(|| v.pointer("/arg/symbol").and_then(Value::as_str)) else { continue };
            self.push(symbol, side_of(d.get("bid1Price")), side_of(d.get("ask1Price")), feed, at_ms);
        }
    }

    /// A pushed ticker for `key` on push connection `feed` (0: no connection, ignored). A side
    /// left out keeps the value this same connection last sent for it; a side sent empty is an
    /// empty side of the book (0). A two-sided book becomes the market's price, current while
    /// `feed` is up; a one-sided or crossed one leaves the last price to count only by its age.
    pub fn push(&self, key: &str, bid: Option<f64>, ask: Option<f64>, feed: u64, at_ms: i64) {
        if feed == 0 {
            return;
        }
        let (b, a) = {
            let mut raw = self.raw.write().expect("prices lock");
            let last = raw.get(key).filter(|r| r.feed == feed).copied();
            let b = bid.or(last.map(|r| r.bid)).unwrap_or(f64::NAN);
            let a = ask.or(last.map(|r| r.ask)).unwrap_or(f64::NAN);
            raw.insert(key.to_string(), Raw { feed, bid: b, ask: a });
            (b, a)
        };
        let mut quotes = self.quotes.write().expect("prices lock");
        if b > 0.0 && a >= b {
            quotes.insert(key.to_string(), Quote { bid: b, ask: a, heard_ms: at_ms, feed });
            drop(quotes);
            self.pushed.store(feed, Ordering::SeqCst);
        } else if let Some(q) = quotes.get_mut(key)
            && q.feed == feed
        {
            q.feed = 0;
        }
    }

    /// Takes every ticker with a two-sided book. Returns how many were taken. A market whose
    /// price comes from the push connection up now keeps it: the push is newer than any read.
    pub fn set_tickers(&self, list: &[Ticker], at_ms: i64) -> usize {
        let live = self.live.load(Ordering::SeqCst);
        let mut n = 0;
        for t in list {
            let (bid, ask) = (t.bid1_price.parse::<f64>().unwrap_or(0.0), t.ask1_price.parse::<f64>().unwrap_or(0.0));
            if bid > 0.0 && ask >= bid {
                let pushed_now = live != 0 && self.quotes.read().expect("prices lock").get(&t.symbol).is_some_and(|q| q.feed == live);
                if !pushed_now {
                    self.set(&t.symbol, bid, ask, at_ms);
                }
                n += 1;
            }
        }
        n
    }

    /// A price read (REST, a test): it counts for [`MAX_QUOTE_AGE_MS`].
    pub fn set(&self, key: &str, bid: f64, ask: f64, at_ms: i64) {
        self.quotes.write().expect("prices lock").insert(key.to_string(), Quote { bid, ask, heard_ms: at_ms, feed: 0 });
    }

    /// The feed of every market in this book is alive at `at_ms`.
    pub fn heard_all(&self, at_ms: i64) {
        for q in self.quotes.write().expect("prices lock").values_mut() {
            q.heard_ms = q.heard_ms.max(at_ms);
        }
    }

    /// The market's price, if it is current: pushed on the connection up now, or heard within
    /// [`MAX_QUOTE_AGE_MS`].
    pub fn quote(&self, key: &str, now_ms: i64) -> Result<Quote, String> {
        let q = self.quotes.read().expect("prices lock").get(key).copied().ok_or_else(|| format!("no {} price for this market yet", self.venue))?;
        let live = self.live.load(Ordering::SeqCst);
        let pushed_now = q.feed != 0 && q.feed == live;
        if !pushed_now && now_ms - q.heard_ms > MAX_QUOTE_AGE_MS {
            return Err(format!("the {} price for this market is stale", self.venue));
        }
        Ok(q)
    }
}

/// A side of the book as a push sends it: None when left out, 0 when sent empty or unreadable.
fn side_of(v: Option<&Value>) -> Option<f64> {
    let v = v?;
    Some(match v {
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|p| p.is_finite()).unwrap_or(0.0),
        Value::Number(n) => n.as_f64().filter(|p| p.is_finite()).unwrap_or(0.0),
        _ => 0.0,
    })
}

/// A code as PopDEX writes it (a string or a number).
fn code_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Asks for the tickers of `symbols` not followed yet on this connection, in messages of
/// [`TICKERS_PER_SUBSCRIBE`]. Returns how many were asked for. Never waits: a full command
/// queue leaves the rest for the next look.
fn subscribe_missing(cmd: &mpsc::Sender<WsCommand>, symbols: &[String], subscribed: &mut HashSet<String>) -> usize {
    let missing: Vec<&String> = symbols.iter().filter(|s| !subscribed.contains(*s)).collect();
    let mut n = 0;
    for chunk in missing.chunks(TICKERS_PER_SUBSCRIBE) {
        let args: Vec<Value> = chunk.iter().map(|s| json!({"category": "Futures", "topic": "ticker", "symbol": s})).collect();
        let msg = json!({"op": "subscribe", "args": args}).to_string();
        if cmd.try_send(WsCommand::Send(msg)).is_err() {
            break;
        }
        for s in chunk {
            subscribed.insert((*s).clone());
        }
        n += chunk.len();
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticker(symbol: &str, bid: &str, ask: &str) -> Ticker {
        Ticker { symbol: symbol.into(), bid1_price: bid.into(), ask1_price: ask.into(), mark_price: String::new(), status: "Trading".into() }
    }

    #[test]
    fn a_read_price_counts_for_fifteen_seconds() {
        let b = PriceBook::default();
        b.set("BTCUSDT", 60_000.0, 60_010.0, 1_000);
        assert_eq!(b.quote("BTCUSDT", 16_000).unwrap().ask, 60_010.0);
        assert!(b.quote("BTCUSDT", 16_001).unwrap_err().contains("stale"));
        assert!(b.quote("ETHUSDT", 1_000).unwrap_err().contains("no PopDEX price"));
    }

    #[test]
    fn a_pushed_price_is_current_while_its_connection_is_up_however_quiet_the_market() {
        let b = PriceBook::default();
        b.live_up(7);
        b.push("BTCUSDT", Some(60_000.0), Some(60_010.0), 7, 1_000);
        assert!(b.pushing());
        // an hour without a change: still the book's price
        assert_eq!(b.quote("BTCUSDT", 3_601_000).unwrap().bid, 60_000.0);
        // the connection drops: it counts by its age from here, like a read
        b.live_down();
        assert!(!b.pushing());
        assert!(b.quote("BTCUSDT", 3_601_000).unwrap_err().contains("stale"));
        assert!(b.quote("BTCUSDT", 16_000).is_ok());
        // a new connection: the old one's prices are not trusted until it pushes its own
        b.live_up(8);
        assert!(b.quote("BTCUSDT", 3_601_000).is_err() && !b.pushing());
        b.push("BTCUSDT", Some(60_100.0), Some(60_110.0), 8, 3_601_000);
        assert_eq!(b.quote("BTCUSDT", 7_200_000).unwrap().bid, 60_100.0);
    }

    #[test]
    fn an_update_with_only_what_changed_is_merged_on_the_same_connection_only() {
        let b = PriceBook::default();
        b.live_up(3);
        // one side alone, nothing from this connection before: not a price yet
        b.push("ETHUSDT", None, Some(1_500.5), 3, 1);
        assert!(b.quote("ETHUSDT", 1).is_err());
        b.push("ETHUSDT", Some(1_500.0), None, 3, 2);
        let q = b.quote("ETHUSDT", 2).unwrap();
        assert_eq!((q.bid, q.ask), (1_500.0, 1_500.5), "merged with the ask it sent first");
        b.push("ETHUSDT", None, Some(1_501.0), 3, 3);
        let q = b.quote("ETHUSDT", 3).unwrap();
        assert_eq!((q.bid, q.ask), (1_500.0, 1_501.0), "the bid it left out kept");
        // a new connection does not merge with the last one's sides
        b.live_up(4);
        b.push("ETHUSDT", None, Some(1_502.0), 4, 4);
        assert!(b.quote("ETHUSDT", 100_000).is_err(), "only the old price, now by its age");
    }

    #[test]
    fn an_empty_or_crossed_side_ends_the_trust_in_the_last_price() {
        let b = PriceBook::default();
        b.live_up(1);
        b.push("XAUUSDT", Some(3_780.0), Some(3_781.0), 1, 1_000);
        // the ask side empties: the last price counts only by its age now
        b.push("XAUUSDT", None, Some(0.0), 1, 2_000);
        assert!(b.quote("XAUUSDT", 16_000).is_ok() && b.quote("XAUUSDT", 16_001).is_err());
        // it comes back: a price again, merged with the bid kept
        b.push("XAUUSDT", None, Some(3_782.0), 1, 20_000);
        let q = b.quote("XAUUSDT", 1_000_000).unwrap();
        assert_eq!((q.bid, q.ask), (3_780.0, 3_782.0));
        // crossed
        b.push("XAUUSDT", Some(3_790.0), None, 1, 21_000);
        assert!(b.quote("XAUUSDT", 40_000).is_err(), "crossed: no longer the book's price");
    }

    #[test]
    fn a_read_never_replaces_a_price_the_push_is_keeping_current() {
        let b = PriceBook::default();
        b.live_up(2);
        b.push("BTCUSDT", Some(60_000.0), Some(60_010.0), 2, 1_000);
        assert_eq!(b.set_tickers(&[ticker("BTCUSDT", "59000", "59010"), ticker("ETHUSDT", "1500", "1500.5")], 2_000), 2);
        assert_eq!(b.quote("BTCUSDT", 2_000).unwrap().bid, 60_000.0, "the push is newer");
        assert_eq!(b.quote("ETHUSDT", 2_000).unwrap().bid, 1_500.0, "a market the push missed is read");
        // with the push down, a read takes over
        b.live_down();
        b.set_tickers(&[ticker("BTCUSDT", "59000", "59010")], 3_000);
        assert_eq!(b.quote("BTCUSDT", 3_000).unwrap().bid, 59_000.0);
        // and one-sided or empty books are not prices
        assert_eq!(b.set_tickers(&[ticker("SOLUSDT", "100", ""), ticker("DOGEUSDT", "", "")], 3_000), 0);
    }

    #[test]
    fn pushes_are_read_as_popdex_sends_them() {
        let b = PriceBook::default();
        b.live_up(5);
        // a snapshot, as the docs show it (fields the book does not use left in)
        b.take_push(
            r#"{"data":{"category":"Futures","symbolId":"20000","symbol":"BTCUSDT","bid1Price":"49950","ask1Price":"49951","lastPrice":"49950","markPrice":"49948","status":"Trading"},"arg":{"category":"Futures","symbolId":"20000","symbol":"BTCUSDT","topic":"ticker"},"action":"snapshot","ts":"1796900000000","blockNumber":"1"}"#,
            5,
            10,
        );
        let q = b.quote("BTCUSDT", 10).unwrap();
        assert_eq!((q.bid, q.ask, q.feed), (49_950.0, 49_951.0, 5));
        // an update with only the bid
        b.take_push(
            r#"{"data":{"symbol":"BTCUSDT","bid1Price":"49949"},"arg":{"category":"Futures","symbol":"BTCUSDT","topic":"ticker"},"action":"update"}"#,
            5,
            20,
        );
        let q = b.quote("BTCUSDT", 20).unwrap();
        assert_eq!((q.bid, q.ask), (49_949.0, 49_951.0));
        // the symbol only in the channel's arguments
        b.take_push(r#"{"data":{"ask1Price":"49952"},"arg":{"category":"Futures","symbol":"BTCUSDT","topic":"ticker"},"action":"update"}"#, 5, 30);
        assert_eq!(b.quote("BTCUSDT", 30).unwrap().ask, 49_952.0);
        // answers and other channels change nothing
        b.take_push(r#"{"event":"subscribe","arg":{"category":"Futures","topic":"ticker","symbol":"ETHUSDT"}}"#, 5, 40);
        b.take_push(r#"{"data":{"symbol":"BTCUSDT","b":[["1","1"]]},"arg":{"symbol":"BTCUSDT","topic":"books5"}}"#, 5, 40);
        b.take_push("not json", 5, 40);
        assert_eq!(b.quote("BTCUSDT", 40).unwrap().bid, 49_949.0);
        assert!(b.quote("ETHUSDT", 40).is_err());
        // a push that came on no connection (0) is not taken
        b.take_push(r#"{"data":{"symbol":"ETHUSDT","bid1Price":"1500","ask1Price":"1501"},"arg":{"symbol":"ETHUSDT","topic":"ticker"}}"#, 0, 50);
        assert!(b.quote("ETHUSDT", 50).is_err());
    }

    #[test]
    fn subscriptions_go_in_small_messages_and_only_once_per_connection() {
        let (tx, mut rx) = mpsc::channel(64);
        let symbols: Vec<String> = (0..99).map(|i| format!("SYM{i}USDT")).collect();
        let mut done = HashSet::new();
        assert_eq!(subscribe_missing(&tx, &symbols, &mut done), 99);
        let mut msgs = Vec::new();
        while let Ok(WsCommand::Send(m)) = rx.try_recv() {
            msgs.push(m);
        }
        assert_eq!(msgs.len(), 3, "40, 40 and 19");
        assert!(msgs.iter().all(|m| m.len() < 4_096), "under PopDEX's 4,096 bytes a message");
        let first: Value = serde_json::from_str(&msgs[0]).unwrap();
        assert_eq!(first["args"][0], json!({"category": "Futures", "topic": "ticker", "symbol": "SYM0USDT"}));
        // a market listed later: only it is asked for
        let mut more = symbols.clone();
        more.push("NEWUSDT".into());
        assert_eq!(subscribe_missing(&tx, &more, &mut done), 1);
    }

    /// Against PopDEX testnet's real ticker push: public prices only, nothing is placed.
    /// `cargo test -p bot --lib live_ticker_push -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_ticker_push_gives_prices_for_every_market() {
        bot_popdex::ws::init_tls();
        let b = PriceBook::default();
        let symbols: Vec<String> = ["BTCUSDT", "ETHUSDT", "XAUUSDT", "US500USDT", "TECH100USDT", "NVDAUSDT"].map(String::from).to_vec();
        let list = symbols.clone();
        b.follow_popdex(bot_popdex::config::Network::Testnet.ws_url(), Arc::new(move || list.clone()));
        tokio::time::sleep(Duration::from_secs(20)).await;
        let now = bot_popdex::ws::now_ms();
        for s in &symbols {
            match b.quote(s, now) {
                Ok(q) => println!("{s}: bid {} ask {} (pushed on connection {})", q.bid, q.ask, q.feed),
                Err(e) => println!("{s}: {e}"),
            }
        }
        assert!(b.pushing(), "the push is up and has pushed");
        assert!(symbols.iter().filter(|s| b.quote(s, now).is_ok()).count() >= 5);
    }

    /// Every market PopDEX lists, as the server follows them: each with a two-sided book gets
    /// a pushed price (public data only, nothing is placed).
    /// `cargo test -p bot --lib live_ticker_push_every -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_ticker_push_every_market() {
        bot_popdex::ws::init_tls();
        let net = bot_popdex::config::Network::Testnet;
        let rest = RestClient::new(net, bot_popdex::rest::shared_budget(700)).unwrap();
        let read = rest.tickers().await.unwrap();
        let symbols: Vec<String> = read.iter().map(|t| t.symbol.clone()).collect();
        let two_sided: Vec<&String> = read
            .iter()
            .filter(|t| t.bid1_price.parse::<f64>().unwrap_or(0.0) > 0.0 && t.ask1_price.parse::<f64>().unwrap_or(0.0) > 0.0)
            .map(|t| &t.symbol)
            .collect();
        let b = PriceBook::default();
        let list = symbols.clone();
        b.follow_popdex(net.ws_url(), Arc::new(move || list.clone()));
        tokio::time::sleep(Duration::from_secs(25)).await;
        let now = bot_popdex::ws::now_ms();
        let pushed: Vec<&String> = symbols.iter().filter(|s| b.quote(s, now).is_ok_and(|q| q.feed != 0)).collect();
        let missed: Vec<&&String> = two_sided.iter().filter(|s| !pushed.contains(s)).collect();
        println!("{} markets listed, {} with a two-sided book, {} pushed; missed: {missed:?}", symbols.len(), two_sided.len(), pushed.len());
        assert!(b.pushing());
        assert!(missed.is_empty(), "every two-sided market pushed");
    }

    /// The push's own messages, and its prices next to a REST read made at the same moment
    /// (public data only, nothing is placed).
    /// `cargo test -p bot --lib live_ticker_push_matches -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_ticker_push_matches_the_rest_read() {
        bot_popdex::ws::init_tls();
        let net = bot_popdex::config::Network::Testnet;
        let (tx, mut rx) = mpsc::channel(4096);
        let sub = json!({"op": "subscribe", "args": [{"category": "Futures", "topic": "ticker", "symbol": "BTCUSDT"}, {"category": "Futures", "topic": "ticker", "symbol": "TECH100USDT"}]}).to_string();
        let (_cmd, _h) = ws::spawn(WsConfig::popdex(net.ws_url()), vec![sub], tx);
        let b = PriceBook::default();
        let mut shown = 0;
        let until = tokio::time::Instant::now() + Duration::from_secs(15);
        while let Ok(Some(ev)) = tokio::time::timeout_at(until, rx.recv()).await {
            match ev {
                WsEvent::Connected { conn_id } => b.live_up(conn_id),
                WsEvent::Text { text, recv_ms } => {
                    if shown < 8 {
                        println!("raw: {}", text.chars().take(400).collect::<String>());
                        shown += 1;
                    }
                    b.take_push(&text, b.live.load(Ordering::SeqCst), recv_ms);
                }
                WsEvent::Disconnected { reason } => println!("down: {reason}"),
            }
        }
        let rest = RestClient::new(net, bot_popdex::rest::shared_budget(700)).unwrap();
        let read = rest.tickers().await.unwrap();
        for s in ["BTCUSDT", "TECH100USDT"] {
            let pushed = b.quote(s, bot_popdex::ws::now_ms()).unwrap();
            let t = read.iter().find(|t| t.symbol == s).unwrap();
            let (rb, ra): (f64, f64) = (t.bid1_price.parse().unwrap(), t.ask1_price.parse().unwrap());
            println!("{s}: pushed {} / {}, read {rb} / {ra}", pushed.bid, pushed.ask);
            let off = ((pushed.mid() - (rb + ra) / 2.0) / pushed.mid()).abs() * 10_000.0;
            assert!(off < 20.0, "{s}: the push and the read differ by {off:.1} bp");
        }
    }
}
