//! `pinmaker`: the API server with the engine, the safety watchdog, and a paper run.
//!
//!     pinmaker serve --network testnet            # API + engine (paper sessions; live only behind the gate)
//!     pinmaker watchdog --network testnet         # separate process: cancels with safety agents on engine loss
//!     pinmaker paper --network mainnet --minutes 10   # read-only: paper session on live data, prints stats
//!
//! Secrets come only from the environment: PINMAKER_MASTER_KEY (agent key encryption),
//! PINMAKER_SESSION_SECRET (sign-in tokens), DATABASE_URL. Sending stays locked unless
//! PINMAKER_ALLOW_SEND names the network.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use pinmaker_api::{AppInner, auth::TokenKey, router};
use pinmaker_engine::live::DEFAULT_GAS_LIMIT;
use pinmaker_engine::paper::PaperConfig;
use pinmaker_engine::refs::spawn_reference_feeds;
use pinmaker_engine::scheduler::SchedulerConfig;
use pinmaker_engine::{EngineConfig, EngineDeps, EngineHandle, EngineInputs, LiveDeps, SessionConfig, SessionMode, spawn_engine, watchdog};
use pinmaker_popdex::Network;
use pinmaker_popdex::feeds::spawn_market_feeds_with;
use pinmaker_popdex::rest::{RestClient, shared_budget};
use pinmaker_popdex::rpc::{RpcClient, SendGate};
use pinmaker_popdex::signer::GasParams;
use pinmaker_popdex::ws::now_ms;
use pinmaker_store::{MasterKey, MemStore, PgStore, Store};

#[derive(Parser)]
#[command(name = "pinmaker", about = "Pinsider's volume agent for PopDEX")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// API and engine.
    Serve(ServeArgs),
    /// Safety-agent watchdog (run as its own process).
    Watchdog(WatchdogArgs),
    /// Paper session on live market data for one wallet; prints stats. Signs nothing.
    Paper(PaperArgs),
    /// Post a fake mention to a server running `serve --x sim`, and print the bot's reply.
    XSim(XSimArgs),
}

#[derive(Args)]
struct XSimArgs {
    /// The post, as written on X (for example "@pinmaker vol btc 2k").
    text: String,
    #[arg(long, default_value = "http://127.0.0.1:8787")]
    api: String,
    /// The fake author's X user id.
    #[arg(long, default_value = "1001")]
    author: String,
    #[arg(long, default_value = "tester")]
    handle: String,
    /// Save the reply's card image here, when it has one.
    #[arg(long)]
    save: Option<PathBuf>,
}

#[derive(Args, Clone)]
struct Common {
    #[arg(long, env = "PINMAKER_NETWORK", default_value = "testnet")]
    network: String,
    #[arg(long, env = "PINMAKER_CONFIG", default_value = "config")]
    config: PathBuf,
    /// Postgres URL; without it everything is kept in memory.
    #[arg(long, env = "DATABASE_URL")]
    database_url: Option<String>,
    #[arg(long, env = "PINMAKER_TV_FEED", default_value = "ws://127.0.0.1:8790")]
    tv_feed: String,
}

#[derive(Args)]
struct ServeArgs {
    #[command(flatten)]
    common: Common,
    #[arg(long, env = "PINMAKER_BIND", default_value = "127.0.0.1:8787")]
    bind: SocketAddr,
    /// Browser origin allowed by CORS (the web app).
    #[arg(long, env = "PINMAKER_ORIGIN", default_value = "http://localhost:3100")]
    origin: String,
    /// Host that must appear in sign-in messages.
    #[arg(long, env = "PINMAKER_SIWE_DOMAIN", default_value = "localhost:3100")]
    siwe_domain: String,
    /// Allow live sessions (they still need PINMAKER_ALLOW_SEND=<network> and approved agents).
    #[arg(long)]
    live: bool,
    #[arg(long)]
    secure_cookie: bool,
    /// Pinmaker on X: off; sim (mentions through POST /api/x/sim, nothing reaches X);
    /// dry-run (reads real mentions with the X_* keys, logs replies, changes nothing); or
    /// live (posts replies; needs PINMAKER_X_ALLOW_POST=<bot handle>, set after the owner's go).
    #[arg(long, default_value = "off")]
    x: String,
    /// The bot's X handle, without the @ (sim only: dry-run and live read it from X).
    #[arg(long, env = "PINMAKER_X_HANDLE", default_value = "pinmaker")]
    x_handle: String,
    /// Most the bot may spend on X's API per UTC day, in USD; past it the bot pauses.
    #[arg(long, env = "PINMAKER_X_DAILY_USD", default_value_t = 5.0)]
    x_daily_usd: f64,
    /// Posts older than this many minutes are recorded and left alone.
    #[arg(long, default_value_t = 15)]
    x_max_age_min: i64,
    /// Seconds between mention reads (an empty read costs nothing).
    #[arg(long, default_value_t = 15)]
    x_poll_secs: u64,
    #[arg(long, hide = true, default_value = pinmaker_x::client::API_BASE)]
    x_api_base: String,
}

