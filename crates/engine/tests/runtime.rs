//! The engine actor end to end on synthetic market data: a paper session quotes, fills,
//! stops flat and verified, and leaves a valid audit chain; live sessions are refused
//! unless the send gate is open and both agents are approved.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::{B256, Bytes};
use async_trait::async_trait;
use pinmaker_engine::keys::generate_agent;
use pinmaker_engine::live::Broadcaster;
use pinmaker_engine::paper::PaperConfig;
use pinmaker_engine::refs::RefEvent;
use pinmaker_engine::scheduler::SchedulerConfig;
use pinmaker_engine::{EngineConfig, EngineDeps, EngineHandle, EngineInputs, Error, LiveDeps, SessionConfig, SessionMode, SessionState, spawn_engine};
use pinmaker_popdex::Network;
use pinmaker_popdex::feeds::MarketEvent;
use pinmaker_popdex::rest::{RestClient, shared_budget};
use pinmaker_popdex::rpc::SendResult;
use pinmaker_popdex::signer::GasParams;
use pinmaker_popdex::ws::now_ms;
use pinmaker_store::{AgentRole, AgentStatus, MasterKey, MemStore, Store, verify_audit_chain};
use tokio::sync::mpsc;

const W: &str = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8";

fn cfg() -> Arc<EngineConfig> {
    Arc::new(EngineConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap())
}

fn plan(mode: SessionMode) -> SessionConfig {
    SessionConfig {
        markets: vec!["BTCUSDT".into()],
        margin_usd: 1_000.0,
        leverage: 3,
        order_usd: 25.0,
        daily_loss_limit_pct: 5.0,
        mode,
        target_volume_usd: None,
        origin: Default::default(),
        kind: Default::default(),
    }
}

fn book(bid: f64, ask: f64) -> MarketEvent {
    MarketEvent::Book { market: "BTCUSDT".into(), recv_ms: now_ms(), block_ts_ms: None, block: None, best_bid: bid, bid_sz: 0.5, best_ask: ask, ask_sz: 0.5 }
}

struct Recorder(Mutex<Vec<Bytes>>);

#[async_trait]
impl Broadcaster for Recorder {
    async fn broadcast(&self, raw: &Bytes) -> Result<SendResult, pinmaker_popdex::Error> {
        self.0.lock().unwrap().push(raw.clone());
        Ok(SendResult { tx_hash: B256::repeat_byte(1), write_quota: Some(9_000), cancel_quota: None })
    }
}

async fn engine(store: Arc<dyn Store>, live: Option<LiveDeps>) -> (EngineHandle, mpsc::Sender<MarketEvent>, mpsc::Sender<RefEvent>) {
    let (mtx, mrx) = mpsc::channel(1024);
    let (rtx, rrx) = mpsc::channel(1024);
    let deps = EngineDeps {
        config: cfg(),
        network: Network::Testnet,
        store,
        paper: PaperConfig { order_latency_ms: 50, event_latency_ms: 50, ..Default::default() },
        scheduler: SchedulerConfig::default(),
        live,
    };
    (spawn_engine(deps, EngineInputs { market: mrx, refs: rrx }).await, mtx, rtx)
}

