//! Market and account feeds on top of [`crate::ws`].
//!
//! Market: one connection per market with books, books5, publicTrade and ticker. The book
//! is rebuilt from deltas and cross-checked against books5; a persistent mismatch, a
//! crossed book or an out-of-order delta triggers a resubscribe for a fresh snapshot.
//! Account: orders, fills, positions and balances for up to 10 wallets per IP (PopDEX's
//! cap on account-channel subscriptions).

use std::collections::HashMap;
use std::time::Duration;

use alloy_primitives::Address;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::book::{BookConsistency, L2Book, Level, Verdict, price_key};
use crate::config::Network;
use crate::error::{Error, Result};
use crate::ws::{self, WsCommand, WsConfig, WsEvent};

#[derive(Debug, Clone, PartialEq)]
pub enum MarketEvent {
    Book { market: String, recv_ms: i64, block_ts_ms: Option<i64>, block: Option<u64>, best_bid: f64, bid_sz: f64, best_ask: f64, ask_sz: f64 },
    Trade { market: String, recv_ms: i64, block_ts_ms: Option<i64>, exec_id: u64, px: f64, sz: f64, side: i8 },
    Ticker { market: String, recv_ms: i64, mark: Option<f64>, index: Option<f64>, funding_rate: Option<f64> },
    Status { market: String, connected: bool, detail: String },
    Resync { market: String, reason: String },
}

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

fn levels(v: Option<&Value>) -> Vec<Level> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|l| Some((price_key(l.get(0)?.as_str()?)?, l.get(1)?.as_str()?.parse::<f64>().ok()?))).collect())
        .unwrap_or_default()
}

pub fn subscribe_msg(market: &str, topics: &[&str]) -> String {
    json!({"op": "subscribe", "args": topics.iter().map(|t| json!({"category": "Futures", "topic": t, "symbol": market})).collect::<Vec<_>>()}).to_string()
}

/// Pure message processing for one market (no IO), so it can be tested on recorded data.
#[derive(Debug, Default)]
pub struct MarketState {
    pub market: String,
    pub book: L2Book,
    consistency: BookConsistency,
    last_top: Option<(f64, f64, f64, f64)>,
    last_resync_ms: i64,
    pub resyncs: u64,
    pub desyncs: u64,
    pub transients: u64,
    pub crossed: u64,
    pub out_of_order: u64,
}

pub const MIN_RESYNC_MS: i64 = 5_000;

impl MarketState {
    pub fn new(market: &str) -> Self {
        Self { market: market.to_string(), last_resync_ms: -MIN_RESYNC_MS, ..Default::default() }
    }

    pub fn on_connect(&mut self) {
        self.book.reset();
        self.consistency.reset();
        self.last_top = None;
    }

    /// Returns events plus `Some(reason)` when the book should be resynced now.
    pub fn on_text(&mut self, text: &str, recv_ms: i64) -> (Vec<MarketEvent>, Option<String>) {
        let mut out = Vec::new();
        let Ok(m) = serde_json::from_str::<Value>(text) else { return (out, None) };
        if m.get("event").is_some() {
            return (out, None);
        }
        let topic = m.pointer("/arg/topic").and_then(Value::as_str).unwrap_or_default();
        let block = int(m.get("blockNumber")).map(|b| b as u64);
        let block_ts = int(m.get("blockTimestamp"));
        let mut resync = None;
        match topic {
            "books" => {
                let (b, a) = (levels(m.pointer("/data/b")), levels(m.pointer("/data/a")));
                if m.get("action").and_then(Value::as_str) == Some("snapshot") {
                    self.book.apply_snapshot(&b, &a, block);
                    self.consistency.reset();
                } else if self.book.valid {
                    if let (Some(nb), Some(cur)) = (block, self.book.block)
                        && nb < cur
                    {
                        self.out_of_order += 1;
                        resync = Some("out-of-order delta".to_string());
                    } else {
                        self.book.apply_delta(&b, &a, block);
                        if self.book.is_crossed() {
                            self.crossed += 1;
                            resync = Some("crossed book after delta".to_string());
                        }
                    }
                }
                if resync.is_none()
                    && let (Some((bb, bs)), Some((ba, as_))) = (self.book.best_bid(), self.book.best_ask())
                    && self.last_top != Some((bb, bs, ba, as_))
                {
                    self.last_top = Some((bb, bs, ba, as_));
                    out.push(MarketEvent::Book {
                        market: self.market.clone(),
                        recv_ms,
                        block_ts_ms: block_ts,
                        block,
                        best_bid: bb,
                        bid_sz: bs,
                        best_ask: ba,
                        ask_sz: as_,
                    });
                }
            }
            "books5" => {
                let (b, a) = (levels(m.pointer("/data/b")), levels(m.pointer("/data/a")));
                match self.consistency.check(&self.book, &b, &a, block, recv_ms) {
                    Verdict::Transient => self.transients += 1,
                    Verdict::Desync => {
                        self.desyncs += 1;
                        resync = Some("rebuilt book disagrees with books5".to_string());
                    }
                    Verdict::Match | Verdict::Skipped => {}
                }
            }
            "publicTrade" => {
                for t in m.get("data").and_then(Value::as_array).into_iter().flatten() {
                    if let (Some(id), Some(px), Some(sz)) = (int(t.get("execId")), num(t.get("price")), num(t.get("size"))) {
                        let side = if t.get("side").and_then(Value::as_str) == Some("Buy") { 1 } else { -1 };
                        out.push(MarketEvent::Trade { market: self.market.clone(), recv_ms, block_ts_ms: block_ts, exec_id: id as u64, px, sz, side });
                    }
                }
            }
            "ticker" => {
                let d = m.get("data");
                out.push(MarketEvent::Ticker {
                    market: self.market.clone(),
                    recv_ms,
                    mark: d.and_then(|d| num(d.get("markPrice"))),
                    index: d.and_then(|d| num(d.get("indexPrice"))),
                    funding_rate: d.and_then(|d| num(d.get("fundingRate"))),
                });
            }
            _ => {}
        }
        // rate-limit resyncs; the book is invalid until the fresh snapshot arrives
        let resync = resync.filter(|_| recv_ms - self.last_resync_ms >= MIN_RESYNC_MS);
        if let Some(r) = &resync {
            self.last_resync_ms = recv_ms;
            self.resyncs += 1;
            self.book.reset();
            self.consistency.reset();
            self.last_top = None;
            out.push(MarketEvent::Resync { market: self.market.clone(), reason: r.clone() });
        }
        (out, resync)
    }
}