#[derive(Args)]
struct WatchdogArgs {
    #[command(flatten)]
    common: Common,
    #[arg(long, default_value = "http://127.0.0.1:8787/api/health")]
    health_url: String,
    #[arg(long, default_value_t = 15_000)]
    stale_after_ms: i64,
    #[arg(long, default_value_t = 2_000)]
    poll_ms: u64,
}

#[derive(Args)]
struct PaperArgs {
    #[command(flatten)]
    common: Common,
    /// Any address: paper sessions never touch the account. Default: a public test address.
    #[arg(long, default_value = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8")]
    wallet: String,
    #[arg(long, default_value = "BTCUSDT,ETHUSDT")]
    markets: String,
    #[arg(long, default_value_t = 25.0)]
    order_usd: f64,
    #[arg(long, default_value_t = 1_000.0)]
    margin_usd: f64,
    #[arg(long, default_value_t = 3)]
    leverage: u8,
    #[arg(long, default_value_t = 10.0)]
    minutes: f64,
}

fn network(s: &str) -> Result<Network, String> {
    match s {
        "mainnet" => Ok(Network::Mainnet),
        "testnet" => Ok(Network::Testnet),
        _ => Err(format!("network must be mainnet or testnet, got {s:?}")),
    }
}

async fn open_store(url: &Option<String>) -> Result<Arc<dyn Store>, String> {
    match url {
        Some(u) => Ok(Arc::new(PgStore::connect(u).await.map_err(|e| e.to_string())?)),
        None => {
            tracing::warn!("DATABASE_URL not set: using an in-memory store (nothing survives a restart)");
            Ok(Arc::new(MemStore::new()))
        }
    }
}

struct Built {
    engine: EngineHandle,
    store: Arc<dyn Store>,
    config: Arc<EngineConfig>,
    network: Network,
    rest: RestClient,
    rpc: RpcClient,
    master: Option<Arc<MasterKey>>,
}

async fn build(c: &Common, live: bool) -> Result<Built, String> {
    let net = network(&c.network)?;
    let config = Arc::new(EngineConfig::load(&c.config).map_err(|e| e.to_string())?);
    let store = open_store(&c.database_url).await?;
    let budget = shared_budget(700);
    let rest = RestClient::new(net, budget.clone()).map_err(|e| e.to_string())?;
    let gate = SendGate::from_env(net);
    let rpc = RpcClient::new(net, budget, gate).map_err(|e| e.to_string())?;
    let master = match MasterKey::from_env() {
        Ok(k) => Some(Arc::new(k)),
        Err(e) => {
            tracing::warn!("{e}: agent setup and live sessions are disabled");
            None
        }
    };
    let live_deps = match (&master, live) {
        (Some(m), true) => Some(LiveDeps {
            rest: rest.clone(),
            master: m.clone(),
            broadcaster: Arc::new(rpc.clone()),
            send_unlocked: gate.is_unlocked(),
            gas: GasParams { gas_price: 0, gas_limit: DEFAULT_GAS_LIMIT },
            account_feed: true,
        }),
        _ => None,
    };
    tracing::info!(
        "network {} | live sessions {} | sending {}",
        net.name(),
        if live_deps.is_some() { "enabled" } else { "off" },
        if gate.is_unlocked() { "UNLOCKED" } else { "locked" }
    );
    // BTC and ETH get a message every ~100 ms: 6 s of silence means a dead socket, and the
    // reconnect lands before the 10 s kill switch. US index books can be quiet: 30 s.
    let markets: Vec<(String, Duration)> =
        config.markets.values().map(|m| (m.symbol.clone(), Duration::from_secs(if m.session == "crypto" { 6 } else { 30 }))).collect();
    let refs: HashMap<String, String> = config.markets.values().filter_map(|m| Some((m.symbol.clone(), m.reference.clone()?))).collect();
    let inputs = EngineInputs { market: spawn_market_feeds_with(net, &markets), refs: spawn_reference_feeds(&refs, &c.tv_feed) };
    let deps = EngineDeps {
        config: config.clone(),
        network: net,
        store: store.clone(),
        paper: PaperConfig::default(),
        scheduler: SchedulerConfig::default(),
        live: live_deps,
    };
    let engine = spawn_engine(deps, inputs).await;
    Ok(Built { engine, store, config, network: net, rest, rpc, master })
}

