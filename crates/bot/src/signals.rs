//! Live prices for market making (`maker.rs`), over WebSockets instead of polling:
//!
//! - **PopDEX's own book**, top of book for each market on one public connection (`books5`).
//! - **An outside price that moves first.** Measured on 2026-12-09 against PopDEX testnet:
//!   Binance's BTC price leads PopDEX's BTC book by about 1.4 s (and its index by about 0.9 s,
//!   which updates only every 1.5 s or so); OKX's gold leads PopDEX's by 0.1 to 0.2 s. A taker
//!   who watches the outside price picks off a quote that still sits at the old price; that is
//!   most of what a passive maker loses on the price. Each market has a primary reference and a
//!   second one used while the first is quiet (Binance spot for BTC and ETH, OKX's swaps for
//!   gold, the S&P 500 and the Nasdaq 100, with Binance's futures behind them).
//! - **A fair price**: the outside price times a slow average of PopDEX's book over it (the
//!   basis, 30 s), so a move outside shows at once while PopDEX's book still lags; and the
//!   outside price's volatility, per second.
//! - **The account push**: orders and fills of up to [`MAX_PUSHED_WALLETS`] market making
//!   wallets (PopDEX's cap on account channels per IP), so a fill is known within a second
//!   instead of on the next read.
//!
//! Without a fresh outside price (a feed down, a market without one) there is no fair price,
//! and market making quotes at PopDEX's touch as before. Nothing here places an order.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use bot_popdex::config::Network;
use bot_popdex::feeds::{AccountEvent, parse_account};
use bot_popdex::ws::{self, WsCommand, WsConfig, WsEvent};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::venues::OrderState;

/// An outside price older than this is not used.
pub const REF_FRESH_MS: i64 = 2_000;
/// PopDEX pushes a book only when it changes, so a quiet book stays good while its socket is
/// up, for at most this long; every book is dropped when the socket goes down.
pub const BOOK_FRESH_MS: i64 = 60_000;
/// The basis averages over this long.
pub const BASIS_TAU_MS: f64 = 30_000.0;
/// The basis is used once it has this many samples over at least [`BASIS_WARM_MS`].
pub const BASIS_WARM_SAMPLES: u32 = 40;
pub const BASIS_WARM_MS: i64 = 10_000;
/// The one-second volatility is reported once it has this many samples behind it; before,
/// it reads 0 (unknown).
pub const VOL_WARM_SAMPLES: u32 = 30;
/// PopDEX's cap on wallets in account channels, per IP.
pub const MAX_PUSHED_WALLETS: usize = 10;

/// Where an outside price comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    BinanceSpot,
    BinanceFutures,
    Okx,
}

/// A market's outside references, the primary first: (source, that source's instrument).
pub fn references(market: &str) -> Vec<(Source, &'static str)> {
    match market {
        "BTC" => vec![(Source::BinanceSpot, "BTCUSDT"), (Source::Okx, "BTC-USDT")],
        "ETH" => vec![(Source::BinanceSpot, "ETHUSDT"), (Source::Okx, "ETH-USDT")],
        "XAU" => vec![(Source::Okx, "XAU-USDT-SWAP"), (Source::BinanceFutures, "XAUUSDT")],
        "US500" => vec![(Source::Okx, "US500-USDT-SWAP"), (Source::BinanceFutures, "SPYUSDT")],
        "TECH100" => vec![(Source::Okx, "US100-USDT-SWAP"), (Source::BinanceFutures, "QQQUSDT")],
        _ => Vec::new(),
    }
}

/// One outside reference of one market, and PopDEX's book over it.
#[derive(Debug, Clone, Copy, Default)]
struct Reference {
    mid: f64,
    ms: i64,
    /// PopDEX's mid over this reference's, averaged.
    basis: f64,
    basis_since_ms: i64,
    basis_ms: i64,
    samples: u32,
}

/// What is known of one market.
#[derive(Debug, Clone, Default)]
struct Sig {
    bid: f64,
    ask: f64,
    book_ms: i64,
    refs: [Reference; 2],
    /// Variance of one-second log returns of the price in use, in bps squared.
    var_bps2: f64,
    vol_mid: f64,
    vol_ms: i64,
    /// One-second samples in the variance since it last started over.
    vol_n: u32,
}

/// The fair price of a market now, and how much it moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fair {
    pub fair: f64,
    /// Standard deviation of a one-second move, in bps.
    pub vol_bps: f64,
}

