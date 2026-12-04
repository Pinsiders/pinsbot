//! `redart`: users link their X account and PopDEX wallet on the site, and each trade
//! posted on X runs on the poster's own PopDEX account through their own agent, with
//! redart's Builder fee. Mentions come from the official X API only: by default the
//! Filtered Stream, which delivers only trade-like posts from ready users (chatter is never
//! read or billed), with a catch-up search after drops. Axum serves the site, its API and
//! `GET /health`.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use redart::accounts::Accounts;
use redart::activity;
use redart::config::{Config, ExecMode, ReplyMode, Source};
use redart::crypto::{MasterKey, random_bytes};
use redart::filtered::{self, Coverage, RuleBook};
use redart::markets::{Market, Markets};
use redart::mentions::MentionRef;
use redart::onboarding::Onboarding;
use redart::pipeline::{App, Health};
use redart::prices::PriceBook;
use redart::push::Link;
use redart::reply::Replier;
use redart::resolve::{ModelClient, Resolver};
use redart::state::ClaimLog;
use redart::users::Users;
use redart::web::{self, Site};
use redart::xapi::{Since, XApi};
use redart_popdex::calls::BuilderFee;
use redart_popdex::rest::{RestClient, shared_budget};
use serde_json::{Value, json};

struct Shared {
    app: Arc<App>,
    exec: &'static str,
    reply: &'static str,
    network: &'static str,
}

async fn health(State(s): State<Arc<Shared>>) -> Json<Value> {
    let h: Health = s.app.health.lock().expect("health lock").clone();
    Json(json!({
        "ok": h.last_error.is_none(), "exec": s.exec, "reply": s.reply, "network": s.network,
        "stream_connected": h.stream_connected, "last_poll_ms": h.last_poll_ms, "last_error": h.last_error,
        "handled": h.handled, "last_handle_ms": h.last_handle_ms,
        "users": s.app.accounts.users.len(), "ready_users": s.app.accounts.ready(),
    }))
}

/// The bot's user id, from the keys themselves. Refuses to start when the keys belong to
/// another account than REDART_BOT_HANDLE (replies would come from the wrong account).
async fn bot_account(x: &XApi, cfg: &Config) -> Result<String, String> {
    let mut last = String::new();
    for attempt in 1..=3 {
        match x.me().await {
            Ok((id, username)) => {
                if !username.eq_ignore_ascii_case(&cfg.bot_handle) {
                    return Err(format!("the X keys belong to @{username}, not @{} (REDART_BOT_HANDLE)", cfg.bot_handle));
                }
                if cfg.bot_user_id.as_deref().is_some_and(|set| set != id) {
                    return Err(format!("REDART_BOT_USER_ID is not @{username}'s id ({id})"));
                }
                return Ok(id);
            }
            Err(e) => {
                last = e.to_string();
                tracing::warn!("GET /2/users/me failed ({e}), attempt {attempt} of 3");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    match &cfg.bot_user_id {
        Some(id) => {
            tracing::warn!("could not check the X keys ({last}); using REDART_BOT_USER_ID {id}");
            Ok(id.clone())
        }
        None => Err(format!("could not read the bot account from the X keys ({last}); set REDART_BOT_USER_ID or check the keys")),
    }
}

fn now_ms() -> i64 {
    redart_popdex::ws::now_ms()
}

fn now_secs() -> i64 {
    now_ms() / 1000
}

/// Sends what a stream reads to its author's queue.
fn dispatcher(app: Arc<App>) -> tokio::sync::mpsc::Sender<MentionRef> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
    tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            drop(app.dispatch(m));
        }
    });
    tx
}

/// Keeps the warm venues and the stream rules in line with the users: right after any setup
/// change, and every minute (agents expire with time). Venues first, so the first trade a new
/// rule lets through finds its venue ready.
fn spawn_follow_users(app: Arc<App>, x: Arc<XApi>, book: Option<Arc<RuleBook>>, mut rules_for: Vec<String>) {
    tokio::spawn(async move {
        let changed = app.onboarding.changed.clone();
        let fee_rate = app.onboarding.fee.as_ref().map(|f| f.rate_f64());
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        let mut rules_ok = true;
        loop {
            tokio::select! {
                _ = changed.notified() => tokio::time::sleep(Duration::from_millis(300)).await,
                _ = tick.tick() => {}
            }
            let ready = app.accounts.sync(now_ms());
            let Some(book) = &book else { continue };
            let authors = app.accounts.users.tradeable(now_ms(), fee_rate);
            if rules_ok && authors == rules_for {
                continue;
            }
            match book.refresh(&x, &authors).await {
                Ok(n) => {
                    rules_ok = true;
                    rules_for = authors;
                    tracing::info!("{n} Filtered Stream rule(s), {ready} user(s) ready to trade");
                }
                Err(e) => {
                    rules_ok = false;
                    tracing::error!("could not update the Filtered Stream rules ({e}); retrying within a minute");
                }
            }
        }
    });
}

