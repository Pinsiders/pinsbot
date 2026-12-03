//! The engine actor: one task owns every session, the paper venues and both transaction
//! schedulers (live: PopDEX's real per-IP budget; paper: the same limits, simulated).
//! Market data is shared: one feed per market fans out to every session. Store writes go
//! through a separate task so a slow database never delays a decision.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use alloy_primitives::Address;
use pinmaker_popdex::Network;
use pinmaker_popdex::calls::MarketRef;
use pinmaker_popdex::feeds::{AccountEvent, MAX_WALLETS_PER_IP, MarketEvent, spawn_account_feed};
use pinmaker_popdex::rest::RestClient;
use pinmaker_popdex::signer::GasParams;
use pinmaker_popdex::ws::now_ms;
use pinmaker_store::{AgentRole, AgentStatus, FillRecord, MasterKey, SessionMode, Store};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot};

use crate::config::EngineConfig;
use crate::keys::load_signer;
use crate::live::{Broadcaster, LiveCtx, LiveJob, SendOutcome, check_account, map_account, spawn_sender};
use crate::paper::{PaperConfig, PaperVenue};
use crate::refs::RefEvent;
use crate::scheduler::{Scheduler, SchedulerConfig, SchedulerStats};
use crate::session::{Action, SessionCore, SessionSnapshot, TradeInfo, VenueCheck};
use crate::types::{SessionConfig, SessionKind, VenueEvent};
use crate::{Error, Result};

pub const TICK_MS: u64 = 50;
pub const SNAPSHOT_MS: i64 = 250;
/// The account channel must be down this long before sessions treat the venue as gone.
pub const ACCOUNT_GRACE_MS: i64 = 5_000;
/// Trading and safety agents must stay valid at least this long into a session.
pub const MIN_AGENT_VALIDITY_MS: i64 = 3_600_000;

#[derive(Clone)]
pub struct LiveDeps {
    pub rest: RestClient,
    pub master: Arc<MasterKey>,
    pub broadcaster: Arc<dyn Broadcaster>,
    /// The network's send gate; live sessions are refused while it is locked.
    pub send_unlocked: bool,
    pub gas: GasParams,
    /// Subscribe PopDEX account channels for live wallets (off in tests).
    pub account_feed: bool,
}

pub struct EngineDeps {
    pub config: Arc<EngineConfig>,
    pub network: Network,
    pub store: Arc<dyn Store>,
    pub paper: PaperConfig,
    pub scheduler: SchedulerConfig,
    pub live: Option<LiveDeps>,
}

pub struct EngineInputs {
    pub market: mpsc::Receiver<MarketEvent>,
    pub refs: mpsc::Receiver<RefEvent>,
}

/// A trade the engine accepted (sized; the fill arrives from the venue).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TradeAck {
    pub session_id: i64,
    /// True when this trade opened the wallet's trades session.
    pub new_session: bool,
    pub info: TradeInfo,
}

/// What a close is doing. `all` means the trades session is stopping (cancel, close, verify).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CloseAck {
    pub session_id: i64,
    pub all: bool,
    /// (market, signed base quantity being closed)
    pub closing: Vec<(String, f64)>,
}

