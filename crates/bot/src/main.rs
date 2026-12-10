//! `bot` (PINS): users link their X account and wallet on the site, and each trade posted on X
//! runs on the poster's own PopDEX account through their own agent, with PINS's Builder fee.
//! Mentions come from the official X API only: by default the Filtered Stream, which delivers
//! every mention of the bot from ready users (strangers are never read or billed), with a
//! catch-up search after drops. PopDEX is reached over REST and RPC only. Axum serves the
//! site, its API and `GET /health`.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use bot::accounts::{Accounts, PopdexSide};
use bot::activity;
use bot::config::{Config, ExecMode, ReplyMode, Source};
use bot::crypto::{MasterKey, random_bytes};
use bot::filtered::{self, Coverage, RuleBook};
use bot::markets::Markets;
use bot::mentions::MentionRef;
use bot::onboarding::Onboarding;
use bot::pipeline::{App, Health};
use bot::prices::PriceBook;
use bot::push::Link;
use bot::reply::Replier;
use bot::resolve::{ModelClient, Resolver};
use bot::state::ClaimLog;
use bot::users::Users;
use bot::web::{self, Site};
use bot::xapi::{Since, XApi};
use bot::xlogin::{self, XLogin};
use bot_popdex::calls::BuilderFee;
use bot_popdex::rest::{RestClient, shared_budget};
use serde_json::{Value, json};

struct Shared {
    app: Arc<App>,
    /// `BOT_ADMIN_TOKEN`, for `POST /admin/unblock`.
    admin_token: Option<String>,
    exec: &'static str,
    reply: &'static str,
    network: &'static str,
}

#[derive(serde::Deserialize)]
struct Unblock {
    /// The user's X handle (with or without @) or X id.
    x: String,
}

/// Equal without leaking where they differ through timing.
fn same_secret(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `POST /admin/unblock {"x": "handle"}` with `authorization: Bearer <BOT_ADMIN_TOKEN>`: clears
/// a blocked user's strikes and lets them trade again. Only on the server's own port: the
/// reverse proxy forwards `/api` alone, so this is reached from the server itself
/// (`docker compose exec server curl ...`).
async fn admin_unblock(State(s): State<Arc<Shared>>, headers: HeaderMap, Json(b): Json<Unblock>) -> (StatusCode, Json<Value>) {
    let Some(token) = s.admin_token.as_deref() else {
        return (StatusCode::NOT_FOUND, Json(json!({"error": "the admin endpoint is off: set BOT_ADMIN_TOKEN"})));
    };
    let given = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    if !same_secret(given.as_bytes(), token.as_bytes()) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "wrong admin token"})));
    }
    match s.app.accounts.users.unblock(&b.x, now_ms()) {
        Ok(u) => {
            // the stream rules and the warm venues follow at once
            s.app.onboarding.changed.notify_one();
            tracing::info!("admin unblocked @{}", u.x.as_ref().map_or("", |x| x.handle.as_str()));
            (StatusCode::OK, Json(json!({"unblocked": true, "wallet": u.wallet, "x": u.x.map(|x| x.handle)})))
        }
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({"error": e}))),
    }
}

#[derive(serde::Deserialize)]
struct MakeStop {
    /// The user's numeric X id.
    x_id: String,
}

/// `POST /admin/make-stop {"x_id": "123"}` with the admin token: ends that user's market making
/// as their own `make stop` would, and posts its reply under the post that started it. For a
/// user who cannot post (the owner's call on 2026-12-09). Same reach as `/admin/unblock`.
async fn admin_make_stop(State(s): State<Arc<Shared>>, headers: HeaderMap, Json(b): Json<MakeStop>) -> (StatusCode, Json<Value>) {
    let Some(token) = s.admin_token.as_deref() else {
        return (StatusCode::NOT_FOUND, Json(json!({"error": "the admin endpoint is off: set BOT_ADMIN_TOKEN"})));
    };
    let given = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    if !same_secret(given.as_bytes(), token.as_bytes()) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "wrong admin token"})));
    }
    match s.app.stop_run(b.x_id.trim()).await {
        Ok(Some(text)) => {
            tracing::info!("admin stopped the market making of {}", b.x_id);
            (StatusCode::OK, Json(json!({"stopped": true, "reply": text})))
        }
        Ok(None) => (StatusCode::NOT_FOUND, Json(json!({"error": "no market making runs for that user"}))),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))),
    }
}

