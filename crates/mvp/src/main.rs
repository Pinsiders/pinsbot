//! `pinmaker-mvp`: takes mentions from the official X API only and runs each through the
//! pipeline. By default the Filtered Stream delivers only trade-like posts from allowed
//! authors (chatter is never read or billed), with a catch-up search after drops. Axum serves
//! one route, `GET /health`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use pinmaker_mvp::activity;
use pinmaker_mvp::config::{Config, ExecMode, ReplyMode, Source};
use pinmaker_mvp::filtered::{self, Coverage};
use pinmaker_mvp::markets::{Market, Markets};
use pinmaker_mvp::pipeline::{App, Health};
use pinmaker_mvp::prices::PriceBook;
use pinmaker_mvp::push::Link;
use pinmaker_mvp::reply::Replier;
use pinmaker_mvp::resolve::{ModelClient, Resolver};
use pinmaker_mvp::state::ClaimLog;
use pinmaker_mvp::venues::Venue;
use pinmaker_mvp::venues::popdex::{PopdexLive, PopdexPaper};
use pinmaker_mvp::xapi::{Since, XApi};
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
    }))
}

/// The bot's user id, from the keys themselves. Refuses to start when the keys belong to
/// another account than MVP_BOT_HANDLE (replies would come from the wrong account).
async fn bot_account(x: &XApi, cfg: &Config) -> Result<String, String> {
    let mut last = String::new();
    for attempt in 1..=3 {
        match x.me().await {
            Ok((id, username)) => {
                if !username.eq_ignore_ascii_case(&cfg.bot_handle) {
                    return Err(format!("the X keys belong to @{username}, not @{} (MVP_BOT_HANDLE)", cfg.bot_handle));
                }
                if cfg.bot_user_id.as_deref().is_some_and(|set| set != id) {
                    return Err(format!("MVP_BOT_USER_ID is not @{username}'s id ({id})"));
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
            tracing::warn!("could not check the X keys ({last}); using MVP_BOT_USER_ID {id}");
            Ok(id.clone())
        }
        None => Err(format!("could not read the bot account from the X keys ({last}); set MVP_BOT_USER_ID or check the keys")),
    }
}

fn now_secs() -> i64 {
    pinmaker_popdex::ws::now_ms() / 1000
}

/// Sends what a stream reads to its author's queue.
fn dispatcher(app: Arc<App>) -> tokio::sync::mpsc::Sender<pinmaker_mvp::mentions::MentionRef> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(1024);
    tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            drop(app.dispatch(m));
        }
    });
    tx
}