/// The Filtered Stream itself; the catch-up search covers while it is down.
fn spawn_filtered(x: Arc<XApi>, app: Arc<App>, bearer: String, book: Arc<RuleBook>, coverage: Arc<Mutex<Coverage>>) {
    tokio::spawn(async move {
        let tx = dispatcher(app.clone());
        let why = filtered::run(&x, &bearer, book, tx, move |link| {
            app.health.lock().expect("health lock").stream_connected = link == Link::Up;
            coverage.lock().expect("coverage lock").link(link, now_secs());
        })
        .await;
        tracing::error!("filtered stream stopped ({why:?}); the catch-up search keeps running");
    });
}

/// The catch-up search while the Filtered Stream may have missed something. X allows 450
/// recent searches per 15 minutes per app (one every 2 s), and a round runs one per rule.
fn spawn_catch_up(app: Arc<App>, book: Arc<RuleBook>, coverage: Arc<Mutex<Coverage>>, every: Duration) {
    tokio::spawn(async move {
        loop {
            let queries = book.queries();
            tokio::time::sleep(every.max(Duration::from_secs(2 * queries.len() as u64))).await;
            let round = now_secs();
            let Some(from) = coverage.lock().expect("coverage lock").pending(round) else { continue };
            if !queries.is_empty() && app.catch_up(&queries, from).await.is_ok() {
                coverage.lock().expect("coverage lock").searched(round);
            }
        }
    });
}

/// The Activity API stream: subscriptions are set up in the background and retried every
/// 30 s until they work; the poll covers meanwhile.
fn spawn_activity(x: Arc<XApi>, app: Arc<App>, bearer: String, bot_user_id: String, replies: bool) {
    let events: Vec<&'static str> = if replies { vec![activity::MENTION, activity::REPLY] } else { vec![activity::MENTION] };
    tokio::spawn(async move {
        loop {
            match activity::ensure(&x, &bot_user_id, &events).await {
                Ok(subs) => {
                    for s in subs {
                        tracing::info!("subscribed: {} for {} ({})", s.event_type, s.user_id, if s.id.is_empty() { "existing" } else { &s.id });
                    }
                    break;
                }
                Err(e) => {
                    tracing::error!("could not subscribe to mentions ({e}); retrying in 30 s, the poll covers meanwhile");
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            }
        }
        let tx = dispatcher(app.clone());
        let why =
            activity::run(x.base(), &bearer, &bot_user_id, tx, move |link| app.health.lock().expect("health lock").stream_connected = link == Link::Up).await;
        tracing::error!("activity stream stopped ({why:?}); the poll continues");
    });
}

/// The mentions timeline poll: the Activity API backstop, or the only source.
fn spawn_poll(app: Arc<App>, every: Duration) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            app.poll_once().await;
        }
    });
}