/// What the engine can be asked. `Trade` is a market order whose `cfg` opens the wallet's
/// trades session when it has none; `Close` closes one market (reduce-only), or everything
/// when `market` is None.
pub enum Command {
    Start { wallet: String, cfg: SessionConfig, reply: oneshot::Sender<Result<i64>> },
    Trade { wallet: String, cfg: SessionConfig, market: String, side: i8, usd: f64, leverage: u8, reply: oneshot::Sender<Result<TradeAck>> },
    Close { wallet: String, market: Option<String>, reply: oneshot::Sender<Result<CloseAck>> },
    Stop { wallet: String, reason: String, flatten: bool, reply: oneshot::Sender<Result<i64>> },
    StopAll { reason: String, reply: oneshot::Sender<usize> },
    Snapshot { wallet: String, reply: oneshot::Sender<Option<SessionSnapshot>> },
    Health { reply: oneshot::Sender<EngineHealth> },
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct FeedHealth {
    pub connected: bool,
    pub last_ms: Option<i64>,
    pub books: u64,
    pub trades: u64,
    pub resyncs: u64,
    pub mid: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct RefHealth {
    pub connected: bool,
    pub last_ms: Option<i64>,
    pub mid: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineHealth {
    pub network: String,
    pub heartbeat_ms: i64,
    pub send_unlocked: bool,
    pub live_enabled: bool,
    pub sessions: usize,
    pub live_sessions: usize,
    pub feeds: BTreeMap<String, FeedHealth>,
    pub refs: BTreeMap<String, RefHealth>,
    pub live_scheduler: SchedulerStats,
    pub paper_scheduler: SchedulerStats,
    pub live_ip_tx_available: i64,
    pub queued: usize,
}

#[derive(Clone)]
pub struct EngineHandle {
    cmd: mpsc::Sender<Command>,
    pub snapshots: broadcast::Sender<SessionSnapshot>,
    pub heartbeat: Arc<AtomicI64>,
}

impl EngineHandle {
    async fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> Command) -> Result<T> {
        let (tx, rx) = oneshot::channel();
        self.cmd.send(make(tx)).await.map_err(|_| Error::EngineGone)?;
        rx.await.map_err(|_| Error::EngineGone)
    }
    pub async fn start(&self, wallet: &str, cfg: SessionConfig) -> Result<i64> {
        self.ask(|reply| Command::Start { wallet: wallet.to_string(), cfg, reply }).await?
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn trade(&self, wallet: &str, cfg: SessionConfig, market: &str, side: i8, usd: f64, leverage: u8) -> Result<TradeAck> {
        self.ask(|reply| Command::Trade { wallet: wallet.to_string(), cfg, market: market.to_string(), side, usd, leverage, reply }).await?
    }
    pub async fn close(&self, wallet: &str, market: Option<&str>) -> Result<CloseAck> {
        self.ask(|reply| Command::Close { wallet: wallet.to_string(), market: market.map(str::to_string), reply }).await?
    }
    pub async fn stop(&self, wallet: &str, reason: &str, flatten: bool) -> Result<i64> {
        self.ask(|reply| Command::Stop { wallet: wallet.to_string(), reason: reason.to_string(), flatten, reply }).await?
    }
    pub async fn stop_all(&self, reason: &str) -> Result<usize> {
        self.ask(|reply| Command::StopAll { reason: reason.to_string(), reply }).await
    }
    pub async fn snapshot(&self, wallet: &str) -> Result<Option<SessionSnapshot>> {
        self.ask(|reply| Command::Snapshot { wallet: wallet.to_string(), reply }).await
    }
    pub async fn health(&self) -> Result<EngineHealth> {
        self.ask(|reply| Command::Health { reply }).await
    }
    pub fn heartbeat_ms(&self) -> i64 {
        self.heartbeat.load(Ordering::Relaxed)
    }
}

enum Persist {
    Fill(FillRecord),
    Markout { session: i64, exec_id: String, v: f64 },
    Audit { ts: i64, wallet: Option<String>, kind: String, detail: Value },
    State { id: i64, state: String },
    Finish { id: i64, ts: i64, state: String, reason: String, stats: Value },
}

enum Internal {
    Verified { session: i64, check: std::result::Result<VenueCheck, String> },
}

fn spawn_persister(store: Arc<dyn Store>) -> mpsc::UnboundedSender<Persist> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Persist>();
    tokio::spawn(async move {
        while let Some(p) = rx.recv().await {
            let r = match p {
                Persist::Fill(f) => store.insert_fill(&f).await.map(|_| ()),
                Persist::Markout { session, exec_id, v } => store.set_markout(session, &exec_id, v).await,
                Persist::Audit { ts, wallet, kind, detail } => store.audit(ts, wallet.as_deref(), &kind, &detail).await.map(|_| ()),
                Persist::State { id, state } => store.set_session_state(id, &state).await,
                Persist::Finish { id, ts, state, reason, stats } => store.finish_session(id, ts, &state, &reason, &stats).await,
            };
            if let Err(e) = r {
                tracing::error!("store write failed: {e}");
            }
        }
    });
    tx
}

struct Engine {
    deps: EngineDeps,
    sessions: BTreeMap<i64, SessionCore>,
    by_wallet: HashMap<String, i64>,
    venues: HashMap<i64, PaperVenue>,
    senders: HashMap<i64, mpsc::Sender<LiveJob>>,
    finished: HashMap<String, SessionSnapshot>,
    live_sched: Scheduler,
    paper_sched: Scheduler,
    feeds: BTreeMap<String, FeedHealth>,
    refs: BTreeMap<String, RefHealth>,
    last_book: HashMap<String, MarketEvent>,
    snapshots: broadcast::Sender<SessionSnapshot>,
    persist: mpsc::UnboundedSender<Persist>,
    internal: mpsc::Sender<Internal>,
    outcomes: mpsc::Sender<SendOutcome>,
    heartbeat: Arc<AtomicI64>,
    last_snapshot_ms: i64,
    verify_retry: HashMap<i64, i64>,
    account_wallets: Vec<Address>,
    account_change: Option<Option<mpsc::Receiver<AccountEvent>>>,
    account_down_since: Option<i64>,
    account_reported_down: bool,
}

impl Engine {
    fn audit(&self, ts: i64, wallet: Option<&str>, kind: &str, detail: Value) {
        let _ = self.persist.send(Persist::Audit { ts, wallet: wallet.map(str::to_string), kind: kind.to_string(), detail });
    }

    fn sched(&mut self, id: i64) -> &mut Scheduler {
        match self.sessions.get(&id).map(|s| s.mode) {
            Some(SessionMode::Live) => &mut self.live_sched,
            _ => &mut self.paper_sched,
        }
    }

    fn live_count(&self) -> usize {
        self.sessions.values().filter(|s| s.mode == SessionMode::Live).count()
    }

    // -- inputs ---------------------------------------------------------------------------

    fn on_market(&mut self, ev: MarketEvent) {
        let (market, is_book) = match &ev {
            MarketEvent::Book { market, recv_ms, best_bid, best_ask, .. } => {
                let f = self.feeds.entry(market.clone()).or_default();
                f.books += 1;
                f.last_ms = Some(*recv_ms);
                f.connected = true;
                f.mid = Some((best_bid + best_ask) / 2.0);
                (market.clone(), true)
            }
            MarketEvent::Trade { market, recv_ms, .. } => {
                let f = self.feeds.entry(market.clone()).or_default();
                f.trades += 1;
                f.last_ms = Some(*recv_ms);
                (market.clone(), false)
            }
            MarketEvent::Ticker { market, recv_ms, .. } => {
                // sessions count tickers as signs of life too; keep the two in step
                let f = self.feeds.entry(market.clone()).or_default();
                f.last_ms = Some(f.last_ms.map_or(*recv_ms, |t| t.max(*recv_ms)));
                (market.clone(), false)
            }
            MarketEvent::Status { market, connected, detail } => {
                tracing::info!("feed {market}: {} ({detail})", if *connected { "connected" } else { "disconnected" });
                self.feeds.entry(market.clone()).or_default().connected = *connected;
                (market.clone(), false)
            }
            MarketEvent::Resync { market, reason } => {
                tracing::info!("feed {market}: resync ({reason})");
                self.feeds.entry(market.clone()).or_default().resyncs += 1;
                (market.clone(), false)
            }
        };
        if is_book {
            self.last_book.insert(market.clone(), ev.clone());
        }
        let ids: Vec<i64> = self.sessions.iter().filter(|(_, s)| s.markets().contains(&market)).map(|(id, _)| *id).collect();
        for id in ids {
            if let Some(v) = self.venues.get_mut(&id) {
                v.on_market(&ev);
            }
            if let Some(s) = self.sessions.get_mut(&id) {
                s.on_market(&ev);
            }
        }
    }

    fn on_ref(&mut self, ev: RefEvent) {
        match &ev {
            RefEvent::Price { key, t_ms, mid } => {
                let r = self.refs.entry(key.clone()).or_default();
                r.connected = true;
                r.last_ms = Some(*t_ms);
                r.mid = Some(*mid);
                for s in self.sessions.values_mut() {
                    s.on_ref(key, *t_ms, *mid);
                }
            }
            RefEvent::Status { keys, connected, detail } => {
                tracing::info!("reference {}: {} ({detail})", keys.join(","), if *connected { "connected" } else { "disconnected" });
                for k in keys {
                    self.refs.entry(k.clone()).or_default().connected = *connected;
                    for s in self.sessions.values_mut() {
                        s.on_ref_status(k, *connected);
                    }
                }
            }
        }
    }

    fn on_account(&mut self, ev: AccountEvent, now: i64) {
        if let AccountEvent::Status { connected, .. } = &ev {
            if *connected {
                self.account_down_since = None;
                if self.account_reported_down {
                    self.account_reported_down = false;
                    self.venue_status_to_live(true, now);
                }
            } else if self.account_down_since.is_none() {
                self.account_down_since = Some(now);
            }
            return;
        }
        let by_wallet = &self.by_wallet;
        let mapped = map_account(&ev, |w| by_wallet.get(w).copied());
        for (sid, vev) in mapped {
            self.venue_event(sid, &vev, now);
        }
    }

    fn venue_status_to_live(&mut self, connected: bool, now: i64) {
        let ids: Vec<i64> = self.sessions.iter().filter(|(_, s)| s.mode == SessionMode::Live).map(|(id, _)| *id).collect();
        for id in ids {
            self.venue_event(id, &VenueEvent::Connected { connected }, now);
        }
    }

    fn venue_event(&mut self, id: i64, ev: &VenueEvent, now: i64) {
        let Some(s) = self.sessions.get_mut(&id) else { return };
        let acts = s.on_venue(ev);
        self.handle(id, acts, now);
    }

    fn on_outcome(&mut self, o: SendOutcome, now: i64) {
        let wallet = self.sessions.get(&o.session).map(|s| s.wallet.clone());
        let what = match &o.job {
            LiveJob::Tx(tx) => json!({"kind": tx.kind.as_str(), "market": tx.market, "places": tx.places.len(), "cancels": tx.cancels.len()}),
            LiveJob::Leverage { market, leverage } => json!({"kind": "leverage", "market": market, "leverage": leverage}),
        };
        match &o.result {
            Ok(r) => {
                if let Some(q) = r.write_quota {
                    self.live_sched.set_write_quota(o.session, q);
                }
                self.audit(now, wallet.as_deref(), "tx.sent", json!({"session": o.session, "tx": format!("{:#x}", r.tx_hash), "what": what}));
            }
            Err(e) => {
                if let Some(s) = o.retry_after_s {
                    self.live_sched.pause_until(now + (s * 1000.0) as i64);
                }
                if let (LiveJob::Tx(tx), Some(s)) = (&o.job, self.sessions.get_mut(&o.session)) {
                    s.on_send_failed(tx);
                }
                self.audit(now, wallet.as_deref(), "tx.failed", json!({"session": o.session, "error": e, "what": what}));
            }
        }
    }

    fn on_internal(&mut self, i: Internal, now: i64) {
        match i {
            Internal::Verified { session, check } => match check {
                Ok(c) => {
                    if let Some(s) = self.sessions.get_mut(&session) {
                        let acts = s.on_verify(now, &c);
                        self.handle(session, acts, now);
                    }
                }
                Err(e) => {
                    let wallet = self.sessions.get(&session).map(|s| s.wallet.clone());
                    self.audit(now, wallet.as_deref(), "verify.failed", json!({"session": session, "error": e}));
                    self.verify_retry.insert(session, now + 2_000);
                }
            },
        }
    }

    // -- commands -------------------------------------------------------------------------

    /// Feed state, reference state and the last book for each market, as a new session needs.
    fn replay_into(&self, core: &mut SessionCore, markets: &[String]) {
        for (k, r) in &self.refs {
            core.on_ref_status(k, r.connected);
        }
        for m in markets {
            if let Some(f) = self.feeds.get(m) {
                core.on_market(&MarketEvent::Status { market: m.clone(), connected: f.connected, detail: String::new() });
            }
            if let Some(b) = self.last_book.get(m) {
                core.on_market(b);
            }
            // the book may be older than the feed's latest message (a quiet top of book)
            if let Some(t) = self.feeds.get(m).and_then(|f| f.last_ms) {
                core.on_feed_heard(m, t);
            }
        }
    }

    async fn start(&mut self, wallet: String, cfg: SessionConfig) -> Result<i64> {
        let now = now_ms();
        cfg.validate(&self.deps.config)?;
        if self.by_wallet.contains_key(&wallet) {
            return Err(Error::Conflict("a session is already running for this wallet".into()));
        }
        let mut live_ctx = None;
        if cfg.mode == SessionMode::Live {
            let live = self.deps.live.clone().ok_or_else(|| Error::Locked("live trading is not enabled on this server".into()))?;
            if !live.send_unlocked {
                return Err(Error::Locked(format!("sending is locked on {} (owner go required)", self.deps.network.name())));
            }
            if self.live_count() >= MAX_WALLETS_PER_IP {
                return Err(Error::Capacity(format!("this server can follow at most {MAX_WALLETS_PER_IP} live accounts")));
            }
            let agents = self.deps.store.agents(&wallet).await?;
            let usable =
                |role: AgentRole| agents.iter().find(|a| a.role == role && a.status == AgentStatus::Active && a.expires_at_ms > now + MIN_AGENT_VALIDITY_MS);
            let trading = usable(AgentRole::Trading).ok_or_else(|| Error::Invalid("approve the trading agent first".into()))?;
            usable(AgentRole::Safety).ok_or_else(|| Error::Invalid("approve the safety agent first".into()))?;
            let signer = load_signer(&live.master, trading, self.deps.network)?;
            let refs: HashMap<String, MarketRef> = cfg.markets.iter().map(|m| (m.clone(), self.deps.config.markets[m].market_ref())).collect();
            live_ctx = Some((LiveCtx::new(0, signer, refs, live.gas), live.broadcaster.clone()));
        }
        let id = self.deps.store.create_session(&wallet, cfg.mode, &serde_json::to_value(&cfg).unwrap_or(Value::Null), now).await?;
        let mut core = SessionCore::new(id, &wallet, cfg.clone(), &self.deps.config, now);
        self.replay_into(&mut core, &cfg.markets);
        match live_ctx {
            None => {
                let mut v = PaperVenue::new(id, self.deps.paper);
                for m in &cfg.markets {
                    if let Some(b) = self.last_book.get(m) {
                        v.on_market(b);
                    }
                }
                self.venues.insert(id, v);
            }
            Some((mut ctx, b)) => {
                ctx.session = id;
                self.senders.insert(id, spawn_sender(ctx, b, self.outcomes.clone()));
            }
        }
        self.audit(now, Some(&wallet), "session.start", json!({"session": id, "config": cfg}));
        self.sessions.insert(id, core);
        self.by_wallet.insert(wallet.clone(), id);
        self.finished.remove(&wallet);
        if cfg.mode == SessionMode::Live {
            self.refresh_account_feed();
        }
        Ok(id)
    }

    #[allow(clippy::too_many_arguments)]
    async fn trade(&mut self, wallet: String, cfg: SessionConfig, market: String, side: i8, usd: f64, leverage: u8) -> Result<TradeAck> {
        let now = now_ms();
        let (id, new_session) = match self.by_wallet.get(&wallet) {
            Some(&id) => {
                if self.sessions.get(&id).is_some_and(|s| s.cfg.kind != SessionKind::Trades) {
                    return Err(Error::Conflict("a volume session is running".into()));
                }
                (id, false)
            }
            None => {
                if cfg.kind != SessionKind::Trades {
                    return Err(Error::Invalid("a trade needs a trades session".into()));
                }
                cfg.validate(&self.deps.config)?;
                // check the trade on a throwaway core first, so a refused trade opens nothing
                let mut probe = SessionCore::new(0, &wallet, cfg.clone(), &self.deps.config, now);
                self.replay_into(&mut probe, &cfg.markets);
                probe.trade(now, &market, side, usd, leverage).map_err(Error::Invalid)?;
                (self.start(wallet.clone(), cfg).await?, true)
            }
        };
        let Some(core) = self.sessions.get_mut(&id) else { return Err(Error::NotFound("no session".into())) };
        match core.trade(now, &market, side, usd, leverage) {
            Ok((acts, info)) => {
                self.handle(id, acts, now);
                Ok(TradeAck { session_id: id, new_session, info })
            }
            Err(e) => {
                if new_session {
                    // nothing was traded: end the empty session at once
                    let acts = core.request_stop(now, "trade refused", false);
                    self.handle(id, acts, now);
                }
                Err(Error::Invalid(e))
            }
        }
    }

    fn close(&mut self, wallet: &str, market: Option<String>, now: i64) -> Result<CloseAck> {
        let id = *self.by_wallet.get(wallet).ok_or_else(|| Error::NotFound("no open trades".into()))?;
        let core = self.sessions.get_mut(&id).ok_or_else(|| Error::NotFound("no open trades".into()))?;
        if core.cfg.kind != SessionKind::Trades {
            return Err(Error::Conflict("a volume session is running".into()));
        }
        let open = core.open_positions();
        let all = market.as_ref().is_none_or(|m| open.iter().all(|(x, _)| x == m)) && (market.is_none() || !open.is_empty());
        if all {
            let acts = core.request_stop(now, "positions closed", true);
            self.handle(id, acts, now);
            return Ok(CloseAck { session_id: id, all: true, closing: open });
        }
        let m = market.expect("checked");
        let (acts, q) = core.close_market(now, &m).map_err(Error::Invalid)?;
        self.handle(id, acts, now);
        Ok(CloseAck { session_id: id, all: false, closing: vec![(m, q)] })
    }

    fn stop(&mut self, wallet: &str, reason: &str, flatten: bool, now: i64) -> Result<i64> {
        let id = *self.by_wallet.get(wallet).ok_or_else(|| Error::NotFound("no running session".into()))?;
        let acts = self.sessions.get_mut(&id).map(|s| s.request_stop(now, reason, flatten)).unwrap_or_default();
        self.audit(now, Some(wallet), "session.stop_requested", json!({"session": id, "reason": reason, "flatten": flatten}));
        self.handle(id, acts, now);
        Ok(id)
    }

    async fn on_command(&mut self, cmd: Command) {
        let now = now_ms();
        match cmd {
            Command::Start { wallet, cfg, reply } => {
                let r = self.start(wallet, cfg).await;
                let _ = reply.send(r);
            }
            Command::Trade { wallet, cfg, market, side, usd, leverage, reply } => {
                let r = self.trade(wallet, cfg, market, side, usd, leverage).await;
                let _ = reply.send(r);
            }
            Command::Close { wallet, market, reply } => {
                let _ = reply.send(self.close(&wallet, market, now));
            }
            Command::Stop { wallet, reason, flatten, reply } => {
                let _ = reply.send(self.stop(&wallet, &reason, flatten, now));
            }
            Command::StopAll { reason, reply } => {
                let wallets: Vec<String> = self.by_wallet.keys().cloned().collect();
                let n = wallets.iter().filter(|w| self.stop(w, &reason, true, now).is_ok()).count();
                let _ = reply.send(n);
            }
            Command::Snapshot { wallet, reply } => {
                let snap = match self.by_wallet.get(&wallet).and_then(|id| self.sessions.get(id)) {
                    Some(s) => Some(s.snapshot(now)),
                    None => self.finished.get(&wallet).cloned(),
                };
                let _ = reply.send(snap);
            }
            Command::Health { reply } => {
                let _ = reply.send(self.health(now));
            }
        }
    }

    fn health(&mut self, now: i64) -> EngineHealth {
        EngineHealth {
            network: self.deps.network.name().to_string(),
            heartbeat_ms: self.heartbeat.load(Ordering::Relaxed),
            send_unlocked: self.deps.live.as_ref().is_some_and(|l| l.send_unlocked),
            live_enabled: self.deps.live.is_some(),
            sessions: self.sessions.len(),
            live_sessions: self.live_count(),
            feeds: self.feeds.clone(),
            refs: self.refs.clone(),
            live_scheduler: self.live_sched.stats.clone(),
            paper_scheduler: self.paper_sched.stats.clone(),
            live_ip_tx_available: self.live_sched.ip_available(now),
            queued: self.live_sched.total_queued() + self.paper_sched.total_queued(),
        }
    }

    // -- actions --------------------------------------------------------------------------

    fn handle(&mut self, id: i64, acts: Vec<Action>, now: i64) {
        let mut work: VecDeque<Action> = acts.into();
        while let Some(a) = work.pop_front() {
            match a {
                Action::Tx(tx) => self.sched(id).enqueue(id, now, tx),
                Action::SetLeverage { market, leverage } => {
                    if let Some(s) = self.senders.get(&id) {
                        let _ = s.try_send(LiveJob::Leverage { market, leverage });
                    }
                }
                Action::Fill(f) => {
                    let _ = self.persist.send(Persist::Fill(f));
                }
                Action::Markout { exec_id, markout_usd } => {
                    let _ = self.persist.send(Persist::Markout { session: id, exec_id, v: markout_usd });
                }
                Action::Verify => {
                    if let Some(v) = self.venues.get(&id) {
                        let check = v.check();
                        if let Some(s) = self.sessions.get_mut(&id) {
                            work.extend(s.on_verify(now, &check));
                        }
                    } else {
                        self.spawn_live_verify(id);
                    }
                }
                Action::State { state, .. } => {
                    let _ = self.persist.send(Persist::State { id, state: state.as_str().to_string() });
                }
                Action::Audit { kind, detail } => {
                    let wallet = self.sessions.get(&id).map(|s| s.wallet.clone());
                    self.audit(now, wallet.as_deref(), kind, detail);
                }
            }
        }
    }

    fn spawn_live_verify(&self, id: i64) {
        let (Some(live), Some(s)) = (self.deps.live.clone(), self.sessions.get(&id)) else { return };
        let Ok(wallet) = s.wallet.parse::<Address>() else { return };
        let internal = self.internal.clone();
        tokio::spawn(async move {
            let check = check_account(&live.rest, wallet).await;
            let _ = internal.send(Internal::Verified { session: id, check }).await;
        });
    }

    fn dispatch(&mut self, q: crate::scheduler::Queued, now: i64) {
        if let Some(v) = self.venues.get_mut(&q.session) {
            v.submit(now, &q.tx);
            return;
        }
        let failed = match self.senders.get(&q.session) {
            Some(s) => s.try_send(LiveJob::Tx(q.tx.clone())).is_err(),
            None => true,
        };
        if failed && let Some(s) = self.sessions.get_mut(&q.session) {
            s.on_send_failed(&q.tx);
        }
    }

    fn refresh_account_feed(&mut self) {
        let mut wallets: Vec<Address> = self.sessions.values().filter(|s| s.mode == SessionMode::Live).filter_map(|s| s.wallet.parse().ok()).collect();
        wallets.sort();
        if wallets == self.account_wallets {
            return;
        }
        self.account_wallets.clone_from(&wallets);
        if !self.deps.live.as_ref().is_some_and(|l| l.account_feed) {
            return;
        }
        self.account_change = Some(if wallets.is_empty() { None } else { spawn_account_feed(self.deps.network, &wallets).ok() });
    }

    fn tick(&mut self, now: i64) {
        self.heartbeat.store(now, Ordering::Relaxed);
        if let Some(since) = self.account_down_since
            && !self.account_reported_down
            && now - since >= ACCOUNT_GRACE_MS
        {
            self.account_reported_down = true;
            self.venue_status_to_live(false, now);
        }
        // paper venue events that are due
        let ids: Vec<i64> = self.venues.keys().copied().collect();
        for id in ids {
            let evs = self.venues.get_mut(&id).map(|v| v.poll(now)).unwrap_or_default();
            for ev in evs {
                self.venue_event(id, &ev, now);
            }
        }
        // retry venue checks that failed
        let due: Vec<i64> = self.verify_retry.iter().filter(|(_, t)| **t <= now).map(|(id, _)| *id).collect();
        for id in due {
            self.verify_retry.remove(&id);
            self.spawn_live_verify(id);
        }
        // decisions
        let ids: Vec<i64> = self.sessions.keys().copied().collect();
        for id in ids {
            let can_send = !self.sched(id).backed_up(id);
            let acts = self.sessions.get_mut(&id).map(|s| s.tick(now, can_send)).unwrap_or_default();
            self.handle(id, acts, now);
        }
        // sends, cancels and risk first
        while let Some(q) = self.live_sched.next(now) {
            self.dispatch(q, now);
        }
        while let Some(q) = self.paper_sched.next(now) {
            self.dispatch(q, now);
        }
        let dropped: Vec<(i64, Vec<u64>)> = self.live_sched.take_dropped().into_iter().chain(self.paper_sched.take_dropped()).collect();
        for (id, oids) in dropped {
            if let Some(s) = self.sessions.get_mut(&id) {
                s.on_dropped(&oids);
            }
        }
        if now - self.last_snapshot_ms >= SNAPSHOT_MS {
            self.last_snapshot_ms = now;
            for s in self.sessions.values() {
                let _ = self.snapshots.send(s.snapshot(now));
            }
        }
        self.reap(now);
    }

    fn reap(&mut self, now: i64) {
        let done: Vec<i64> = self.sessions.iter().filter(|(_, s)| s.state.is_final()).map(|(id, _)| *id).collect();
        let mut live_changed = false;
        for id in done {
            let Some(s) = self.sessions.remove(&id) else { continue };
            let snap = s.snapshot(now);
            let _ = self.snapshots.send(snap.clone());
            let _ = self.persist.send(Persist::Finish { id, ts: now, state: s.state.as_str().to_string(), reason: snap.reason.clone(), stats: s.summary(now) });
            self.audit(
                now,
                Some(&s.wallet),
                "session.finished",
                json!({"session": id, "state": s.state.as_str(), "volume_usd": snap.totals.volume_usd, "flat_verified": snap.flat_verified}),
            );
            let leftovers = if s.mode == SessionMode::Live { self.live_sched.remove(id) } else { self.paper_sched.remove(id) };
            if !leftovers.is_empty() {
                tracing::warn!("session {id} finished with {} unsent transactions", leftovers.len());
            }
            live_changed |= s.mode == SessionMode::Live;
            self.venues.remove(&id);
            self.senders.remove(&id);
            self.verify_retry.remove(&id);
            self.by_wallet.remove(&s.wallet);
            self.finished.insert(s.wallet.clone(), snap);
        }
        if live_changed {
            self.refresh_account_feed();
        }
    }
}

async fn recv_opt<T>(rx: &mut Option<mpsc::Receiver<T>>) -> Option<T> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

/// Sessions left running by a previous process cannot be resumed safely: paper ones are
/// closed, live ones are flagged for attention (the watchdog has already cancelled orders).
async fn close_orphans(store: &dyn Store, now: i64) {
    for s in store.running_sessions().await.unwrap_or_default() {
        let (state, reason) = match s.mode {
            SessionMode::Paper => ("stopped", "engine restarted"),
            SessionMode::Live => ("needs_attention", "engine restarted while live: check the account for positions"),
        };
        let _ = store.finish_session(s.id, now, state, reason, &json!({})).await;
        let _ = store.audit(now, Some(&s.wallet), "session.orphaned", &json!({"session": s.id, "mode": s.mode.as_str(), "state": state})).await;
    }
}

pub async fn spawn_engine(deps: EngineDeps, inputs: EngineInputs) -> EngineHandle {
    let now = now_ms();
    close_orphans(deps.store.as_ref(), now).await;
    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Command>(256);
    let (snap_tx, _) = broadcast::channel(1024);
    let (internal_tx, mut internal_rx) = mpsc::channel(256);
    let (outcome_tx, mut outcome_rx) = mpsc::channel(1024);
    let heartbeat = Arc::new(AtomicI64::new(now));
    let persist = spawn_persister(deps.store.clone());
    let _ = persist.send(Persist::Audit {
        ts: now,
        wallet: None,
        kind: "engine.start".into(),
        detail: json!({"network": deps.network.name(), "live_enabled": deps.live.is_some(), "send_unlocked": deps.live.as_ref().is_some_and(|l| l.send_unlocked)}),
    });
    let sched_cfg = deps.scheduler;
    let mut eng = Engine {
        deps,
        sessions: BTreeMap::new(),
        by_wallet: HashMap::new(),
        venues: HashMap::new(),
        senders: HashMap::new(),
        finished: HashMap::new(),
        live_sched: Scheduler::new(sched_cfg),
        paper_sched: Scheduler::new(sched_cfg),
        feeds: BTreeMap::new(),
        refs: BTreeMap::new(),
        last_book: HashMap::new(),
        snapshots: snap_tx.clone(),
        persist,
        internal: internal_tx,
        outcomes: outcome_tx,
        heartbeat: heartbeat.clone(),
        last_snapshot_ms: 0,
        verify_retry: HashMap::new(),
        account_wallets: vec![],
        account_change: None,
        account_down_since: None,
        account_reported_down: false,
    };
    let EngineInputs { mut market, mut refs } = inputs;
    tokio::spawn(async move {
        let mut account_rx: Option<mpsc::Receiver<AccountEvent>> = None;
        let mut tick = tokio::time::interval(Duration::from_millis(TICK_MS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                Some(ev) = market.recv() => eng.on_market(ev),
                Some(ev) = refs.recv() => eng.on_ref(ev),
                Some(ev) = recv_opt(&mut account_rx) => eng.on_account(ev, now_ms()),
                Some(o) = outcome_rx.recv() => eng.on_outcome(o, now_ms()),
                Some(i) = internal_rx.recv() => eng.on_internal(i, now_ms()),
                cmd = cmd_rx.recv() => match cmd {
                    Some(c) => eng.on_command(c).await,
                    None => break,
                },
                _ = tick.tick() => eng.tick(now_ms()),
            }
            if let Some(change) = eng.account_change.take() {
                account_rx = change;
            }
        }
    });
    EngineHandle { cmd: cmd_tx, snapshots: snap_tx, heartbeat }
}
