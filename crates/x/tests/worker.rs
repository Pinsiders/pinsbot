//! The X loop end to end on a real engine (paper, synthetic market data), the in-memory
//! store, the simulator and a recording replier: link, start a volume session by post, let it
//! stop itself at its target, then ask for the report and the stats (image replies), with
//! mute, caps, dedup, own posts and the rate limit along the way.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use pinmaker_engine::paper::PaperConfig;
use pinmaker_engine::refs::RefEvent;
use pinmaker_engine::scheduler::SchedulerConfig;
use pinmaker_engine::{EngineConfig, EngineDeps, EngineHandle, EngineInputs, spawn_engine};
use pinmaker_popdex::Network;
use pinmaker_popdex::feeds::MarketEvent;
use pinmaker_popdex::ws::now_ms;
use pinmaker_store::{MemStore, Store, XSettings};
use pinmaker_x::{Executor, ExecutorConfig, LogDm, LogReplier, Mention, Notifier, ReplySink, SimSource, Worker};
use tokio::sync::mpsc;

const W: &str = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8";
const BOT_ID: &str = "999";
const ALICE: &str = "111";
const BOB: &str = "222";

struct Rig {
    worker: Worker,
    tx: mpsc::Sender<Mention>,
    replies: Arc<LogReplier>,
    store: Arc<dyn Store>,
    engine: EngineHandle,
    market: mpsc::Sender<MarketEvent>,
    seq: u64,
}

/// Logs like `LogReplier` but answers with a post id, as X does, so the spend guard counts it.
struct Posting(Arc<LogReplier>);

#[async_trait::async_trait]
impl ReplySink for Posting {
    async fn reply(&self, to_tweet: &str, reply: &pinmaker_x::Reply) -> Result<Option<String>, String> {
        self.0.reply(to_tweet, reply).await?;
        Ok(Some(format!("r{to_tweet}")))
    }
}

#[derive(Clone, Copy)]
struct Opts {
    per_user_per_hour: usize,
    dry_run: bool,
    max_age_ms: i64,
    cap_usd: f64,
    posting: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self { per_user_per_hour: 100, dry_run: false, max_age_ms: 0, cap_usd: f64::INFINITY, posting: false }
    }
}

async fn rig(per_user_per_hour: usize) -> Rig {
    rig_with(Opts { per_user_per_hour, ..Opts::default() }).await
}

async fn rig_with(o: Opts) -> Rig {
    let per_user_per_hour = o.per_user_per_hour;
    let config = Arc::new(EngineConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap());
    let store: Arc<dyn Store> = Arc::new(MemStore::new());
    store.upsert_user(W, now_ms()).await.unwrap();
    let (mtx, mrx) = mpsc::channel(4096);
    let (rtx, rrx) = mpsc::channel::<RefEvent>(16);
    std::mem::forget(rtx);
    let deps = EngineDeps {
        config: config.clone(),
        network: Network::Testnet,
        store: store.clone(),
        paper: PaperConfig { order_latency_ms: 20, event_latency_ms: 20, ..Default::default() },
        scheduler: SchedulerConfig { user_tx_per_min: 600, ip_tx_per_min: 600, ..Default::default() },
        live: None,
    };
    let engine = spawn_engine(deps, EngineInputs { market: mrx, refs: rrx }).await;
    let executor = Arc::new(Executor {
        engine: engine.clone(),
        store: store.clone(),
        engine_config: config,
        rpc: None,
        cfg: ExecutorConfig {
            bot_handle: "pinmaker".into(),
            per_user_per_hour,
            cashback_rate: 0.24,
            usd_per_ticket: 30_000.0,
            dry_run: o.dry_run,
            max_age_ms: o.max_age_ms,
        },
    });
    let (tx, source) = SimSource::new();
    let replies = Arc::new(LogReplier::default());
    let sink: Arc<dyn ReplySink> = if o.posting { Arc::new(Posting(replies.clone())) } else { replies.clone() };
    let worker = Worker {
        executor,
        source: Box::new(source),
        sink,
        bot_user_id: BOT_ID.into(),
        poll: Duration::from_millis(50),
        spend: Arc::new(std::sync::Mutex::new(pinmaker_x::Spend::capped(o.cap_usd))),
        cards: Some(Arc::new(pinmaker_x::CardCache::default())),
    };
    Rig { worker, tx, replies, store, engine, market: mtx, seq: 1_900_000_000_000_000_000 }
}