#[tokio::main]
async fn main() -> Result<(), String> {
    // plain text when the output is a file or `docker logs`, colors on a terminal
    let colors = std::io::IsTerminal::is_terminal(&std::io::stdout());
    tracing_subscriber::fmt().with_ansi(colors).with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let cfg = Config::from_env()?;
    let mut markets = Markets::load(&cfg.markets_file)?;
    markets.raise_min(cfg.min_trade_usd);
    let x = Arc::new(XApi::new(&cfg.x_base, cfg.x_credentials.clone(), cfg.x_bearer.as_ref().map(|b| b.0.clone()))?);
    let bot_user_id = bot_account(&x, &cfg).await?;
    let symbols: Vec<&str> = Market::ALL.iter().map(|m| m.symbol()).collect();
    let prices = PriceBook::spawn(cfg.network, &symbols);
    let master = Arc::new(MasterKey::from_hex(&cfg.master_key.0)?);
    let users = Arc::new(Users::open(&cfg.users_file, &cfg.audit_file)?);
    let fee_rate = cfg.fee.as_ref().map(|f| f.rate_f64());
    // one PopDEX request budget for this IP, shared by onboarding and every user's venue
    let budget = shared_budget(700);
    let rest = RestClient::new(cfg.network, budget.clone()).map_err(|e| e.to_string())?;
    let onboarding =
        Arc::new(Onboarding::new(users.clone(), master.clone(), rest, cfg.network, cfg.fee.clone(), &cfg.bot_handle, cfg.agent_days, cfg.linkers.clone()));
    let order_fee = cfg.fee.as_ref().map(|f| BuilderFee { builder: f.builder, rate: f.rate_fixed });
    let accounts = Arc::new(Accounts::new(cfg.exec_mode, cfg.network, prices, master, users.clone(), order_fee, fee_rate, cfg.paper_balance_usd, budget));
    // every ready user's venue is warm before the first mention is read
    let ready = accounts.sync(now_ms());
    let model = cfg.model_url.as_deref().map(|u| ModelClient::new(u, cfg.model_min_confidence)).transpose()?;
    let claims = ClaimLog::open(&cfg.state_file).map_err(|e| format!("{}: {e}", cfg.state_file.display()))?;
    let app = Arc::new(App {
        bot_handle: cfg.bot_handle.clone(),
        bot_user_id: bot_user_id.clone(),
        max_age_secs: cfg.max_age_secs,
        max_leverage: cfg.max_leverage,
        x: x.clone(),
        resolver: Resolver { model, max_trade_usd: cfg.max_trade_usd, max_leverage: cfg.max_leverage },
        accounts,
        onboarding: onboarding.clone(),
        markets,
        replier: Replier::new(cfg.reply_mode, x.clone()),
        claims: Mutex::new(claims),
        health: Mutex::new(Health::default()),
        // on start only the last REDART_MAX_AGE_SECS are read: nothing older is executed anyway
        since: Mutex::new(Since::Time(now_secs() - cfg.max_age_secs)),
        resume_at_ms: Mutex::new(0),
        queues: Mutex::new(Default::default()),
    });
    let shared = Arc::new(Shared {
        app: app.clone(),
        exec: if cfg.exec_mode == ExecMode::Live { "live" } else { "paper" },
        reply: if cfg.reply_mode == ReplyMode::Post { "post" } else { "log" },
        network: cfg.network.name(),
    });
    tracing::info!(
        "redart: @{} ({bot_user_id}) | mentions {} | exec {} on {} | replies {} | fee {} | min ${} | {} user(s), {ready} ready | site {}",
        cfg.bot_handle,
        match cfg.source {
            Source::Filtered => "Filtered Stream + catch-up search".to_string(),
            Source::Activity => format!("Activity API stream + poll every {} s", cfg.poll.as_secs_f64()),
            Source::Poll => format!("poll every {} s", cfg.poll.as_secs_f64()),
        },
        shared.exec,
        shared.network,
        shared.reply,
        cfg.fee.as_ref().map_or("none".to_string(), |f| format!("{} per fill", f.rate)),
        cfg.min_trade_usd,
        users.len(),
        cfg.public_url,
    );

    match (cfg.source, cfg.x_bearer.as_ref().map(|b| b.0.clone())) {
        (Source::Filtered, Some(bearer)) => {
            let book = Arc::new(RuleBook::new(&cfg.bot_handle));
            let authors = users.tradeable(now_ms(), fee_rate);
            let rules_for = match book.refresh(&x, &authors).await {
                Ok(_) => authors,
                Err(e) => {
                    tracing::error!("could not set the Filtered Stream rules ({e}); retrying within a minute, the catch-up search covers meanwhile");
                    vec!["(not set)".to_string()]
                }
            };
            let coverage = Arc::new(Mutex::new(Coverage::starting(now_secs() - cfg.max_age_secs)));
            spawn_follow_users(app.clone(), x.clone(), Some(book.clone()), rules_for);
            spawn_filtered(x.clone(), app.clone(), bearer, book.clone(), coverage.clone());
            spawn_catch_up(app.clone(), book, coverage, cfg.poll);
        }
        (Source::Activity, Some(bearer)) => {
            spawn_follow_users(app.clone(), x.clone(), None, vec![]);
            spawn_activity(x.clone(), app.clone(), bearer, bot_user_id.clone(), cfg.stream_replies);
            spawn_poll(app.clone(), cfg.poll);
        }
        _ => {
            spawn_follow_users(app.clone(), x.clone(), None, vec![]);
            spawn_poll(app.clone(), cfg.poll);
        }
    }

    let secret = match &cfg.session_secret {
        Some(s) => hex::decode(s.0.trim()).map_err(|_| "REDART_SESSION_SECRET is not hex".to_string())?,
        None => random_bytes::<32>()?.to_vec(),
    };
    let site_config = json!({
        "bot": cfg.bot_handle,
        "network": cfg.network.name(),
        "chain_id": cfg.network.chain_id(),
        "rpc": cfg.network.rpc_url(),
        "fee": cfg.fee.as_ref().map(|f| json!({"rate": f.rate, "builder": format!("{:#x}", f.builder)})),
        "min_trade_usd": cfg.min_trade_usd,
        "max_trade_usd": cfg.max_trade_usd,
        "max_leverage": cfg.max_leverage,
        "agent_days": cfg.agent_days,
        "exec": shared.exec,
    });
    let site = Arc::new(Site::new(onboarding, &secret, &cfg.public_url, site_config).trust_proxy(cfg.trust_proxy));
    let router = Router::new().route("/health", get(health)).with_state(shared).merge(web::router(site));
    let listener = tokio::net::TcpListener::bind(cfg.bind).await.map_err(|e| e.to_string())?;
    tracing::info!("site on {} (listening on {})", cfg.public_url, cfg.bind);
    // Nothing to switch off on the way out: both streams bill what they deliver, and with no
    // stream open nothing is delivered. Rules and subscriptions are reused on the next start.
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(shutdown()).await.map_err(|e| e.to_string())
}

/// Ctrl-C, or SIGTERM (what `docker stop` and systemd send).
async fn shutdown() {
    #[cfg(unix)]
    {
        let mut term = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("cannot listen for SIGTERM ({e}); Ctrl-C only");
                let _ = tokio::signal::ctrl_c().await;
                return;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutting down");
}