fn token_key() -> TokenKey {
    match std::env::var("PINMAKER_SESSION_SECRET").ok().and_then(|h| hex::decode(h.trim()).ok()).filter(|b| b.len() >= 32) {
        Some(b) => TokenKey::new(&b),
        None => {
            tracing::warn!("PINMAKER_SESSION_SECRET not set (64+ hex chars): sign-ins last until restart");
            TokenKey::new(&pinmaker_store::crypto::random_bytes::<32>().expect("os rng"))
        }
    }
}

async fn x_state(a: &ServeArgs, b: &Built) -> Result<Option<pinmaker_api::XState>, String> {
    use pinmaker_api::XMode;
    let mode = match a.x.as_str() {
        "off" => return Ok(None),
        "sim" => XMode::Sim,
        "dry-run" => XMode::DryRun,
        "live" => XMode::Live,
        other => return Err(format!("--x {other}: use off, sim, dry-run or live")),
    };
    if !(a.x_daily_usd.is_finite() && a.x_daily_usd > 0.0) || a.x_max_age_min <= 0 || a.x_poll_secs == 0 {
        return Err("--x-daily-usd, --x-max-age-min and --x-poll-secs must be above zero".into());
    }
    // the cashback users actually get: PopDEX's live referee share when it can be read
    let r = &b.config.fees.referral;
    let live_share = b.rest.referral_code(&r.code).await.ok().and_then(|v| v.get("refereeShare").and_then(|x| x.as_str().and_then(|s| s.parse::<f64>().ok())));
    let cashback_rate = live_share.map_or(r.cashback_rate(), |s| r.cashback_rate_with(s));

    // X's API (dry run and live): keys only from the environment, checked with one call
    let mut handle = a.x_handle.clone();
    let mut api: Option<(Arc<pinmaker_x::client::XClient>, String)> = None;
    if mode != XMode::Sim {
        let creds = pinmaker_x::oauth1::Credentials::from_env()?;
        let client = Arc::new(pinmaker_x::client::XClient::new(creds, &a.x_api_base).map_err(|e| e.to_string())?);
        let (id, username) = client.me().await.map_err(|e| format!("checking the X keys failed: {e}"))?;
        if let Ok(expected) = std::env::var("X_BOT_USER_ID")
            && !expected.is_empty()
            && expected != id
        {
            return Err(format!("the X keys belong to user {id}, not X_BOT_USER_ID {expected}"));
        }
        handle = username;
        if mode == XMode::Live && !std::env::var("PINMAKER_X_ALLOW_POST").is_ok_and(|v| v.eq_ignore_ascii_case(&handle)) {
            return Err(format!("--x live posts publicly as @{handle}; it needs PINMAKER_X_ALLOW_POST={handle}, set only after the owner's go"));
        }
        api = Some((client, id));
    }
    let max_age_ms = a.x_max_age_min * 60_000;
    let executor = Arc::new(pinmaker_x::Executor {
        engine: b.engine.clone(),
        store: b.store.clone(),
        engine_config: b.config.clone(),
        rpc: Some(b.rpc.clone()),
        cfg: pinmaker_x::ExecutorConfig {
            bot_handle: handle.clone(),
            per_user_per_hour: 20,
            cashback_rate,
            usd_per_ticket: b.config.estimate.usd_per_ticket,
            dry_run: mode == XMode::DryRun,
            // the simulator posts arrive as they are written
            max_age_ms: if mode == XMode::Sim { 0 } else { max_age_ms },
        },
    });
    let cards = Arc::new(pinmaker_x::CardCache::default());
    let spend = Arc::new(Mutex::new(pinmaker_x::Spend::capped(a.x_daily_usd)));

    // report DMs: sent in live mode, logged otherwise
    let dm: Arc<dyn pinmaker_x::DmSink> = match (&api, mode) {
        (Some((client, _)), XMode::Live) => Arc::new(pinmaker_x::XApiDm { client: client.clone() }),
        _ => Arc::new(pinmaker_x::LogDm::default()),
    };
    let notifier = pinmaker_x::Notifier { executor: executor.clone(), sink: dm, spend: spend.clone(), cards: Some(cards.clone()) };
    tokio::spawn(notifier.run(b.engine.snapshots.subscribe()));

    if let Some((client, bot_id)) = api {
        let sink: Arc<dyn pinmaker_x::ReplySink> =
            if mode == XMode::Live { Arc::new(pinmaker_x::XApiReplier { client: client.clone() }) } else { Arc::new(pinmaker_x::LogReplier::default()) };
        let worker = pinmaker_x::Worker {
            executor: executor.clone(),
            source: Box::new(pinmaker_x::XApiSource::new(client, &bot_id, max_age_ms)),
            sink,
            bot_user_id: bot_id,
            poll: Duration::from_secs(a.x_poll_secs),
            spend,
            cards: Some(cards.clone()),
        };
        tokio::spawn(worker.run());
    }
    let what = match mode {
        XMode::Sim => "simulator (nothing reaches X)",
        XMode::DryRun => "dry run (reads X, posts nothing, changes nothing)",
        XMode::Live => "LIVE (replies are posted publicly)",
    };
    tracing::info!("Pinmaker on X: {what} as @{handle}; cashback rate {:.0}%, spend cap ${:.2}/day", cashback_rate * 100.0, a.x_daily_usd);
    Ok(Some(pinmaker_api::XState { executor, mode, bot_handle: handle, cards }))
}