impl Rig {
    /// Posts as `author` and runs one worker step; returns the reply, if any.
    async fn post(&mut self, author: &str, text: &str) -> Option<pinmaker_x::Reply> {
        self.seq += 1;
        let id = self.seq.to_string();
        self.post_with_id(author, text, &id).await
    }

    async fn post_with_id(&mut self, author: &str, text: &str, id: &str) -> Option<pinmaker_x::Reply> {
        self.send(Mention {
            tweet_id: id.into(),
            author_id: author.into(),
            author_handle: Some("alice".into()),
            text: text.into(),
            created_ms: now_ms(),
            repost: false,
        })
        .await
    }

    /// Queues `m` and runs one worker step; returns the reply, if any.
    async fn send(&mut self, m: Mention) -> Option<pinmaker_x::Reply> {
        let before = self.replies.sent.lock().unwrap().len();
        self.tx.send(m).await.unwrap();
        self.worker.step(now_ms()).await;
        let q = self.replies.sent.lock().unwrap();
        (q.len() > before).then(|| q.back().unwrap().1.clone())
    }

    async fn book(&self, bid: f64, ask: f64) {
        self.market
            .send(MarketEvent::Book {
                market: "BTCUSDT".into(),
                recv_ms: now_ms(),
                block_ts_ms: None,
                block: None,
                best_bid: bid,
                bid_sz: 0.5,
                best_ask: ask,
                ask_sz: 0.5,
            })
            .await
            .unwrap();
    }
}

fn text(r: Option<pinmaker_x::Reply>) -> String {
    r.map(|r| r.text).unwrap_or_else(|| "<no reply>".into())
}

#[tokio::test]
async fn link_volume_target_report_stats() {
    let mut r = rig(100).await;
    r.book(61_000.0, 61_002.0).await;

    // not linked yet: one helpful reply, then silence for a day
    assert!(text(r.post(ALICE, "@pinmaker vol btc 2k").await).starts_with("Link your wallet first"));
    assert_eq!(text(r.post(ALICE, "@pinmaker vol btc 2k").await), "<no reply>");

    // link with a code made on the site
    r.store.x_issue_code("PM7K4Q", W, now_ms(), 900_000).await.unwrap();
    assert!(text(r.post(ALICE, "@pinmaker link pm7k4q").await).starts_with("Linked."));
    assert!(text(r.post(ALICE, "@pinmaker link PM7K4Q").await).starts_with("That link code is unknown"), "a code works once");

    // caps set on the site bound every command
    r.store.x_put_settings(W, &XSettings { max_target_usd: 10_000.0, ..XSettings::default() }, now_ms()).await.unwrap();
    assert!(text(r.post(ALICE, "@pinmaker vol eth 50k").await).contains("above your limit of $10,000 per command"));
    assert!(text(r.post(ALICE, "@pinmaker vol btc 50").await).contains("smallest volume target is $100"));

    // scrambled order, mixed case, commas, an order size
    let started = text(r.post(ALICE, "@PinMaker BTC 2,000 Volume size 250").await);
    assert!(started.starts_with("Started: BTC volume to $2,000 (paper)."), "{started}");
    assert!(text(r.post(ALICE, "@pinmaker vol btc 2k").await).starts_with("A session is already running"));
    let status = text(r.post(ALICE, "@pinmaker status").await);
    assert!(status.starts_with("BTC: $0 of $2,000 (0%)"), "{status}");

    // the market trades through our quotes until the target is reached
    let mut stopped = false;
    for i in 0..120 {
        r.book(61_000.0, 61_002.0).await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        let Some(s) = r.engine.snapshot(W).await.unwrap() else { continue };
        if s.state.is_final() {
            assert_eq!(s.reason, "volume target reached");
            assert!(s.flat_verified && s.totals.volume_usd >= 2_000.0);
            stopped = true;
            break;
        }
        let (side, px) = if i % 2 == 0 { (-1, s.markets[0].bid.map(|b| b.0 - 3.0)) } else { (1, s.markets[0].ask.map(|a| a.0 + 3.0)) };
        if let Some(px) = px {
            r.market.send(MarketEvent::Trade { market: "BTCUSDT".into(), recv_ms: now_ms(), block_ts_ms: None, exec_id: i, px, sz: 1.0, side }).await.unwrap();
        }
    }
    assert!(stopped, "the session stops itself at its target");
    tokio::time::sleep(Duration::from_millis(300)).await; // the finished session reaches the store

    assert!(text(r.post(ALICE, "@pinmaker status").await).starts_with("No session is running"));
    let report = r.post(ALICE, "@pinmaker report").await.expect("a report reply");
    assert!(report.text.starts_with("Session report: BTC $2,"), "{}", report.text);
    assert!(report.text.ends_with("Ended: target reached."), "{}", report.text);
    let card = report.card.expect("the report is an image");
    assert_eq!(&card.png[1..4], b"PNG");
    assert_eq!(card.alt, report.text);
    let stats = r.post(ALICE, "@pinmaker how much vol did I make today?").await.expect("a stats reply");
    assert!(stats.text.starts_with("Your volume: $2,"), "{}", stats.text);
    assert!(stats.card.is_some(), "stats is an image");
    // other replies are text only
    assert!(r.post(ALICE, "@pinmaker help").await.unwrap().card.is_none());

    // the same post is never handled twice; the bot's own posts are never commands
    assert_eq!(text(r.post_with_id(ALICE, "@pinmaker help", "1900000000000000003").await), "<no reply>");
    assert_eq!(text(r.post(BOT_ID, "@pinmaker vol btc 2k").await), "<no reply>");

    // mute is honoured until unmute
    assert!(text(r.post(ALICE, "@pinmaker mute").await).starts_with("Muted"));
    assert_eq!(text(r.post(ALICE, "@pinmaker status").await), "<no reply>");
    assert!(text(r.post(ALICE, "@pinmaker unmute").await).starts_with("Unmuted"));

    // everything is on the record, and the audit trail has the link and the commands
    let seen = r.store.x_mentions_for(ALICE, 100).await.unwrap();
    assert!(seen.iter().any(|m| m.outcome == "muted"));
    assert!(seen.iter().any(|m| m.card.is_some()));
    let kinds: Vec<String> = r.store.audit_for(W, 200).await.unwrap().into_iter().map(|e| e.kind).collect();
    assert!(kinds.iter().any(|k| k == "x.linked") && kinds.iter().any(|k| k == "x.command"));

    // unlink stops acting on the account
    assert!(text(r.post(ALICE, "@pinmaker unlink").await).starts_with("Unlinked"));
    assert!(r.store.x_link_by_user(ALICE).await.unwrap().is_none());
}