/// Live prices of the market making markets.
#[derive(Default)]
pub struct Signals {
    markets: RwLock<HashMap<String, Sig>>,
}

impl Signals {
    pub fn new() -> Self {
        Self::default()
    }

    /// PopDEX's top of book for `market`.
    pub fn on_book(&self, market: &str, bid: f64, ask: f64, now_ms: i64) {
        if !(bid > 0.0 && ask > bid) {
            return;
        }
        let mut all = self.markets.write().expect("signals lock");
        let s = all.entry(market.to_string()).or_default();
        s.bid = bid;
        s.ask = ask;
        s.book_ms = now_ms;
        if s.refs.iter().all(|r| now_ms - r.ms > REF_FRESH_MS) {
            vol_sample(s, (bid + ask) / 2.0, now_ms);
        }
    }

    /// An outside price for `market` from its reference `which` (0 the primary, 1 the second).
    pub fn on_ref(&self, market: &str, which: usize, mid: f64, now_ms: i64) {
        if mid <= 0.0 || which > 1 {
            return;
        }
        let mut all = self.markets.write().expect("signals lock");
        let s = all.entry(market.to_string()).or_default();
        let book_fresh = now_ms - s.book_ms <= BOOK_FRESH_MS && s.bid > 0.0;
        let book_mid = (s.bid + s.ask) / 2.0;
        let r = &mut s.refs[which];
        r.mid = mid;
        r.ms = now_ms;
        if book_fresh {
            let ratio = book_mid / mid;
            if r.samples == 0 || now_ms - r.basis_ms > 60_000 {
                r.basis = ratio;
                r.basis_since_ms = now_ms;
                r.samples = 1;
            } else {
                let dt = (now_ms - r.basis_ms).max(0) as f64;
                let a = 1.0 - (-dt / BASIS_TAU_MS).exp();
                r.basis += a * (ratio - r.basis);
                r.samples = r.samples.saturating_add(1);
            }
            r.basis_ms = now_ms;
        }
        // in PopDEX's own units (the basis takes out another scale, SPY's for the S&P 500)
        let scaled = if r.samples > 0 { mid * r.basis } else { 0.0 };
        let in_use = which == 0 || now_ms - s.refs[0].ms > REF_FRESH_MS;
        if in_use && scaled > 0.0 {
            vol_sample(s, scaled, now_ms);
        }
    }

    /// PopDEX's book feed went down: no book is trusted until it is back.
    pub fn books_down(&self) {
        for s in self.markets.write().expect("signals lock").values_mut() {
            s.book_ms = 0;
        }
    }

    /// PopDEX's touch for `market`, when it is fresh.
    pub fn book(&self, market: &str, now_ms: i64) -> Option<(f64, f64)> {
        let all = self.markets.read().expect("signals lock");
        let s = all.get(market)?;
        (now_ms - s.book_ms <= BOOK_FRESH_MS && s.bid > 0.0 && s.ask > s.bid).then_some((s.bid, s.ask))
    }

    /// The fair price of `market` now: its freshest warm reference times its basis; None when
    /// no reference is fresh and warm.
    pub fn fair(&self, market: &str, now_ms: i64) -> Option<Fair> {
        let all = self.markets.read().expect("signals lock");
        let s = all.get(market)?;
        let usable =
            |r: &Reference| now_ms - r.ms <= REF_FRESH_MS && r.samples >= BASIS_WARM_SAMPLES && r.basis_ms - r.basis_since_ms >= BASIS_WARM_MS && r.basis > 0.0;
        let r = s.refs.iter().find(|r| usable(r))?;
        // 0 until the variance has VOL_WARM_SAMPLES behind it: unknown, not calm
        let vol_bps = if s.vol_n >= VOL_WARM_SAMPLES { s.var_bps2.sqrt() } else { 0.0 };
        Some(Fair { fair: r.mid * r.basis, vol_bps })
    }
}

/// One-second volatility of the price in use, sampled at most once a second.
fn vol_sample(s: &mut Sig, mid: f64, now_ms: i64) {
    if s.vol_ms == 0 || now_ms - s.vol_ms > 30_000 {
        s.vol_mid = mid;
        s.vol_ms = now_ms;
        s.var_bps2 = 0.0;
        s.vol_n = 0;
        return;
    }
    let dt = (now_ms - s.vol_ms) as f64 / 1_000.0;
    if dt < 1.0 {
        return;
    }
    let r = (mid / s.vol_mid).ln() * 10_000.0;
    let per_second = r * r / dt;
    s.var_bps2 = if s.vol_n == 0 { per_second } else { s.var_bps2 + 0.05 * (per_second - s.var_bps2) };
    s.vol_n = s.vol_n.saturating_add(1);
    s.vol_mid = mid;
    s.vol_ms = now_ms;
}