async fn health(State(s): State<Arc<Shared>>) -> Json<Value> {
    let h: Health = s.app.health.lock().expect("health lock").clone();
    Json(json!({
        "ok": h.last_error.is_none(), "exec": s.exec, "reply": s.reply, "network": s.network,
        "stream_connected": h.stream_connected, "last_poll_ms": h.last_poll_ms, "last_error": h.last_error,
        "handled": h.handled, "last_handle_ms": h.last_handle_ms,
        "users": s.app.accounts.users.len(), "ready_users": s.app.accounts.ready(),
        "version": bot::release::Release::current().json(),
    }))
}

/// The bot's user id, from the keys themselves. Refuses to start when the keys belong to
/// another account than THE_BOT_HANDLE (replies would come from the wrong account).
async fn bot_account(x: &XApi, cfg: &Config) -> Result<String, String> {
    let mut last = String::new();
    for attempt in 1..=3 {
        match x.me().await {
            Ok((id, username)) => {
                if !username.eq_ignore_ascii_case(&cfg.bot_handle) {
                    return Err(format!("the X keys belong to @{username}, not @{} (THE_BOT_HANDLE)", cfg.bot_handle));
                }
                if cfg.bot_user_id.as_deref().is_some_and(|set| set != id) {
                    return Err(format!("THE_BOT_USER_ID is not @{username}'s id ({id})"));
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
            tracing::warn!("could not check the X keys ({last}); using THE_BOT_USER_ID {id}");
            Ok(id.clone())
        }
        None => Err(format!("could not read the bot account from the X keys ({last}); set THE_BOT_USER_ID or check the keys")),
    }
}

fn now_ms() -> i64 {
    bot_popdex::ws::now_ms()
}

fn now_secs() -> i64 {
    now_ms() / 1000
}

/// Sends what a stream reads to the trade queue (`lanes.rs`).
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
        let terms = *app.accounts.terms();
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        let mut rules_ok = true;
        loop {
            tokio::select! {
                _ = changed.notified() => tokio::time::sleep(Duration::from_millis(300)).await,
                _ = tick.tick() => {}
            }
            let ready = app.accounts.sync(now_ms());
            let Some(book) = &book else { continue };
            let mut authors = app.accounts.users.tradeable(now_ms(), &terms);
            authors.retain(|a| app.onboarding.allowed(a));
            if rules_ok && authors == rules_for {
                continue;
            }
            match book.refresh(&x, &authors).await {
                Ok((n, added)) => {
                    rules_ok = true;
                    rules_for = authors;
                    tracing::info!("{n} Filtered Stream rule(s), {ready} user(s) ready to trade");
                    if !added.is_empty() {
                        catch_up_new(app.clone(), book.clone(), added);
                    }
                }
                Err(e) => {
                    rules_ok = false;
                    tracing::error!("could not update the Filtered Stream rules ({e}); retrying within a minute");
                }
            }
        }
    });
}

