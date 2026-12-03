//! Reference prices for lead-lag: Binance futures book tickers for BTC and ETH, and the
//! TradingView sidecar (`services/tv-feed`) for US500 and US100. Keys match
//! `markets.toml` (`binance_futures:BTCUSDT`, `tradingview:SP:SPX`).

use std::collections::HashMap;
use std::time::Duration;

use pinmaker_popdex::ws::{self, WsConfig, WsEvent};
use serde_json::Value;
use tokio::sync::mpsc;

#[derive(Debug, Clone, PartialEq)]
pub enum RefEvent {
    Price { key: String, t_ms: i64, mid: f64 },
    Status { keys: Vec<String>, connected: bool, detail: String },
}

fn plain(url: &str) -> WsConfig {
    WsConfig {
        url: url.to_string(),
        app_ping: None,
        pong: None,
        ping_interval: Duration::from_secs(20),
        pong_timeout: Duration::from_secs(10),
        stale_after: Duration::from_secs(30),
        backoff_base: Duration::from_secs(1),
        backoff_cap: Duration::from_secs(30),
        healthy_after: Duration::from_secs(60),
        max_connects_per_min: 6,
    }
}

fn num(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// `{"stream":"btcusdt@bookTicker","data":{"s":"BTCUSDT","b":"...","a":"..."}}`
pub fn parse_binance(text: &str, recv_ms: i64) -> Option<RefEvent> {
    let m: Value = serde_json::from_str(text).ok()?;
    let d = m.get("data").unwrap_or(&m);
    let sym = d.get("s")?.as_str()?;
    let (b, a) = (num(d.get("b"))?, num(d.get("a"))?);
    (b > 0.0 && a >= b).then(|| RefEvent::Price { key: format!("binance_futures:{sym}"), t_ms: recv_ms, mid: (a + b) / 2.0 })
}

/// `{"market":"US500USDT","symbol":"SP:SPX","last":7255.1,"ts":1795470000000}`
pub fn parse_tv(text: &str, recv_ms: i64) -> Option<RefEvent> {
    let m: Value = serde_json::from_str(text).ok()?;
    let sym = m.get("symbol")?.as_str()?;
    let last = num(m.get("last"))?;
    (last > 0.0).then(|| RefEvent::Price { key: format!("tradingview:{sym}"), t_ms: recv_ms, mid: last })
}

fn pump(cfg: WsConfig, subscribe: Vec<String>, keys: Vec<String>, parse: fn(&str, i64) -> Option<RefEvent>, out: mpsc::Sender<RefEvent>) {
    tokio::spawn(async move {
        let (ev_tx, mut ev_rx) = mpsc::channel(1024);
        let (_cmd, _h) = ws::spawn(cfg, subscribe, ev_tx);
        while let Some(ev) = ev_rx.recv().await {
            let e = match ev {
                WsEvent::Connected { conn_id } => Some(RefEvent::Status { keys: keys.clone(), connected: true, detail: format!("conn {conn_id}") }),
                WsEvent::Disconnected { reason } => Some(RefEvent::Status { keys: keys.clone(), connected: false, detail: reason }),
                WsEvent::Text { text, recv_ms } => parse(&text, recv_ms),
            };
            if let Some(e) = e
                && out.send(e).await.is_err()
            {
                return;
            }
        }
    });
}

/// Spawns the reference feeds needed by `refs` (market -> key) onto one channel.
pub fn spawn_reference_feeds(refs: &HashMap<String, String>, tv_url: &str) -> mpsc::Receiver<RefEvent> {
    let (tx, rx) = mpsc::channel(4096);
    let mut binance: Vec<String> = refs.values().filter_map(|k| k.strip_prefix("binance_futures:")).map(str::to_lowercase).collect();
    binance.sort();
    binance.dedup();
    if !binance.is_empty() {
        let url =
            format!("wss://fstream.binance.com/public/stream?streams={}", binance.iter().map(|s| format!("{s}@bookTicker")).collect::<Vec<_>>().join("/"));
        let keys = binance.iter().map(|s| format!("binance_futures:{}", s.to_uppercase())).collect();
        pump(plain(&url), vec![], keys, parse_binance, tx.clone());
    }
    let mut tv: Vec<String> = refs.values().filter(|k| k.starts_with("tradingview:")).cloned().collect();
    tv.sort();
    tv.dedup();
    if !tv.is_empty() {
        pump(plain(tv_url), vec![], tv, parse_tv, tx);
    }
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_both_reference_formats() {
        let b = r#"{"stream":"btcusdt@bookTicker","data":{"e":"bookTicker","s":"BTCUSDT","b":"61000.0","B":"2","a":"61001.0","A":"1"}}"#;
        assert_eq!(parse_binance(b, 5), Some(RefEvent::Price { key: "binance_futures:BTCUSDT".into(), t_ms: 5, mid: 61000.5 }));
        assert_eq!(parse_binance(r#"{"result":null,"id":1}"#, 5), None);
        let t = r#"{"market":"US500USDT","symbol":"SP:SPX","last":7255.1,"ts":1795470000000}"#;
        assert_eq!(parse_tv(t, 9), Some(RefEvent::Price { key: "tradingview:SP:SPX".into(), t_ms: 9, mid: 7255.1 }));
        assert_eq!(parse_tv("{}", 9), None);
    }
}
