//! Resilient WebSocket connection: reconnect with backoff, heartbeats, stale detection.

use std::collections::VecDeque;
use std::sync::Once;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Clone)]
pub struct WsConfig {
    pub url: String,
    pub app_ping: Option<String>,
    pub pong: Option<String>,
    pub ping_interval: Duration,
    pub pong_timeout: Duration,
    pub stale_after: Duration,
    pub backoff_base: Duration,
    pub backoff_cap: Duration,
    pub healthy_after: Duration,
    pub max_connects_per_min: usize,
}

impl WsConfig {
    /// PopDEX: text "ping" every 20 s (the server drops idle sockets after 2 min).
    pub fn popdex(url: &str) -> Self {
        Self {
            url: url.to_string(),
            app_ping: Some("ping".into()),
            pong: Some("pong".into()),
            ping_interval: Duration::from_secs(20),
            pong_timeout: Duration::from_secs(10),
            stale_after: Duration::from_secs(30),
            backoff_base: Duration::from_secs(1),
            backoff_cap: Duration::from_secs(60),
            healthy_after: Duration::from_secs(60),
            max_connects_per_min: 6,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum WsEvent {
    Connected { conn_id: u64 },
    Disconnected { reason: String },
    Text { text: String, recv_ms: i64 },
}

#[derive(Debug, Clone)]
pub enum WsCommand {
    Send(String),
    Reconnect(String),
}

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Equal jitter: uniform in [ceil/2, ceil]. Never zero, never in lockstep.
pub fn backoff_delay(attempt: u32, base: Duration, cap: Duration) -> Duration {
    let ceil = (base.as_secs_f64() * 2f64.powi(attempt.min(20) as i32)).min(cap.as_secs_f64());
    Duration::from_secs_f64(ceil / 2.0 + rand::random::<f64>() * ceil / 2.0)
}

/// rustls needs one process-wide crypto provider.
pub fn init_tls() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Spawns the connection task. `on_connect` messages are sent after every (re)connect.
pub fn spawn(cfg: WsConfig, on_connect: Vec<String>, events: mpsc::Sender<WsEvent>) -> (mpsc::Sender<WsCommand>, JoinHandle<()>) {
    init_tls();
    let (tx, rx) = mpsc::channel(64);
    let handle = tokio::spawn(run(cfg, on_connect, events, rx));
    (tx, handle)
}

async fn run(cfg: WsConfig, on_connect: Vec<String>, events: mpsc::Sender<WsEvent>, mut commands: mpsc::Receiver<WsCommand>) {
    let mut attempt = 0u32;
    let mut conn_id = 0u64;
    let mut connects: VecDeque<Instant> = VecDeque::new();
    loop {
        // connection-rate limit (PopDEX: 30 new connections per minute per IP)
        let now = Instant::now();
        while connects.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60)) {
            connects.pop_front();
        }
        if connects.len() >= cfg.max_connects_per_min {
            let wait = Duration::from_secs(60).saturating_sub(now.duration_since(connects[0]));
            tokio::time::sleep(wait).await;
        }
        connects.push_back(Instant::now());
        let started = Instant::now();
        let reason = match connect_async(cfg.url.as_str()).await {
            Ok((ws, _)) => {
                conn_id += 1;
                if events.send(WsEvent::Connected { conn_id }).await.is_err() {
                    return;
                }
                let (mut write, mut read) = ws.split();
                let mut reason = None;
                for m in &on_connect {
                    if let Err(e) = write.send(Message::Text(m.clone().into())).await {
                        reason = Some(format!("subscribe failed: {e}"));
                        break;
                    }
                }
                match reason {
                    Some(r) => r,
                    None => match pump(&cfg, &mut write, &mut read, &events, &mut commands).await {
                        Pump::Stop => return,
                        Pump::Reconnect(r) => r,
                    },
                }
            }
            Err(e) => format!("connect failed: {e}"),
        };
        if events.send(WsEvent::Disconnected { reason }).await.is_err() {
            return;
        }
        if started.elapsed() >= cfg.healthy_after {
            attempt = 0;
        }
        let delay = backoff_delay(attempt, cfg.backoff_base, cfg.backoff_cap);
        attempt += 1;
        tokio::select! {
            () = tokio::time::sleep(delay) => {}
            cmd = commands.recv() => if cmd.is_none() { return },
        }
    }
}

enum Pump {
    Stop,
    Reconnect(String),
}

async fn pump<W, R>(cfg: &WsConfig, write: &mut W, read: &mut R, events: &mpsc::Sender<WsEvent>, commands: &mut mpsc::Receiver<WsCommand>) -> Pump
where
    W: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
    R: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let mut last_msg = Instant::now();
    let mut next_ping = Instant::now() + cfg.ping_interval;
    let mut awaiting_pong: Option<Instant> = None;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            msg = read.next() => match msg {
                Some(Ok(Message::Text(t))) => {
                    last_msg = Instant::now();
                    if cfg.pong.as_deref() == Some(t.as_str()) {
                        awaiting_pong = None;
                    } else if events.send(WsEvent::Text { text: t.to_string(), recv_ms: now_ms() }).await.is_err() {
                        return Pump::Stop;
                    }
                }
                Some(Ok(Message::Ping(p))) => {
                    last_msg = Instant::now();
                    if write.send(Message::Pong(p)).await.is_err() {
                        return Pump::Reconnect("pong send failed".into());
                    }
                }
                Some(Ok(Message::Close(f))) => return Pump::Reconnect(format!("closed by server: {f:?}")),
                Some(Ok(_)) => last_msg = Instant::now(),
                Some(Err(e)) => return Pump::Reconnect(format!("read error: {e}")),
                None => return Pump::Reconnect("stream ended".into()),
            },
            cmd = commands.recv() => match cmd {
                Some(WsCommand::Send(text)) => {
                    if let Err(e) = write.send(Message::Text(text.into())).await {
                        return Pump::Reconnect(format!("send failed: {e}"));
                    }
                }
                Some(WsCommand::Reconnect(r)) => return Pump::Reconnect(format!("forced: {r}")),
                None => return Pump::Stop,
            },
            _ = tick.tick() => {
                let now = Instant::now();
                if let Some(p) = &cfg.app_ping && now >= next_ping {
                    if write.send(Message::Text(p.clone().into())).await.is_err() {
                        return Pump::Reconnect("ping send failed".into());
                    }
                    awaiting_pong.get_or_insert(now);
                    next_ping = now + cfg.ping_interval;
                }
                if let Some(since) = awaiting_pong && now.duration_since(since) > cfg.pong_timeout {
                    return Pump::Reconnect(format!("no pong for {:.1}s", now.duration_since(since).as_secs_f64()));
                }
                if now.duration_since(last_msg) > cfg.stale_after {
                    return Pump::Reconnect(format!("no data for {:.1}s", now.duration_since(last_msg).as_secs_f64()));
                }
            }
        }
    }
}