async fn wait_for(h: &EngineHandle, what: impl Fn(&pinmaker_engine::SessionSnapshot) -> bool) -> pinmaker_engine::SessionSnapshot {
    for _ in 0..100 {
        if let Some(s) = h.snapshot(W).await.unwrap()
            && what(&s)
        {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("condition not reached: {}", serde_json::to_string(&h.snapshot(W).await.unwrap()).unwrap());
}

#[tokio::test]
async fn paper_session_end_to_end() {
    let store: Arc<dyn Store> = Arc::new(MemStore::new());
    store.upsert_user(W, now_ms()).await.unwrap();
    let (h, market, _refs) = engine(store.clone(), None).await;
    market.send(book(61_000.0, 61_002.0)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let id = h.start(W, plan(SessionMode::Paper)).await.unwrap();
    assert!(matches!(h.start(W, plan(SessionMode::Paper)).await, Err(Error::Conflict(_))), "one session per wallet");
    let snap = wait_for(&h, |s| s.markets[0].bid.is_some() && s.markets[0].ask.is_some()).await;
    assert_eq!((snap.id, snap.state, snap.markets[0].status.as_str()), (id, SessionState::Quoting, "quoting"));
    let bid = snap.markets[0].bid.unwrap().0;
    // the quote is visible as soon as it is sent; give it time to reach the (paper) venue
    tokio::time::sleep(Duration::from_millis(300)).await;

    // a sell trades through our bid
    market
        .send(MarketEvent::Trade { market: "BTCUSDT".into(), recv_ms: now_ms(), block_ts_ms: None, exec_id: 1, px: bid - 3.0, sz: 1.0, side: -1 })
        .await
        .unwrap();
    let snap = wait_for(&h, |s| s.totals.fills == 1).await;
    assert!(snap.markets[0].position > 0.0);
    // keep the book alive so the feed-silence check stays quiet
    market.send(book(61_000.0, 61_002.0)).await.unwrap();

    h.stop(W, "user stop", true).await.unwrap();
    let snap = wait_for(&h, |s| s.state.is_final()).await;
    assert_eq!(snap.state, SessionState::Stopped, "{}", snap.reason);
    assert!(snap.flat_verified && snap.markets[0].position.abs() < 1e-12);
    assert_eq!(snap.totals.fills, 2, "maker fill plus the taker exit");
    assert!(matches!(h.stop(W, "again", true).await, Err(Error::NotFound(_))));

    // persisted: the finished session, both fills, and an intact audit chain
    tokio::time::sleep(Duration::from_millis(100)).await;
    let rec = store.session(id).await.unwrap();
    assert_eq!((rec.state.as_str(), rec.stop_reason.as_deref()), ("stopped", Some("user stop")));
    assert!(rec.stats.unwrap()["flat_verified"].as_bool().unwrap());
    assert_eq!(store.fills(W, 0, 10).await.unwrap().len(), 2);
    let audit = store.audit_all().await.unwrap();
    assert_eq!(verify_audit_chain(&audit), Ok(audit.len()));
    let kinds: Vec<&str> = audit.iter().map(|e| e.kind.as_str()).collect();
    for k in ["engine.start", "session.start", "session.stop_requested", "session.verified", "session.finished"] {
        assert!(kinds.contains(&k), "missing {k} in {kinds:?}");
    }

    let health = h.health().await.unwrap();
    assert!(health.feeds["BTCUSDT"].books >= 2 && health.sessions == 0 && !health.send_unlocked);
    assert!(h.heartbeat_ms() > now_ms() - 1_000, "heartbeat is current");
}

#[tokio::test]
async fn live_sessions_need_the_gate_and_both_agents() {
    let store: Arc<dyn Store> = Arc::new(MemStore::new());
    store.upsert_user(W, now_ms()).await.unwrap();
    let master = Arc::new(MasterKey::from_hex(&"33".repeat(32)).unwrap());
    let rec = Arc::new(Recorder(Mutex::new(vec![])));
    let live = |unlocked: bool| LiveDeps {
        rest: RestClient::new(Network::Testnet, shared_budget(700)).unwrap(),
        master: master.clone(),
        broadcaster: rec.clone(),
        send_unlocked: unlocked,
        gas: GasParams { gas_price: 0, gas_limit: 50_000_000 },
        account_feed: false,
    };

    // no live deps at all, then a locked gate
    let (h, market, _r) = engine(store.clone(), None).await;
    assert!(matches!(h.start(W, plan(SessionMode::Live)).await, Err(Error::Locked(_))));
    drop((h, market));
    let (h, market, _r) = engine(store.clone(), Some(live(false))).await;
    let err = h.start(W, plan(SessionMode::Live)).await.unwrap_err();
    assert!(matches!(&err, Error::Locked(m) if m.contains("sending is locked")), "{err}");
    drop((h, market));

    // gate open (with a recording broadcaster in place of PopDEX): agents required
    let (h, market, _r) = engine(store.clone(), Some(live(true))).await;
    assert!(matches!(h.start(W, plan(SessionMode::Live)).await, Err(Error::Invalid(m)) if m.contains("trading agent")));
    let far = now_ms() + 30 * 86_400_000;
    let t = generate_agent(&master, W, AgentRole::Trading, far, now_ms()).unwrap();
    let s = generate_agent(&master, W, AgentRole::Safety, far, now_ms()).unwrap();
    store.insert_agent(&t).await.unwrap();
    store.insert_agent(&s).await.unwrap();
    assert!(matches!(h.start(W, plan(SessionMode::Live)).await, Err(Error::Invalid(m)) if m.contains("trading agent")), "pending is not approved");
    store.set_agent_status(&t.address, AgentStatus::Active, None, now_ms()).await.unwrap();
    assert!(matches!(h.start(W, plan(SessionMode::Live)).await, Err(Error::Invalid(m)) if m.contains("safety agent")));
    store.set_agent_status(&s.address, AgentStatus::Active, None, now_ms()).await.unwrap();

    market.send(book(61_000.0, 61_002.0)).await.unwrap();
    h.start(W, plan(SessionMode::Live)).await.unwrap();
    // leverage, then a batch place, each signed by the trading agent
    for _ in 0..40 {
        if rec.0.lock().unwrap().len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(rec.0.lock().unwrap().len() >= 2, "sent {}", rec.0.lock().unwrap().len());
    let audit = store.audit_all().await.unwrap();
    assert!(audit.iter().any(|e| e.kind == "tx.sent"), "every live transaction is audited");
}

fn trades_plan() -> SessionConfig {
    SessionConfig { kind: pinmaker_engine::types::SessionKind::Trades, origin: pinmaker_engine::types::Origin::X, ..plan(SessionMode::Paper) }
}

#[tokio::test]
async fn paper_trades_open_and_close_without_quoting() {
    let store: Arc<dyn Store> = Arc::new(MemStore::new());
    store.upsert_user(W, now_ms()).await.unwrap();
    let (h, market, _refs) = engine(store.clone(), None).await;
    market.send(book(61_000.0, 61_002.0)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    // a refused first trade opens no session at all
    assert!(matches!(h.trade(W, trades_plan(), "BTCUSDT", 1, 5.0, 3).await, Err(Error::Invalid(m)) if m.contains("smallest order")));
    assert!(h.snapshot(W).await.unwrap().is_none());
    assert!(store.sessions(W, 10).await.unwrap().is_empty(), "nothing persisted for a refused trade");

    let ack = h.trade(W, trades_plan(), "BTCUSDT", 1, 100.0, 3).await.unwrap();
    assert!(ack.new_session);
    assert!((ack.info.qty - 0.0016).abs() < 1e-12 && ack.info.notional <= 100.0, "{:?}", ack.info);
    let snap = wait_for(&h, |s| s.totals.fills == 1).await;
    assert_eq!(snap.markets[0].status, "manual");
    assert!((snap.markets[0].position - 0.0016).abs() < 1e-12, "bought at the touch");
    assert!(snap.markets[0].bid.is_none() && snap.markets[0].ask.is_none(), "a trades session never quotes");
    market.send(book(61_000.0, 61_002.0)).await.unwrap();

    // one session per wallet, either way round; exposure is capped at margin x leverage
    assert!(matches!(h.start(W, plan(SessionMode::Paper)).await, Err(Error::Conflict(_))));
    let again = h.trade(W, trades_plan(), "BTCUSDT", -1, 50.0, 3).await.unwrap();
    assert!(!again.new_session && again.session_id == ack.session_id);
    assert!(matches!(h.trade(W, trades_plan(), "BTCUSDT", 1, 4_000.0, 3).await, Err(Error::Invalid(m)) if m.contains("margin x leverage")));
    assert!(matches!(h.trade(W, trades_plan(), "ETHUSDT", 1, 100.0, 3).await, Err(Error::Invalid(m)) if m.contains("not in the trades session")));
    let snap = wait_for(&h, |s| s.totals.fills == 2).await;
    assert!((snap.markets[0].position - 0.0008).abs() < 1e-12, "the short trade reduced the long");

    // closing the only open market ends the session flat and verified
    let close = h.close(W, Some("BTCUSDT")).await.unwrap();
    assert!(close.all && close.closing.len() == 1);
    let snap = wait_for(&h, |s| s.state.is_final()).await;
    assert_eq!((snap.state, snap.reason.as_str()), (SessionState::Stopped, "positions closed"));
    assert!(snap.flat_verified && snap.markets[0].position.abs() < 1e-12);
    assert_eq!(snap.totals.fills, 3);
    assert!(matches!(h.close(W, None).await, Err(Error::NotFound(_))));

    tokio::time::sleep(Duration::from_millis(100)).await;
    let audit = store.audit_all().await.unwrap();
    assert_eq!(verify_audit_chain(&audit), Ok(audit.len()));
    let kinds: Vec<&str> = audit.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds.iter().filter(|k| **k == "trade.open").count(), 2, "{kinds:?}");
}

#[tokio::test]
async fn a_trade_is_refused_while_a_volume_session_runs() {
    let store: Arc<dyn Store> = Arc::new(MemStore::new());
    store.upsert_user(W, now_ms()).await.unwrap();
    let (h, market, _refs) = engine(store.clone(), None).await;
    market.send(book(61_000.0, 61_002.0)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    h.start(W, plan(SessionMode::Paper)).await.unwrap();
    assert!(matches!(h.trade(W, trades_plan(), "BTCUSDT", 1, 100.0, 3).await, Err(Error::Conflict(_))));
    assert!(matches!(h.close(W, None).await, Err(Error::Conflict(_))));
    h.stop(W, "user stop", true).await.unwrap();
}

#[tokio::test]
async fn a_quiet_book_with_a_live_feed_still_takes_a_first_trade() {
    let store: Arc<dyn Store> = Arc::new(MemStore::new());
    store.upsert_user(W, now_ms()).await.unwrap();
    let (h, market, _refs) = engine(store.clone(), None).await;
    // the top of book last changed 5 s ago; the feed itself spoke just now
    let mut old = book(61_000.0, 61_002.0);
    if let MarketEvent::Book { recv_ms, .. } = &mut old {
        *recv_ms -= 5_000;
    }
    market.send(old).await.unwrap();
    market
        .send(MarketEvent::Ticker { market: "BTCUSDT".into(), recv_ms: now_ms(), mark: Some(61_001.0), index: Some(61_001.0), funding_rate: None })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let ack = h.trade(W, trades_plan(), "BTCUSDT", 1, 100.0, 3).await.unwrap();
    assert!(ack.new_session && ack.info.qty > 0.0);
    h.close(W, None).await.unwrap();
}