/// The Filtered Stream: the rules are set up in the background and retried every 30 s until
/// they work; the catch-up search covers meanwhile.
fn spawn_filtered(x: Arc<XApi>, app: Arc<App>, bearer: String, queries: Vec<String>, coverage: Arc<Mutex<Coverage>>) {
    tokio::spawn(async move {
        let ids = loop {
            match filtered::sync(&x, &queries).await {
                Ok(ids) => break ids,
                Err(e) => {
                    tracing::error!("could not set the Filtered Stream rules ({e}); retrying in 30 s, the catch-up search covers meanwhile");
                    tokio::time::sleep(Duration::from_secs(30)).await;
                }
            }
        };
        tracing::info!("{} Filtered Stream rule(s) for {} allowed author(s)", ids.len(), app.allowed_authors.len());
        let tx = dispatcher(app.clone());
        let why = filtered::run(&x, &bearer, ids, tx, move |link| {
            app.health.lock().expect("health lock").stream_connected = link == Link::Up;
            coverage.lock().expect("coverage lock").link(link, now_secs());
        })
        .await;
        tracing::error!("filtered stream stopped ({why:?}); the catch-up search keeps running");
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
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let cfg = Config::from_env()?;
    let markets = Markets::load(&cfg.markets_file)?;
    let x = Arc::new(XApi::new(&cfg.x_base, cfg.x_credentials.clone(), cfg.x_bearer.clone())?);
    let bot_user_id = bot_account(&x, &cfg).await?;
    let symbols: Vec<&str> = Market::ALL.iter().map(|m| m.symbol()).collect();
    let prices = PriceBook::spawn(cfg.network, &symbols);
    let popdex: Arc<dyn Venue> = match cfg.exec_mode {
        ExecMode::Paper => Arc::new(PopdexPaper::new(prices, cfg.paper_balance_usd)),
        ExecMode::Live => {
            let account = cfg.popdex_account.ok_or("POPDEX_ACCOUNT is not set")?;
            let key = cfg.popdex_agent_key.as_deref().ok_or("POPDEX_AGENT_KEY is not set")?;
            Arc::new(PopdexLive::new(cfg.network, account, key, prices)?)
        }
    };
    let model = cfg.model_url.as_deref().map(|u| ModelClient::new(u, cfg.model_min_confidence)).transpose()?;
    let claims = ClaimLog::open(&cfg.state_file).map_err(|e| format!("{}: {e}", cfg.state_file.display()))?;
    let app = Arc::new(App {
        bot_handle: cfg.bot_handle.clone(),
        bot_user_id: bot_user_id.clone(),
        allowed_authors: cfg.allowed_authors.iter().cloned().collect::<HashSet<_>>(),
        max_age_secs: cfg.max_age_secs,
        max_leverage: cfg.max_leverage,
        x: x.clone(),
        resolver: Resolver { model, max_trade_usd: cfg.max_trade_usd, max_leverage: cfg.max_leverage },
        popdex,
        markets,
        replier: Replier::new(cfg.reply_mode, x.clone()),
        claims: Mutex::new(claims),
        health: Mutex::new(Health::default()),
        // on start only the last MVP_MAX_AGE_SECS are read: nothing older is executed anyway
        since: Mutex::new(Since::Time(pinmaker_popdex::ws::now_ms() / 1000 - cfg.max_age_secs)),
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
        "pinmaker-mvp: @{} ({bot_user_id}) | mentions {} | exec {} on {} | replies {} | {} allowed author(s) | model {}",
        cfg.bot_handle,
        match cfg.source {
            Source::Filtered => "Filtered Stream (trades from allowed authors only) + catch-up search".to_string(),
            Source::Activity => format!("Activity API stream + poll every {} s", cfg.poll.as_secs_f64()),
            Source::Poll => format!("poll every {} s", cfg.poll.as_secs_f64()),
        },
        shared.exec,
        shared.network,
        shared.reply,
        cfg.allowed_authors.len(),
        if cfg.model_url.is_some() { "on" } else { "off" }
    );

    match (cfg.source, cfg.x_bearer.clone()) {
        (Source::Filtered, Some(bearer)) => {
            let mut authors: Vec<String> = cfg.allowed_authors.iter().cloned().collect();
            authors.sort();
            let queries = filtered::rules(&cfg.bot_handle, &authors)?;
            let coverage = Arc::new(Mutex::new(Coverage::starting(now_secs() - cfg.max_age_secs)));
            spawn_filtered(x.clone(), app.clone(), bearer, queries.clone(), coverage.clone());
            // X allows 450 recent searches per 15 minutes per app: one every 2 s, and a round
            // runs one search per rule
            let every = cfg.poll.max(Duration::from_secs(2 * queries.len() as u64));
            let a = app.clone();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(every);
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tick.tick().await;
                    let round = now_secs();
                    let Some(from) = coverage.lock().expect("coverage lock").pending(round) else { continue };
                    if a.catch_up(&queries, from).await.is_ok() {
                        coverage.lock().expect("coverage lock").searched(round);
                    }
                }
            });
        }
        (Source::Activity, Some(bearer)) => {
            spawn_activity(x.clone(), app.clone(), bearer, bot_user_id.clone(), cfg.stream_replies);
            spawn_poll(app.clone(), cfg.poll);
        }
        _ => spawn_poll(app.clone(), cfg.poll),
    }

    let router = Router::new().route("/health", get(health)).with_state(shared);
    let listener = tokio::net::TcpListener::bind(cfg.bind).await.map_err(|e| e.to_string())?;
    tracing::info!("health on http://{}/health", cfg.bind);
    // Nothing to switch off on the way out: both streams bill what they deliver, and with no
    // stream open nothing is delivered. Rules and subscriptions are reused on the next start.
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| e.to_string())
}