// -- feeds ---------------------------------------------------------------------------------------

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// Starts the feeds for `markets` (PopDEX's names: "BTC", "XAU", "TECH100"): PopDEX's book on
/// one connection, and each outside source on one connection of its own. They reconnect on
/// their own and run for as long as the process.
pub fn spawn(signals: Arc<Signals>, network: Network, markets: &[String]) {
    // PopDEX: the top five levels of every market on one socket
    let symbols: HashMap<String, String> = markets.iter().map(|m| (format!("{m}USDT"), m.clone())).collect();
    let sub = json!({"op": "subscribe", "args": symbols.keys().map(|s| json!({"category": "Futures", "topic": "books5", "symbol": s})).collect::<Vec<_>>()})
        .to_string();
    let cfg = WsConfig { stale_after: Duration::from_secs(20), ..WsConfig::popdex(network.ws_url()) };
    let sig = signals.clone();
    let down = signals.clone();
    run_feed(
        "PopDEX books",
        cfg,
        vec![sub],
        move || down.books_down(),
        move |text, now| {
            let Ok(m) = serde_json::from_str::<Value>(text) else { return };
            let Some(market) = m.pointer("/arg/symbol").and_then(Value::as_str).and_then(|s| symbols.get(s)) else { return };
            let items: Vec<&Value> = match m.get("data") {
                Some(Value::Array(a)) => a.iter().collect(),
                Some(v @ Value::Object(_)) => vec![v],
                _ => return,
            };
            for d in items {
                let bid = num(d.pointer("/b/0/0"));
                let ask = num(d.pointer("/a/0/0"));
                if let (Some(b), Some(a)) = (bid, ask) {
                    sig.on_book(market, b, a, now);
                }
            }
        },
    );

    // the outside references, grouped by source
    let mut by_source: HashMap<Source, Vec<(String, &'static str, usize)>> = HashMap::new();
    for m in markets {
        for (which, (src, inst)) in references(m).into_iter().enumerate() {
            by_source.entry(src).or_default().push((m.clone(), inst, which));
        }
    }
    for (src, list) in by_source {
        let route: HashMap<String, Vec<(String, usize)>> = list.iter().fold(HashMap::new(), |mut acc, (m, inst, which)| {
            acc.entry(inst.to_string()).or_insert_with(Vec::new).push((m.clone(), *which));
            acc
        });
        let sig = signals.clone();
        match src {
            Source::BinanceSpot | Source::BinanceFutures => {
                let host = if src == Source::BinanceSpot { "wss://stream.binance.com:9443" } else { "wss://fstream.binance.com" };
                let streams: Vec<String> = route.keys().map(|i| format!("{}@bookTicker", i.to_lowercase())).collect();
                let url = format!("{host}/stream?streams={}", streams.join("/"));
                let cfg = outside_cfg(&url, None);
                run_feed(
                    "Binance",
                    cfg,
                    Vec::new(),
                    || {},
                    move |text, now| {
                        let Ok(m) = serde_json::from_str::<Value>(text) else { return };
                        let d = m.get("data").unwrap_or(&m);
                        let (Some(inst), Some(b), Some(a)) = (d.get("s").and_then(Value::as_str), num(d.get("b")), num(d.get("a"))) else { return };
                        for (market, which) in route.get(inst).into_iter().flatten() {
                            sig.on_ref(market, *which, (a + b) / 2.0, now);
                        }
                    },
                );
            }
            Source::Okx => {
                let sub = json!({"op": "subscribe", "args": route.keys().map(|i| json!({"channel": "bbo-tbt", "instId": i})).collect::<Vec<_>>()}).to_string();
                let cfg = outside_cfg("wss://ws.okx.com:8443/ws/v5/public", Some("ping"));
                run_feed(
                    "OKX",
                    cfg,
                    vec![sub],
                    || {},
                    move |text, now| {
                        let Ok(m) = serde_json::from_str::<Value>(text) else { return };
                        let Some(inst) = m.pointer("/arg/instId").and_then(Value::as_str) else { return };
                        for d in m.get("data").and_then(Value::as_array).into_iter().flatten() {
                            let (Some(b), Some(a)) = (num(d.pointer("/bids/0/0")), num(d.pointer("/asks/0/0"))) else { continue };
                            for (market, which) in route.get(inst).into_iter().flatten() {
                                sig.on_ref(market, *which, (a + b) / 2.0, now);
                            }
                        }
                    },
                );
            }
        }
    }
}

fn outside_cfg(url: &str, app_ping: Option<&str>) -> WsConfig {
    WsConfig {
        url: url.to_string(),
        app_ping: app_ping.map(str::to_string),
        pong: app_ping.map(|_| "pong".to_string()),
        ping_interval: Duration::from_secs(20),
        pong_timeout: Duration::from_secs(10),
        stale_after: Duration::from_secs(30),
        backoff_base: Duration::from_secs(1),
        backoff_cap: Duration::from_secs(60),
        healthy_after: Duration::from_secs(60),
        max_connects_per_min: 6,
    }
}

/// One connection, its messages handed to `on_text` with the time they arrived; `on_down` when
/// it drops.
fn run_feed(
    name: &'static str,
    cfg: WsConfig,
    subs: Vec<String>,
    mut on_down: impl FnMut() + Send + 'static,
    mut on_text: impl FnMut(&str, i64) + Send + 'static,
) {
    tokio::spawn(async move {
        let (tx, mut rx) = mpsc::channel(4096);
        let (_cmd, _h) = ws::spawn(cfg, subs, tx);
        while let Some(ev) = rx.recv().await {
            match ev {
                WsEvent::Text { text, recv_ms } => on_text(&text, recv_ms),
                WsEvent::Connected { .. } => tracing::info!("{name} feed connected"),
                WsEvent::Disconnected { reason } => {
                    on_down();
                    tracing::info!("{name} feed down: {reason}");
                }
            }
        }
    });
}

// -- the account push --------------------------------------------------------------------------

/// One order as the account push last told it.
#[derive(Debug, Clone, Copy, Default)]
struct Pushed {
    filled: f64,
    ended: bool,
    /// Fees of its fills so far (USD, positive paid), and the quantity they cover.
    fee: f64,
    fee_qty: f64,
    at_ms: i64,
}

/// Orders and fills of the market making wallets, pushed by PopDEX.
pub struct Push {
    cmd: Mutex<Option<mpsc::Sender<WsCommand>>>,
    wallets: Mutex<HashSet<String>>,
    connected: std::sync::atomic::AtomicBool,
    orders: Mutex<HashMap<u128, Pushed>>,
}

/// PopDEX's order statuses that end an order.
fn ended(status: &str) -> bool {
    matches!(status, "FullyFilled" | "Filled" | "Cancelled" | "Canceled" | "PartiallyFilledCancelled" | "PartiallyFilledCanceled" | "Rejected")
}

fn subscribe(op: &str, wallet: &str) -> String {
    let args: Vec<Value> = ["order", "fill"].iter().map(|t| json!({"walletId": wallet, "topic": t})).collect();
    json!({"op": op, "args": args}).to_string()
}

impl Push {
    /// Not connected to anything (tests, paper mode): every lookup says "unknown".
    pub fn off() -> Self {
        Self { cmd: Mutex::new(None), wallets: Mutex::default(), connected: Default::default(), orders: Mutex::default() }
    }

    /// Connects PopDEX's account channels; wallets are added with [`Push::track`].
    pub fn spawn(network: Network) -> Arc<Self> {
        let push = Arc::new(Self::off());
        let (tx, mut rx) = mpsc::channel(4096);
        let (cmd, _h) = ws::spawn(WsConfig { stale_after: Duration::from_secs(60), ..WsConfig::popdex(network.ws_url()) }, Vec::new(), tx);
        *push.cmd.lock().expect("push lock") = Some(cmd.clone());
        let p = push.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    WsEvent::Connected { .. } => {
                        p.connected.store(true, std::sync::atomic::Ordering::Relaxed);
                        let wallets: Vec<String> = p.wallets.lock().expect("push lock").iter().cloned().collect();
                        for w in wallets {
                            let _ = cmd.send(WsCommand::Send(subscribe("subscribe", &w))).await;
                        }
                        tracing::info!("PopDEX account push connected");
                    }
                    WsEvent::Disconnected { reason } => {
                        p.connected.store(false, std::sync::atomic::Ordering::Relaxed);
                        tracing::info!("PopDEX account push down: {reason}");
                    }
                    WsEvent::Text { text, recv_ms } => p.take(&parse_account(&text), recv_ms),
                }
            }
        });
        push
    }

    /// Follows `wallet`'s orders, when there is room; false when there is none (its run then
    /// reads its orders instead).
    pub fn track(&self, wallet: &str) -> bool {
        let wallet = wallet.to_lowercase();
        let mut all = self.wallets.lock().expect("push lock");
        if all.contains(&wallet) {
            return true;
        }
        if all.len() >= MAX_PUSHED_WALLETS {
            return false;
        }
        all.insert(wallet.clone());
        if let Some(cmd) = self.cmd.lock().expect("push lock").as_ref() {
            let _ = cmd.try_send(WsCommand::Send(subscribe("subscribe", &wallet)));
        }
        true
    }

    pub fn untrack(&self, wallet: &str) {
        let wallet = wallet.to_lowercase();
        if self.wallets.lock().expect("push lock").remove(&wallet)
            && let Some(cmd) = self.cmd.lock().expect("push lock").as_ref()
        {
            let _ = cmd.try_send(WsCommand::Send(subscribe("unsubscribe", &wallet)));
        }
    }

    /// Whether `wallet`'s orders come pushed now.
    pub fn live_for(&self, wallet: &str) -> bool {
        self.connected.load(std::sync::atomic::Ordering::Relaxed) && self.wallets.lock().expect("push lock").contains(&wallet.to_lowercase())
    }

    fn take(&self, events: &[AccountEvent], now_ms: i64) {
        let mut orders = self.orders.lock().expect("push lock");
        for e in events {
            match e {
                AccountEvent::Order(o) => {
                    let Ok(id) = o.order_id.parse::<u128>() else { continue };
                    let p = orders.entry(id).or_default();
                    p.filled = p.filled.max(o.filled_qty.unwrap_or(0.0));
                    p.ended |= ended(&o.status);
                    p.at_ms = now_ms;
                }
                AccountEvent::Fill(f) => {
                    let Ok(id) = f.order_id.parse::<u128>() else { continue };
                    let p = orders.entry(id).or_default();
                    p.fee += f.fee;
                    p.fee_qty += f.qty;
                    p.at_ms = now_ms;
                }
                _ => {}
            }
        }
        if orders.len() > 20_000 {
            orders.retain(|_, p| now_ms - p.at_ms < 600_000);
        }
    }

    /// What the push says of these orders of `wallet`: an order it has said nothing of yet is
    /// live and unfilled (it was just placed). An order is reported ended only once the fees of
    /// all it filled have arrived, so a fee is never lost. None when the push does not follow
    /// the wallet now.
    pub fn states(&self, wallet: &str, ids: &[u128]) -> Option<Vec<OrderState>> {
        if !self.live_for(wallet) {
            return None;
        }
        let orders = self.orders.lock().expect("push lock");
        Some(
            ids.iter()
                .map(|&id| match orders.get(&id) {
                    None => OrderState { id, filled: 0.0, live: true, fee: None },
                    Some(p) => {
                        let fees_in = p.fee_qty + 1e-12 >= p.filled;
                        let done = p.ended && fees_in;
                        OrderState { id, filled: p.filled.max(p.fee_qty), live: !done, fee: done.then_some(p.fee) }
                    }
                })
                .collect(),
        )
    }

    /// For tests: what PopDEX would push.
    #[cfg(test)]
    pub fn take_text(&self, text: &str, now_ms: i64) {
        self.take(&parse_account(text), now_ms);
    }

    #[cfg(test)]
    pub fn force_live(&self, wallet: &str) {
        self.connected.store(true, std::sync::atomic::Ordering::Relaxed);
        self.wallets.lock().expect("push lock").insert(wallet.to_lowercase());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A warm basis: PopDEX's book 5 bps under the reference for 20 s.
    fn warm(s: &Signals, market: &str) -> i64 {
        let mut t = 1_000_000;
        for _ in 0..80 {
            s.on_book(market, 99.94, 99.96, t);
            s.on_ref(market, 0, 100.0, t + 10);
            t += 250;
        }
        t
    }

    /// Against the real feeds (PopDEX testnet, Binance, OKX): public prices only, nothing is
    /// placed. `cargo test -p bot --lib live_feeds -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_feeds_give_every_market_a_book_and_a_fair_price() {
        bot_popdex::ws::init_tls();
        let s = Arc::new(Signals::new());
        let markets: Vec<String> = crate::maker::default_markets();
        spawn(s.clone(), Network::Testnet, &markets);
        tokio::time::sleep(Duration::from_secs(35)).await;
        let now = bot_popdex::ws::now_ms();
        let mut missing = Vec::new();
        for m in &markets {
            let book = s.book(m, now);
            let fair = s.fair(m, now);
            println!("{m}: book {book:?} fair {fair:?}");
            if book.is_none() || fair.is_none() {
                missing.push(m.clone());
            }
        }
        assert!(missing.is_empty(), "no book or fair price for {missing:?}");
    }

    #[test]
    fn the_fair_price_follows_the_outside_price_at_once_and_the_book_slowly() {
        let s = Signals::new();
        assert_eq!(s.fair("BTC", 0), None, "nothing known");
        let t = warm(&s, "BTC");
        let f = s.fair("BTC", t).unwrap();
        assert!((f.fair - 99.95).abs() < 0.005, "the basis carries PopDEX's discount: {}", f.fair);
        // the outside price jumps 10 bps; PopDEX's book has not moved yet
        s.on_ref("BTC", 0, 100.10, t + 100);
        let f = s.fair("BTC", t + 100).unwrap();
        assert!((f.fair - 100.05).abs() < 0.01, "the move shows at once: {}", f.fair);
        assert!(s.fair("BTC", t + 100 + REF_FRESH_MS + 1).is_none(), "a stale reference gives no fair price");
    }

    #[test]
    fn the_second_reference_stands_in_while_the_first_is_quiet() {
        let s = Signals::new();
        let mut t = 1_000_000;
        for _ in 0..80 {
            s.on_book("US500", 7000.0, 7000.2, t);
            s.on_ref("US500", 1, 700.01, t + 5); // SPY: a tenth of the index
            t += 250;
        }
        let f = s.fair("US500", t).unwrap();
        assert!((f.fair - 7000.1).abs() < 0.5, "another scale, its own basis: {}", f.fair);
    }

    #[test]
    fn volatility_reads_unknown_until_it_is_measured() {
        let s = Signals::new();
        let t = warm(&s, "BTC");
        // 20 s of samples at 4 Hz is about 20 one-second samples: not yet
        assert_eq!(s.fair("BTC", t).unwrap().vol_bps, 0.0, "unknown, never \"calm\"");
        let mut t = t;
        for i in 0..40 {
            s.on_book("BTC", 99.94, 99.96, t);
            s.on_ref("BTC", 0, if i % 2 == 0 { 100.0 } else { 100.01 }, t + 10);
            t += 1_000;
        }
        let v = s.fair("BTC", t).unwrap().vol_bps;
        assert!(v > 0.5 && v < 2.0, "about 1 bp a second: {v}");
    }

    #[test]
    fn a_cold_basis_is_not_used() {
        let s = Signals::new();
        s.on_book("ETH", 1999.0, 2001.0, 1_000);
        s.on_ref("ETH", 0, 2000.0, 1_010);
        assert!(s.fair("ETH", 1_020).is_none());
    }

    #[test]
    fn the_push_reports_an_order_ended_only_with_its_fees() {
        let p = Push::off();
        let w = "0xAbC";
        assert!(p.states(w, &[7]).is_none(), "not followed");
        p.force_live(w);
        assert_eq!(p.states(w, &[7]).unwrap()[0], OrderState { id: 7, filled: 0.0, live: true, fee: None }, "just placed");
        p.take_text(r#"{"arg":{"walletId":"0xabc","topic":"order"},"data":[{"orderId":"7","status":"FullyFilled","filledQty":"0.002"}]}"#, 1);
        assert!(p.states(w, &[7]).unwrap()[0].live, "its fill's fee has not arrived");
        p.take_text(r#"{"arg":{"walletId":"0xabc","topic":"fill"},"data":[{"orderId":"7","execId":"1","execPrice":"50000","execQty":"0.002","tradeScope":"Maker","feeDetail":[{"fee":"0.012"}]}]}"#, 2);
        let st = p.states(w, &[7]).unwrap()[0];
        assert_eq!((st.filled, st.live), (0.002, false));
        assert!((st.fee.unwrap() - 0.012).abs() < 1e-12);
    }
}
