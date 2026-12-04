//! `pinmaker-mvp`: polls twitterapi.io for mentions and runs each through the pipeline.
//! Axum serves one route, `GET /health`, for the operator.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use pinmaker_mvp::config::{Config, ExecMode};
use pinmaker_mvp::fx::FxClient;
use pinmaker_mvp::markets::{Market, Markets};
use pinmaker_mvp::mentions::MentionFeed;
use pinmaker_mvp::pipeline::{App, Health};
use pinmaker_mvp::prices::PriceBook;
use pinmaker_mvp::reply::Replier;
use pinmaker_mvp::resolve::{ModelClient, Resolver};
use pinmaker_mvp::state::ClaimLog;
use pinmaker_mvp::venues::Venue;
use pinmaker_mvp::venues::popdex::{PopdexLive, PopdexPaper};
use serde_json::{Value, json};

struct Shared {
    app: Arc<App>,
    exec: &'static str,
    reply: &'static str,
    network: &'static str,
}

async fn health(State(s): State<Arc<Shared>>) -> Json<Value> {
    let h: Health = s.app.health.lock().expect("health lock").clone();
    Json(
        json!({"ok": h.last_error.is_none(), "exec": s.exec, "reply": s.reply, "network": s.network, "last_poll_ms": h.last_poll_ms, "last_error": h.last_error, "handled": h.handled}),
    )
}

#[tokio::main]
async fn main() -> Result<(), String> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let cfg = Config::from_env()?;
    let markets = Markets::load(&cfg.markets_file)?;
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
        bot_user_id: cfg.bot_user_id.clone(),
        allowed_authors: cfg.allowed_authors.iter().cloned().collect::<HashSet<_>>(),
        max_age_secs: cfg.max_age_secs,
        max_leverage: cfg.max_leverage,
        mentions: MentionFeed::new(&cfg.twitterapi_base, &cfg.twitterapi_key, &cfg.bot_handle)?,
        fx: FxClient::new(&cfg.fx_base)?,
        resolver: Resolver { model, max_trade_usd: cfg.max_trade_usd, max_leverage: cfg.max_leverage },
        popdex,
        markets,
        replier: Replier::new(cfg.reply_mode, &cfg.x_base, cfg.x_credentials.clone())?,
        claims: Mutex::new(claims),
        health: Mutex::new(Health::default()),
        // on start only the last MVP_MAX_AGE_SECS are read: nothing older is executed anyway
        since_secs: Mutex::new(pinmaker_popdex::ws::now_ms() / 1000 - cfg.max_age_secs),
    });
    let shared = Arc::new(Shared {
        app: app.clone(),
        exec: if cfg.exec_mode == ExecMode::Live { "live" } else { "paper" },
        reply: if cfg.reply_mode == pinmaker_mvp::config::ReplyMode::Post { "post" } else { "log" },
        network: cfg.network.name(),
    });
    tracing::info!(
        "pinmaker-mvp: @{} | exec {} on {} | replies {} | {} allowed author(s) | model {}",
        cfg.bot_handle,
        shared.exec,
        shared.network,
        shared.reply,
        cfg.allowed_authors.len(),
        if cfg.model_url.is_some() { "on" } else { "off" }
    );

    let poll = cfg.poll;
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(poll);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            app.poll_once().await;
        }
    });

    let router = Router::new().route("/health", get(health)).with_state(shared);
    let listener = tokio::net::TcpListener::bind(cfg.bind).await.map_err(|e| e.to_string())?;
    tracing::info!("health on http://{}/health", cfg.bind);
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| e.to_string())
}
