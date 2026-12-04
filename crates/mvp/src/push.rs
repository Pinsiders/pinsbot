//! Holding one of X's persistent HTTP streams open (the Activity API stream and the Filtered
//! Stream work the same way): one JSON object per line, a `\r\n` keep-alive at least every
//! 20 s, the app's Bearer token.
//!
//! - 30 s without data or a keep-alive means the connection is dead; it is reopened.
//! - Reconnects follow X's recommended backoff: linear from 250 ms (to 16 s) after a network
//!   drop, doubling from 5 s (to 320 s) after an HTTP error, doubling from 60 s after a 429.
//! - 401 or 403 stops the stream for good (a bad token or no access); the caller's backstop
//!   keeps running.

use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::mentions::{MentionRef, snowflake_ms};
use crate::xapi;

/// X sends a keep-alive at least every 20 s.
const STALL: Duration = Duration::from_secs(30);

/// One stream endpoint.
pub struct Feed<'a> {
    /// For the log.
    pub name: &'static str,
    pub url: String,
    pub query: Vec<(String, String)>,
    pub bearer: &'a str,
    /// On a reconnect, ask for the minutes missed (`backfill_minutes`, 1 to 5).
    pub backfill: bool,
}

/// The connection's state, for the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Up,
    /// Dropped. `alive_ms` is when the last byte (data or keep-alive) arrived: posts from then
    /// on may have been missed.
    Down {
        alive_ms: i64,
    },
}

/// Why the stream stopped for good.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// X refused the Bearer token (401 or 403), or the app has no access to this stream.
    Refused(String),
    /// The receiver is gone (shutting down).
    Closed,
}

enum Drop {
    Closed,
    Lost(String),
}

fn now_ms() -> i64 {
    pinmaker_popdex::ws::now_ms()
}

async fn read(
    resp: &mut reqwest::Response,
    name: &str,
    parse: &impl Fn(&str) -> Option<MentionRef>,
    tx: &mpsc::Sender<MentionRef>,
    alive_ms: &mut i64,
) -> Drop {
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let chunk = match tokio::time::timeout(STALL, resp.chunk()).await {
            Err(_) => return Drop::Lost(format!("no data or keep-alive for {} s", STALL.as_secs())),
            Ok(Err(e)) => return Drop::Lost(e.to_string()),
            Ok(Ok(None)) => return Drop::Lost("X closed the stream".into()),
            Ok(Ok(Some(c))) => c,
        };
        *alive_ms = now_ms();
        buf.extend_from_slice(&chunk);
        while let Some(end) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if line.is_empty() {
                continue; // keep-alive
            }
            if let Some(m) = parse(line) {
                if let Some(ms) = snowflake_ms(&m.id) {
                    tracing::info!("{name}: post {} pushed {} ms after it was posted", m.id, now_ms() - ms);
                }
                if tx.send(m).await.is_err() {
                    return Drop::Closed;
                }
            }
        }
        if buf.len() > 8 << 20 {
            return Drop::Lost("a line over 8 MB".into());
        }
    }
}

/// Holds `feed` open and forwards what `parse` reads from each line until a stop condition,
/// reconnecting in between. `on_link` is told when the stream connects and drops.
pub async fn hold(feed: Feed<'_>, parse: impl Fn(&str) -> Option<MentionRef>, tx: mpsc::Sender<MentionRef>, on_link: impl Fn(Link)) -> Stop {
    let http = match reqwest::Client::builder().connect_timeout(Duration::from_secs(10)).user_agent("pinmaker-mvp").build() {
        Ok(h) => h,
        Err(e) => return Stop::Refused(e.to_string()),
    };
    let name = feed.name;
    let mut lost_at_ms: Option<i64> = None;
    let mut wait = Duration::ZERO;
    loop {
        // on the first connection the caller's start-up catch-up covers the recent past
        let backfill = lost_at_ms.filter(|_| feed.backfill).map(|t| ((now_ms() - t) / 60_000 + 1).clamp(1, 5));
        let mut rb = http.get(&feed.url).query(&feed.query).bearer_auth(feed.bearer);
        if let Some(b) = backfill {
            rb = rb.query(&[("backfill_minutes", b)]);
        }
        match rb.send().await {
            Ok(mut resp) if resp.status().is_success() => {
                tracing::info!("{name} connected{}", backfill.map(|b| format!(" with {b} min of backfill")).unwrap_or_default());
                on_link(Link::Up);
                let opened = Instant::now();
                let mut alive_ms = now_ms();
                let why = read(&mut resp, name, &parse, &tx, &mut alive_ms).await;
                on_link(Link::Down { alive_ms });
                match why {
                    Drop::Closed => return Stop::Closed,
                    Drop::Lost(e) => tracing::warn!("{name} dropped: {e}"),
                }
                lost_at_ms = Some(alive_ms);
                if opened.elapsed() > Duration::from_secs(60) {
                    wait = Duration::ZERO;
                }
                wait = (wait + Duration::from_millis(250)).min(Duration::from_secs(16));
            }
            Ok(resp) => {
                let status = resp.status().as_u16();
                let body = resp.text().await.unwrap_or_default();
                let why = format!("HTTP {status}: {}", xapi::detail(&body));
                tracing::warn!("{name} refused: {why}");
                wait = match status {
                    401 | 403 => return Stop::Refused(why),
                    429 => (wait * 2).clamp(Duration::from_secs(60), Duration::from_secs(900)),
                    _ => (wait * 2).clamp(Duration::from_secs(5), Duration::from_secs(320)),
                };
            }
            Err(e) => {
                tracing::warn!("{name} connect failed: {e}");
                wait = (wait + Duration::from_millis(250)).min(Duration::from_secs(16));
            }
        }
        if tx.is_closed() {
            return Stop::Closed;
        }
        tokio::time::sleep(wait).await;
    }
}
