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
    let markets: Vec<(String, Duration)> = config
        .markets
        .values()
        .map(|m| (m.symbol.clone(), Duration::from_secs(if m.session == "crypto" { 6 } else { 30 })))
        .collect();
    let refs: HashMap<String, String> = config.markets.values().filter_map(|m| Some((m.symbol.clone(), m.reference.clone()?))).collect();
    let inputs = EngineInputs { market: spawn_market_feeds_with(net, &markets), refs: spawn_reference_feeds(&refs, &c.tv_feed) };
    let deps = EngineDeps { config: config.clone(), network: net, store: store.clone(), paper: PaperConfig::default(), scheduler: SchedulerConfig::default(), live: live_deps };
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

async fn serve(a: ServeArgs) -> Result<(), String> {
    let b = build(&a.common, a.live).await?;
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
    watchdog::run(watchdog::WatchdogConfig { health_url: a.health_url, stale_after_ms: a.stale_after_ms, poll_ms: a.poll_ms, network: net }, store, master, Arc::new(rpc)).await;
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
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({"session": s, "feeds": health.feeds, "refs": health.refs, "scheduler": health.paper_scheduler})).unwrap_or_default());
    let audit = b.store.audit_all().await.map_err(|e| e.to_string())?;
    println!("audit entries {} | chain {:?}", audit.len(), pinmaker_store::verify_audit_chain(&audit));
    Ok(())
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let r = match Cli::parse().cmd {
        Cmd::Serve(a) => serve(a).await,
        Cmd::Watchdog(a) => run_watchdog(a).await,
        Cmd::Paper(a) => paper(a).await,
    };
    if let Err(e) = r {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