/// Spawns one feed task per market; all events arrive on the returned receiver.
pub fn spawn_market_feeds(network: Network, markets: &[String]) -> mpsc::Receiver<MarketEvent> {
    let with: Vec<(String, Duration)> = markets.iter().map(|m| (m.clone(), WsConfig::popdex("").stale_after)).collect();
    spawn_market_feeds_with(network, &with)
}

/// Like [`spawn_market_feeds`], with a per-market silence after which the socket is treated
/// as dead and reconnected (busy markets can use a few seconds; quiet ones need longer).
pub fn spawn_market_feeds_with(network: Network, markets: &[(String, Duration)]) -> mpsc::Receiver<MarketEvent> {
    let (tx, rx) = mpsc::channel(4096);
    for (m, stale_after) in markets {
        let market = m.clone();
        let tx = tx.clone();
        let cfg = WsConfig { stale_after: *stale_after, ..WsConfig::popdex(network.ws_url()) };
        tokio::spawn(async move {
            let (ev_tx, mut ev_rx) = mpsc::channel(1024);
            let sub = subscribe_msg(&market, &["books", "books5", "publicTrade", "ticker"]);
            let (cmd, _h) = ws::spawn(cfg, vec![sub], ev_tx);
            let mut st = MarketState::new(&market);
            while let Some(ev) = ev_rx.recv().await {
                let sent = match ev {
                    WsEvent::Connected { conn_id } => {
                        st.on_connect();
                        tx.send(MarketEvent::Status { market: market.clone(), connected: true, detail: format!("conn {conn_id}") }).await
                    }
                    WsEvent::Disconnected { reason } => {
                        st.on_connect();
                        tx.send(MarketEvent::Status { market: market.clone(), connected: false, detail: reason }).await
                    }
                    WsEvent::Text { text, recv_ms } => {
                        let (events, resync) = st.on_text(&text, recv_ms);
                        if resync.is_some() {
                            let unsub = subscribe_msg(&market, &["books"]).replace("\"subscribe\"", "\"unsubscribe\"");
                            let _ = cmd.send(WsCommand::Send(unsub)).await;
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            let _ = cmd.send(WsCommand::Send(subscribe_msg(&market, &["books"]))).await;
                        }
                        let mut r = Ok(());
                        for e in events {
                            r = tx.send(e).await;
                        }
                        r
                    }
                };
                if sent.is_err() {
                    return; // receiver dropped: stop this market
                }
            }
        });
    }
    rx
}