/// One search for authors just added to the rules, once X can show their posts: a trade
/// posted while X applied the new rule is not lost.
fn catch_up_new(app: Arc<App>, book: Arc<RuleBook>, added: Vec<String>) {
    let from = now_secs() - 60;
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(filtered::SEARCH_LAG_SECS as u64 + 5)).await;
        let queries = book.queries_for(&added);
        match app.catch_up(&queries, from).await {
            Ok(n) => tracing::info!("searched {} new user(s) once: {n} trade(s) found", added.len()),
            Err(e) => tracing::warn!("search for new users failed ({e}); the stream covers them from now on"),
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

/// The catch-up search: over a gap (the start, a drop), and as a safety net while the stream
/// is up, every round, so a post the stream never delivers is still traded within about a
/// minute. X allows 450 recent searches per 15 minutes per app (one every 2 s), and a round
/// runs one per rule.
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

/// How often each exchange's market list is read again (a listing change needs no restart).
const CATALOG_EVERY: Duration = Duration::from_secs(3_600);
/// The wait before trying again after a failed read.
const CATALOG_RETRY: Duration = Duration::from_secs(10);

/// Loads every futures market PopDEX lists (symbols and every page of leverage tiers),
/// retrying every 10 s until it works, then again every hour; a failed refresh keeps the last
/// good list. Its tickers are pushed (and read as a backstop) into the price book once the list
/// is known.
fn spawn_popdex_markets(rest: RestClient, network: bot_popdex::Network, markets: Arc<Markets>, prices: PriceBook) {
    tokio::spawn(async move {
        let mut polling = false;
        loop {
            let read = async { Ok::<_, String>((rest.symbols().await.map_err(|e| e.to_string())?, rest.futures_tiers().await.map_err(|e| e.to_string())?)) };
            let wait = match read.await.and_then(|(symbols, tiers)| Markets::parse(&symbols, &tiers)) {
                Ok(list) => {
                    let n = markets.set(list);
                    tracing::info!("PopDEX {}: {n} market(s) listed", network.name());
                    if !polling {
                        // every market's ticker pushed; the REST read takes over while the push
                        // is down, and backs it up once a minute
                        let listed = markets.clone();
                        prices.follow_popdex(network.ws_url(), Arc::new(move || listed.symbols()));
                        prices.poll_popdex(rest.clone());
                        polling = true;
                    }
                    CATALOG_EVERY
                }
                Err(e) => {
                    tracing::warn!("could not read PopDEX's markets ({e}); keeping the last list, retrying in 10 s");
                    CATALOG_RETRY
                }
            };
            tokio::time::sleep(wait).await;
        }
    });
}

#[tokio::main]
async fn main() -> Result<(), String> {
    // plain text when the output is a file or `docker logs`, colors on a terminal
    let colors = std::io::IsTerminal::is_terminal(&std::io::stdout());
    tracing_subscriber::fmt().with_ansi(colors).with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let cfg = Config::from_env()?;
    // every market each exchange lists, read from its API in the background
    let markets = Arc::new(Markets::new(cfg.min_trade_usd));
    let x = Arc::new(XApi::new(&cfg.x_base, cfg.x_credentials.clone(), cfg.x_bearer.as_ref().map(|b| b.0.clone()))?);
    let bot_user_id = bot_account(&x, &cfg).await?;
    let prices = PriceBook::new("PopDEX");
    let master = Arc::new(MasterKey::from_hex(&cfg.master_key.0)?);
    // during a deploy the previous server may still be stopping: take the store over when it lets go
    let users = Arc::new(Users::open_when_free(&cfg.users_file, &cfg.audit_file, Duration::from_secs(60))?);
    // one PopDEX request budget for this IP, shared by onboarding and every user's venue;
    // background reads (the ticker poll, the limit watcher, market making) give way at 7/12 of
    // it (700 of PopDEX's usual 1,200)
    let budget = shared_budget(cfg.popdex_weight_limit * 7 / 12);
    // PopDEX's weight in use, once a minute: the most it reported in that minute, for capacity
    {
        let budget = budget.clone();
        let limit = cfg.popdex_weight_limit;
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            tick.tick().await;
            loop {
                tick.tick().await;
                let (last, max) = {
                    let mut b = budget.lock().expect("budget lock");
                    let seen = (b.last_used, b.max_used);
                    b.max_used = 0;
                    seen
                };
                tracing::info!("PopDEX weight: at most {max} of {limit} in the last minute (last read {})", last.map_or("none".into(), |l| l.to_string()));
            }
        });
    }
    // and one HTTP/2 client for all of PopDEX: the ticker poll every 2 s keeps its connection
    // warm for every user's trades
    let popdex_http = bot_popdex::rest::http_client().map_err(|e| e.to_string())?;
    let rest = RestClient::with_http(cfg.network.rest_url(), budget.clone(), popdex_http.clone());
    spawn_popdex_markets(rest.clone(), cfg.network, markets.clone(), prices.clone());
    let onboarding = Onboarding::new(users.clone(), master.clone(), rest, cfg.network, cfg.fee.clone(), &cfg.bot_handle, cfg.agent_days, cfg.linkers.clone());
    let onboarding = Arc::new(onboarding);
    let order_fee = cfg.fee.as_ref().map(|f| BuilderFee { builder: f.builder, rate: f.rate_fixed });
    // market making's own, lower Builder fee (0.002% unless BOT_MAKER_BUILDER_FEE sets another)
    let maker_fee = cfg.maker_fee.as_ref().map(|f| BuilderFee { builder: f.builder, rate: f.rate_fixed });
    let popdex_side = PopdexSide { network: cfg.network, markets, prices, fee: order_fee, maker_fee, budget, http: popdex_http };
    let accounts = Arc::new(Accounts::new(cfg.exec_mode, master, users.clone(), onboarding.terms(), cfg.paper_balance_usd, popdex_side));
    // every ready user's venue is warm before the first mention is read
    let ready = accounts.sync(now_ms());
    let model = cfg.model_url.as_deref().map(|u| ModelClient::new(u, cfg.model_min_confidence)).transpose()?;
    let claims = ClaimLog::open(&cfg.state_file).map_err(|e| format!("{}: {e}", cfg.state_file.display()))?;
    // the limit orders followed, kept beside the users store (`watch.rs`)
    let watch = bot::watch::Watch::open(&cfg.users_file.with_file_name("limits.json"))?;
    // and the market making runs (`maker.rs`)
    let makers = bot::maker::Makers::open(&cfg.users_file.with_file_name("makers.json"), cfg.maker.clone())?;
    if !cfg.maker.on && !makers.is_empty() {
        tracing::warn!("BOT_MAKER is off, but {} market making run(s) are kept: they go on; make start is refused", makers.len());
    }
    // live prices for market making over WebSockets, and the fills of its wallets (`signals.rs`)
    let signals = Arc::new(bot::signals::Signals::new());
    let mm_push = if cfg.maker.on || !makers.is_empty() {
        bot_popdex::ws::init_tls();
        let mut markets: Vec<String> = cfg.maker.markets.clone();
        for user in makers.users() {
            for leg in makers.legs(&user) {
                if !markets.contains(&leg.market) {
                    markets.push(leg.market);
                }
            }
        }
        bot::signals::spawn(signals.clone(), cfg.network, &markets);
        tracing::info!("market making prices: PopDEX's book and outside references for {}", markets.join(", "));
        if cfg.exec_mode == ExecMode::Live { bot::signals::Push::spawn(cfg.network) } else { Arc::new(bot::signals::Push::off()) }
    } else {
        Arc::new(bot::signals::Push::off())
    };
    let app = Arc::new(App {
        bot_handle: cfg.bot_handle.clone(),
        bot_user_id: bot_user_id.clone(),
        max_age_secs: cfg.max_age_secs,
        fee_room: cfg.fee.as_ref().and_then(|f| f.rate.parse::<f64>().ok()).unwrap_or(0.0) + bot::resolve::TAKER_FEE_ROOM,
        x: x.clone(),
        resolver: Resolver { model },
        accounts,
        onboarding: onboarding.clone(),
        replier: Replier::new(cfg.reply_mode, x.clone()),
        claims: Mutex::new(claims),
        health: Mutex::new(Health::default()),
        // on start only the last BOT_MAX_AGE_SECS are read: nothing older is executed anyway
        since: Mutex::new(Since::Time(now_secs() - cfg.max_age_secs)),
        resume_at_ms: Mutex::new(0),
        lanes: Default::default(),
        watch,
        makers,
        signals,
        mm_push,
    });
    // the workers and the limit watcher, now: orders kept from before a restart are followed
    // before any new post arrives
    if !app.watch.is_empty() {
        tracing::info!("following {} limit order(s) kept from before", app.watch.len());
    }
    if !app.makers.is_empty() {
        tracing::info!("market making for {} user(s) kept from before", app.makers.users().len());
        // each kept leg's figures as this process takes it over: the baseline to measure from
        for user in app.makers.users() {
            for r in app.makers.legs(&user) {
                tracing::info!(
                    "kept leg {}: fills {} traded {:.2} fees {:.4} price_pnl {:.4} inventory {} avg_entry {} last_mid {} quote {}",
                    r.key(),
                    r.fills,
                    r.traded_usd,
                    r.fees_usd,
                    r.price_pnl,
                    r.inventory,
                    r.avg_entry,
                    r.last_mid,
                    r.quote_usd
                );
            }
        }
    }
    app.start_workers();
    let shared = Arc::new(Shared {
        app: app.clone(),
        admin_token: cfg.admin_token.as_ref().map(|t| t.0.clone()),
        exec: if cfg.exec_mode == ExecMode::Live { "live" } else { "paper" },
        reply: if cfg.reply_mode == ReplyMode::Post { "post" } else { "log" },
        network: cfg.network.name(),
    });
    let release = bot::release::Release::current();
    tracing::info!("PINS {} (server {}, commit {})", release.app, release.server, release.commit);
    tracing::info!(
        "PINS: @{} ({bot_user_id}) | mentions {} | exec {} on PopDEX {} | replies {} | fee {} | min ${} | {} user(s), {ready} ready | site {}",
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
            let mut authors = users.tradeable(now_ms(), app.accounts.terms());
            authors.retain(|a| app.onboarding.allowed(a));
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
        Some(s) => hex::decode(s.0.trim()).map_err(|_| "BOT_SESSION_SECRET is not hex".to_string())?,
        None => random_bytes::<32>()?.to_vec(),
    };
    let site_config = json!({
        "bot": cfg.bot_handle,
        "network": cfg.network.name(),
        "chain_id": cfg.network.chain_id(),
        "rpc": cfg.network.rpc_url(),
        "fee": cfg.fee.as_ref().map(|f| json!({"rate": f.rate, "builder": format!("{:#x}", f.builder)})),
        "min_trade_usd": cfg.min_trade_usd,
        "agent_days": cfg.agent_days,
        "exec": shared.exec,
        "default_venue": app.accounts.terms().default_venue().name(),
        // the codes the parser reads, so the site's tables can never drift from it
        "codes": bot::codes::site_tables(),
        "strikes_to_block": bot::users::STRIKES_TO_BLOCK,
        "admin": cfg.admin_handle,
        // what is live: this server's version, the app release it shipped in, its commit
        "version": bot::release::Release::current().json(),
    });
    let x_login = Arc::new(XLogin::new(&cfg.x_base, xlogin::AUTHORIZE_URL, &cfg.x_client_id, &cfg.x_client_secret.0)?);
    for url in std::iter::once(&cfg.public_url).chain(&cfg.also_urls) {
        tracing::info!("Connect X returns to {url}/api/x/callback on {url} (register it as a callback URL in the X app)");
    }
    let site = Arc::new(Site::new(onboarding, x_login, &secret, &cfg.public_url, site_config).also_at(&cfg.also_urls).trust_proxy(cfg.trust_proxy));
    let router = Router::new()
        .route("/health", get(health))
        .route("/admin/unblock", post(admin_unblock))
        .route("/admin/make-stop", post(admin_make_stop))
        .with_state(shared)
        .merge(web::router(site));
    let listener = tokio::net::TcpListener::bind(cfg.bind).await.map_err(|e| e.to_string())?;
    tracing::info!("site on {} (listening on {})", cfg.public_url, cfg.bind);
    // Nothing to switch off on the way out: both streams bill what they deliver, and with no
    // stream open nothing is delivered. Rules and subscriptions are reused on the next start.
    let served =
        axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(shutdown()).await.map_err(|e| e.to_string());
    // trades already taken and replies already queued finish before the process exits,
    // within the 27 s Kubernetes gives a stopping pod (deploy/k3s/pins.yaml)
    app.drain(Duration::from_secs(20)).await;
    served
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

#[cfg(test)]
mod tests {
    use super::same_secret;

    #[test]
    fn the_admin_token_must_match_exactly() {
        assert!(same_secret(b"s3cret-token", b"s3cret-token"));
        assert!(!same_secret(b"s3cret-token", b"s3cret-tokem"));
        assert!(!same_secret(b"s3cret", b"s3cret-token"), "a prefix is not enough");
        assert!(!same_secret(b"", b"s3cret"));
    }
}