async fn serve(a: ServeArgs) -> Result<(), String> {
    let b = build(&a.common, a.live).await?;
    let xs = x_state(&a, &b).await?;
    let state = Arc::new(AppInner {
        engine: b.engine.clone(),
        store: b.store,
        config: b.config,
        network: b.network,
        rest: Some(b.rest),
        rpc: Some(b.rpc),
        master: b.master,
        tokens: token_key(),
        siwe_domain: a.siwe_domain,
        secure_cookie: a.secure_cookie,
        cache: Mutex::new(Default::default()),
        x: xs,
    });
    let app = router(state, Some(&a.origin));
    let listener = tokio::net::TcpListener::bind(a.bind).await.map_err(|e| e.to_string())?;
    tracing::info!("API on http://{}", a.bind);
    let engine = b.engine;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("shutting down: stopping every session (cancel, flatten, verify)");
            let _ = engine.stop_all("server shutdown").await;
            for _ in 0..200 {
                if engine.health().await.map(|h| h.sessions == 0).unwrap_or(true) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .map_err(|e| e.to_string())
}

async fn run_watchdog(a: WatchdogArgs) -> Result<(), String> {
    let net = network(&a.common.network)?;
    let store = open_store(&a.common.database_url).await?;
    let master = Arc::new(MasterKey::from_env().map_err(|e| e.to_string())?);
    let rpc = RpcClient::new(net, shared_budget(700), SendGate::from_env(net)).map_err(|e| e.to_string())?;
    tracing::info!("watchdog on {} polling {}", net.name(), a.health_url);
    watchdog::run(
        watchdog::WatchdogConfig { health_url: a.health_url, stale_after_ms: a.stale_after_ms, poll_ms: a.poll_ms, network: net },
        store,
        master,
        Arc::new(rpc),
    )
    .await;
    Ok(())
}

fn line(s: &pinmaker_engine::SessionSnapshot) -> String {
    let t = &s.totals;
    let mk: Vec<String> = s.markets.iter().map(|m| format!("{} {} pos ${:.0}", m.market.trim_end_matches("USDT"), m.status, m.position_usd)).collect();
    format!(
        "{:>5.1} min | {} | fills {} | volume ${:.0} | fees ${:.3} | P&L ${:.3} | {}",
        (s.updated_ms - s.started_ms) as f64 / 60_000.0,
        s.state.as_str(),
        t.fills,
        t.volume_usd,
        t.fees_usd,
        t.pnl_usd,
        mk.join(", ")
    )
}

async fn paper(a: PaperArgs) -> Result<(), String> {
    // paper never needs keys, sending, or live deps
    let b = build(&a.common, false).await?;
    let wallet = pinmaker_store::normalize_wallet(&a.wallet).map_err(|e| e.to_string())?;
    b.store.upsert_user(&wallet, now_ms()).await.map_err(|e| e.to_string())?;
    let cfg = SessionConfig {
        markets: a.markets.split(',').map(|s| s.trim().to_string()).collect(),
        margin_usd: a.margin_usd,
        leverage: a.leverage,
        order_usd: a.order_usd,
        daily_loss_limit_pct: b.config.risk.daily_loss_limit_pct,
        mode: SessionMode::Paper,
        target_volume_usd: None,
        origin: Default::default(),
        kind: Default::default(),
    };
    println!("waiting for books ...");
    for _ in 0..100 {
        let h = b.engine.health().await.map_err(|e| e.to_string())?;
        if cfg.markets.iter().all(|m| h.feeds.get(m).is_some_and(|f| f.mid.is_some())) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let id = b.engine.start(&wallet, cfg).await.map_err(|e| e.to_string())?;
    println!("paper session {id} on {} for {} min", b.network.name(), a.minutes);
    let end = tokio::time::Instant::now() + Duration::from_secs_f64(a.minutes * 60.0);
    let mut every = tokio::time::interval(Duration::from_secs(30));
    every.tick().await;
    loop {
        tokio::select! {
            () = tokio::time::sleep_until(end) => break,
            _ = every.tick() => {
                if let Some(s) = b.engine.snapshot(&wallet).await.map_err(|e| e.to_string())? {
                    println!("{}", line(&s));
                    if s.state.is_final() { break; }
                }
            }
        }
    }
    let _ = b.engine.stop(&wallet, "paper run finished", true).await;
    let mut last = None;
    for _ in 0..200 {
        last = b.engine.snapshot(&wallet).await.map_err(|e| e.to_string())?;
        if last.as_ref().is_some_and(|s| s.state.is_final()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let s = last.ok_or("no snapshot")?;
    println!("{}", line(&s));
    let health = b.engine.health().await.map_err(|e| e.to_string())?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({"session": s, "feeds": health.feeds, "refs": health.refs, "scheduler": health.paper_scheduler}))
            .unwrap_or_default()
    );
    let audit = b.store.audit_all().await.map_err(|e| e.to_string())?;
    println!("audit entries {} | chain {:?}", audit.len(), pinmaker_store::verify_audit_chain(&audit));
    Ok(())
}

async fn x_sim(a: XSimArgs) -> Result<(), String> {
    let http = reqwest::Client::new();
    let body = serde_json::json!({"author_id": a.author, "handle": a.handle, "text": a.text});
    let resp = http.post(format!("{}/api/x/sim", a.api.trim_end_matches('/'))).json(&body).send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(v["error"].as_str().unwrap_or("request failed").to_string());
    }
    println!("command: {}", v["command"].as_str().unwrap_or("-"));
    println!("outcome: {}", v["outcome"].as_str().unwrap_or("-"));
    println!("reply:   {}", v["reply"].as_str().unwrap_or("(no reply)"));
    if let Some(url) = v["card_url"].as_str() {
        println!("card:    {}{url}", a.api.trim_end_matches('/'));
        if let Some(path) = a.save {
            let png =
                http.get(format!("{}{url}", a.api.trim_end_matches('/'))).send().await.map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())?;
            std::fs::write(&path, &png).map_err(|e| e.to_string())?;
            println!("saved:   {}", path.display());
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let r = match Cli::parse().cmd {
        Cmd::Serve(a) => serve(a).await,
        Cmd::Watchdog(a) => run_watchdog(a).await,
        Cmd::Paper(a) => paper(a).await,
        Cmd::XSim(a) => x_sim(a).await,
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