// -- account channels --------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct OrderUpdate {
    pub wallet: String,
    pub order_id: String,
    pub client_oid: Option<String>,
    pub symbol: String,
    pub status: String,
    pub cancel_reason: Option<String>,
    pub side: String,
    pub price: Option<f64>,
    pub qty: Option<f64>,
    pub filled_qty: Option<f64>,
    pub remaining_qty: Option<f64>,
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FillUpdate {
    pub wallet: String,
    pub exec_id: String,
    pub order_id: String,
    pub client_oid: Option<String>,
    pub symbol: String,
    pub side: String,
    pub price: f64,
    pub qty: f64,
    pub maker: bool,
    /// Positive = fee paid, negative = rebate (sign convention since 2026-11-09).
    pub fee: f64,
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PositionUpdate {
    pub wallet: String,
    pub symbol: String,
    pub position_side: String,
    pub hold_qty: f64,
    pub avg_open: Option<f64>,
    pub unrealized_pnl: Option<f64>,
    pub mark: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AccountEvent {
    Order(OrderUpdate),
    Fill(FillUpdate),
    Position(PositionUpdate),
    Balance { wallet: String, equity: Option<f64>, available_margin: Option<f64> },
    Status { connected: bool, detail: String },
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or_default().to_string()
}

fn opt_s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

/// Parses one account-channel push into events.
pub fn parse_account(text: &str) -> Vec<AccountEvent> {
    let Ok(m) = serde_json::from_str::<Value>(text) else { return vec![] };
    let wallet = m.pointer("/arg/walletId").and_then(Value::as_str).unwrap_or_default().to_string();
    let topic = m.pointer("/arg/topic").and_then(Value::as_str).unwrap_or_default();
    let items: Vec<&Value> = match m.get("data") {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(v @ Value::Object(_)) => vec![v],
        _ => vec![],
    };
    items
        .into_iter()
        .filter_map(|d| match topic {
            "order" => Some(AccountEvent::Order(OrderUpdate {
                wallet: wallet.clone(),
                order_id: s(d, "orderId"),
                client_oid: opt_s(d, "clientOid"),
                symbol: s(d, "symbol"),
                status: s(d, "status"),
                cancel_reason: opt_s(d, "cancelReason"),
                side: s(d, "side"),
                price: num(d.get("price")),
                qty: num(d.get("qty")),
                filled_qty: num(d.get("filledQty")),
                remaining_qty: num(d.get("remainingQty")),
                updated_at: int(d.get("updatedAt")),
            })),
            "fill" => Some(AccountEvent::Fill(FillUpdate {
                wallet: wallet.clone(),
                exec_id: s(d, "execId"),
                order_id: s(d, "orderId"),
                client_oid: opt_s(d, "clientOid"),
                symbol: s(d, "symbol"),
                side: s(d, "side"),
                price: num(d.get("execPrice"))?,
                qty: num(d.get("execQty"))?,
                maker: d.get("tradeScope").and_then(Value::as_str) == Some("Maker"),
                fee: d.get("feeDetail").and_then(Value::as_array).map_or(0.0, |a| a.iter().filter_map(|f| num(f.get("fee"))).sum()),
                updated_at: int(d.get("updatedAt")),
            })),
            "position" => Some(AccountEvent::Position(PositionUpdate {
                wallet: wallet.clone(),
                symbol: s(d, "symbol"),
                position_side: s(d, "positionSide"),
                hold_qty: num(d.get("holdQty")).unwrap_or(0.0),
                avg_open: num(d.get("avgOpenPrice")),
                unrealized_pnl: num(d.get("unPnl")),
                mark: num(d.get("markPrice")),
            })),
            "account" => {
                Some(AccountEvent::Balance { wallet: wallet.clone(), equity: num(d.get("accountEquity")), available_margin: num(d.get("availableMargin")) })
            }
            _ => None,
        })
        .collect()
}

pub const MAX_WALLETS_PER_IP: usize = 10;

pub fn spawn_account_feed(network: Network, wallets: &[Address]) -> Result<mpsc::Receiver<AccountEvent>> {
    if wallets.is_empty() || wallets.len() > MAX_WALLETS_PER_IP {
        return Err(Error::Invalid(format!("account feed takes 1 to {MAX_WALLETS_PER_IP} wallets")));
    }
    let args: Vec<Value> =
        wallets.iter().flat_map(|w| ["order", "fill", "position", "account"].map(|t| json!({"walletId": w.to_string(), "topic": t}))).collect();
    let sub = json!({"op": "subscribe", "args": args}).to_string();
    let (tx, rx) = mpsc::channel(4096);
    tokio::spawn(async move {
        let (ev_tx, mut ev_rx) = mpsc::channel(1024);
        let (_cmd, _h) = ws::spawn(WsConfig::popdex(network.ws_url()), vec![sub], ev_tx);
        while let Some(ev) = ev_rx.recv().await {
            let events = match ev {
                WsEvent::Connected { conn_id } => vec![AccountEvent::Status { connected: true, detail: format!("conn {conn_id}") }],
                WsEvent::Disconnected { reason } => vec![AccountEvent::Status { connected: false, detail: reason }],
                WsEvent::Text { text, .. } => parse_account(&text),
            };
            for e in events {
                if tx.send(e).await.is_err() {
                    return;
                }
            }
        }
    });
    Ok(rx)
}

/// Book health summary used by probes and monitoring.
pub fn health(states: &HashMap<String, MarketState>) -> String {
    states
        .values()
        .map(|s| format!("{}: resyncs {} desyncs {} transients {} crossed {}", s.market, s.resyncs, s.desyncs, s.transients, s.crossed))
        .collect::<Vec<_>>()
        .join("; ")
}