#[tokio::test]
async fn rate_limit_keeps_the_bot_quiet() {
    let mut r = rig(2).await;
    r.store.x_issue_code("PMRATE1", W, now_ms(), 900_000).await.unwrap();
    r.post(ALICE, "@pinmaker link PMRATE1").await.unwrap();
    assert!(r.post(ALICE, "@pinmaker help").await.is_some());
    assert!(r.post(ALICE, "@pinmaker help").await.is_none(), "third command in an hour: silent");
    let last = r.store.x_mentions_for(ALICE, 1).await.unwrap();
    assert_eq!((last[0].text.as_str(), last[0].outcome.as_str()), ("@pinmaker help", "rate_limited"));
}

#[tokio::test]
async fn trades_by_post_within_the_caps() {
    let mut r = rig(100).await;
    r.book(61_000.0, 61_002.0).await;
    r.store.x_issue_code("PM7K4Q", W, now_ms(), 900_000).await.unwrap();
    assert!(text(r.post(ALICE, "@pinmaker link PM7K4Q").await).starts_with("Linked."));

    // off by default; closing is always allowed
    assert!(text(r.post(ALICE, "@pinmaker long btc 100").await).starts_with("Trades by post are off"));
    assert!(text(r.post(ALICE, "@pinmaker close all").await).starts_with("No open trades"));

    r.store.x_put_settings(W, &XSettings { trades_enabled: true, max_trade_usd: 200.0, leverage: 3, ..XSettings::default() }, now_ms()).await.unwrap();
    assert!(text(r.post(ALICE, "@pinmaker long btc 500").await).contains("above your limit of $200 per trade"));
    assert!(text(r.post(ALICE, "@pinmaker long btc 100 5x").await).starts_with("Your leverage limit is 3x"));
    assert!(text(r.post(ALICE, "@pinmaker short btc 5").await).contains("smallest order on PopDEX is $10"));
    assert!(r.engine.snapshot(W).await.unwrap().is_none(), "refused trades open nothing");

    let sent = text(r.post(ALICE, "@pinmaker BTC Long 100 2x").await);
    assert_eq!(sent, "Long BTC (paper): buying 0.0016 BTC (about $97.60) at market, 2x. Post close btc to exit, or status to see it.");
    for _ in 0..40 {
        if r.engine.snapshot(W).await.unwrap().is_some_and(|s| s.totals.fills == 1) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    r.book(61_000.0, 61_002.0).await;
    let status = text(r.post(ALICE, "@pinmaker status").await);
    assert!(status.starts_with("Trades (paper): long BTC 0.0016 (about $97."), "{status}");
    assert!(text(r.post(ALICE, "@pinmaker vol btc 2k").await).starts_with("You have a trades session open"));
    assert!(text(r.post(ALICE, "@pinmaker close eth").await).starts_with("No open ETH position"));

    let closing = text(r.post(ALICE, "@pinmaker close all").await);
    assert!(closing.starts_with("Closing all: selling 0.0016 BTC at market"), "{closing}");
    for _ in 0..80 {
        if r.engine.snapshot(W).await.unwrap().is_some_and(|s| s.state.is_final()) {
            break;
        }
        r.book(61_000.0, 61_002.0).await;
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let snap = r.engine.snapshot(W).await.unwrap().unwrap();
    assert!(snap.state.is_final() && snap.flat_verified, "{}", snap.reason);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let report = r.post(ALICE, "@pinmaker report").await.expect("a report reply");
    assert!(report.text.starts_with("Session report: Trades $"), "{}", report.text);
    assert!(report.text.ends_with("Ended: you closed your trades."), "{}", report.text);
}

fn mention(id: u64, author: &str, text: &str) -> Mention {
    Mention { tweet_id: id.to_string(), author_id: author.into(), author_handle: Some("alice".into()), text: text.into(), created_ms: now_ms(), repost: false }
}

async fn linked(r: &Rig) {
    r.store.x_issue_code("PMLINK1", W, now_ms(), 900_000).await.unwrap();
    r.store.x_redeem_code("PMLINK1", ALICE, "alice", now_ms()).await.unwrap().unwrap();
}

#[tokio::test]
async fn dry_run_reads_and_answers_but_changes_nothing() {
    let mut r = rig_with(Opts { dry_run: true, max_age_ms: 15 * 60_000, ..Opts::default() }).await;
    r.book(61_000.0, 61_002.0).await;
    // as live would: an unlinked author is told to link; a link post is only described
    assert!(text(r.post(BOB, "@pinmaker vol btc 2k").await).starts_with("Link your wallet first"));
    r.store.x_issue_code("PMDRY01", W, now_ms(), 900_000).await.unwrap();
    assert!(text(r.post(ALICE, "@pinmaker link PMDRY01").await).starts_with("Dry run: I would run \"link PMDRY01\""));
    assert!(r.store.x_link_by_user(ALICE).await.unwrap().is_none(), "not linked");
    linked(&r).await;
    let would = text(r.post(ALICE, "@pinmaker vol btc 2k").await);
    assert_eq!(would, "Dry run: I would run \"volume PopDEX BTC 2000\" now. Nothing was done.");
    assert!(r.engine.snapshot(W).await.unwrap().is_none(), "no session started");
    assert!(text(r.post(ALICE, "@pinmaker long eth 100").await).starts_with("Dry run: I would run"));
    assert!(text(r.post(ALICE, "@pinmaker mute").await).starts_with("Dry run"));
    assert!(!r.store.x_settings(W).await.unwrap().muted, "settings untouched");
    // commands that change nothing run for real
    assert!(text(r.post(ALICE, "@pinmaker help").await).starts_with("Post: vol btc 50k"));
    assert!(text(r.post(ALICE, "@pinmaker status").await).starts_with("No session is running"));
    let rec = r.store.x_mentions_for(ALICE, 10).await.unwrap();
    assert_eq!(rec.iter().filter(|m| m.outcome == "dry_run").count(), 4);
}

#[tokio::test]
async fn old_posts_and_reposts_are_left_alone() {
    let mut r = rig_with(Opts { max_age_ms: 15 * 60_000, ..Opts::default() }).await;
    r.book(61_000.0, 61_002.0).await;
    linked(&r).await;
    let old = Mention { created_ms: now_ms() - 20 * 60_000, ..mention(1_900_000_000_000_000_501, ALICE, "@pinmaker vol btc 2k") };
    assert_eq!(text(r.send(old).await), "<no reply>");
    let repost = Mention { repost: true, ..mention(1_900_000_000_000_000_502, ALICE, "RT @bob: @pinmaker vol btc 2k") };
    assert_eq!(text(r.send(repost).await), "<no reply>");
    assert!(r.engine.snapshot(W).await.unwrap().is_none(), "neither started anything");
    let rec = r.store.x_mentions_for(ALICE, 10).await.unwrap();
    assert!(rec.iter().any(|m| m.outcome == "stale") && rec.iter().any(|m| m.outcome == "ignored"), "both are on the record");
    assert!(text(r.post(ALICE, "@pinmaker help").await).starts_with("Post:"), "fresh posts still work");
}

#[tokio::test]
async fn the_daily_spend_cap_pauses_the_bot() {
    // room for three reads and two replies: 3 x $0.001 + 2 x $0.010, with a reply's margin
    let mut r = rig_with(Opts { cap_usd: 0.03, posting: true, ..Opts::default() }).await;
    linked(&r).await;
    for i in 0..3 {
        r.tx.send(mention(1_900_000_000_000_000_601 + i, ALICE, "@pinmaker help")).await.unwrap();
    }
    assert_eq!(r.worker.step(now_ms()).await, 2, "the third would pass the cap");
    assert_eq!(r.store.x_cursor().await.unwrap().as_deref(), Some("1900000000000000602"), "the cursor stops at the last post handled");
    assert_eq!(r.replies.sent.lock().unwrap().len(), 2);
    let spent = r.worker.spend.lock().unwrap().spent(now_ms());
    assert!((spent - 0.023).abs() < 1e-9, "{spent}");
    assert_eq!(r.worker.step(now_ms()).await, 0, "paused: nothing more is read");

    // a restart picks today's spend up from the records
    let usage = r.store.x_usage(0).await.unwrap();
    assert_eq!((usage.mentions, usage.replies), (2, 2));
    r.worker.spend = Arc::new(std::sync::Mutex::new(pinmaker_x::Spend::capped(0.03)));
    r.worker.seed_spend(now_ms()).await;
    let seeded = r.worker.spend.lock().unwrap().spent(now_ms());
    assert!((seeded - 0.022).abs() < 1e-9, "two reads and two replies on record: {seeded}");
}

#[tokio::test]
async fn a_finished_session_sends_the_report_by_dm_when_asked() {
    let mut r = rig(100).await;
    r.book(61_000.0, 61_002.0).await;
    linked(&r).await;
    let dms = Arc::new(LogDm::default());
    let notifier = Notifier { executor: r.worker.executor.clone(), sink: dms.clone(), spend: r.worker.spend.clone(), cards: r.worker.cards.clone() };
    tokio::spawn(notifier.run(r.engine.snapshots.subscribe()));

    // off: nothing is sent
    assert!(text(r.post(ALICE, "@pinmaker vol btc 2k").await).starts_with("Started"));
    assert!(text(r.post(ALICE, "@pinmaker stop").await).starts_with("Stopping"));
    for _ in 0..80 {
        r.book(61_000.0, 61_002.0).await;
        if r.engine.snapshot(W).await.unwrap().is_some_and(|s| s.state.is_final()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(dms.sent.lock().unwrap().is_empty(), "report by DM is off by default");

    // on: the Report card arrives by DM, to the linked X account
    r.store.x_put_settings(W, &XSettings { dm_reports: true, ..XSettings::default() }, now_ms()).await.unwrap();
    assert!(text(r.post(ALICE, "@pinmaker vol btc 3k").await).starts_with("Started"));
    assert!(text(r.post(ALICE, "@pinmaker stop").await).starts_with("Stopping"));
    for _ in 0..80 {
        r.book(61_000.0, 61_002.0).await;
        if !dms.sent.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let sent = dms.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "one DM per finished session");
    let (to, reply) = &sent[0];
    assert_eq!(to, ALICE);
    assert!(reply.text.starts_with("Session report: BTC $0") && reply.text.ends_with("Ended: you stopped it."), "{}", reply.text);
    let card = reply.card.as_ref().expect("the report card");
    assert!(card.id.starts_with('s') && r.worker.cards.as_ref().unwrap().get(&card.id).is_some());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let kinds: Vec<String> = r.store.audit_for(W, 200).await.unwrap().into_iter().map(|e| e.kind).collect();
    assert!(kinds.iter().any(|k| k == "x.dm_report"));
}
