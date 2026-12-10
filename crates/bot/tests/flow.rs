//! The MVP flow end to end against a stand-in for the X API (which re-checks every OAuth
//! signature and Bearer token, and streams events in chunks), PopDEX's REST and the model
//! sidecar, with paper execution on fixed prices. Every trader is a user who finished
//! onboarding: X linked, their own PopDEX agent sealed and active, the Builder fee
//! authorized.

use std::collections::{HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::{Address, Bytes};
use alloy_signer::SignerSync;
use alloy_signer_local::PrivateKeySigner;
use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bot::accounts::{Accounts, PopdexSide};
use bot::activity;
use bot::command::Exchange;
use bot::config::{ExecMode, ReplyMode};
use bot::crypto::{MasterKey, agent_aad};
use bot::filtered::{self, RuleBook};
use bot::maker::key;
use bot::markets::{Market, MarketInfo, Markets};
use bot::mentions::{MentionRef, SNOWFLAKE_EPOCH_MS, format_time, parse_time, snowflake_secs};
use bot::oauth1::{self, Credentials};
use bot::onboarding::{Fee, Linkers, Onboarding};
use bot::pipeline::{App, Health};
use bot::prices::PriceBook;
use bot::push::{Link, Stop};
use bot::reply::Replier;
use bot::resolve::{ModelClient, Resolver};
use bot::state::ClaimLog;
use bot::users::{Agent, AgentStatus, Users, XLink};
use bot::venues::paper::Paper;
use bot::venues::{Fill, Spec, Venue};
use bot::web::{self, Site};
use bot::xapi::{Since, XApi};
use bot_popdex::Network;
use bot_popdex::calls::BuilderFee;
use bot_popdex::eip712::{self, UserAction};
use bot_popdex::fixed::dec_to_u256;
use bot_popdex::rest::{RestClient, shared_budget};
use serde_json::{Value, json};

const BOT: &str = "7";
const ANA: &str = "111";
const STRANGER: &str = "999";
const BEARER: &str = "app-token";
const BUILDER: &str = "0x00000000000000000000000000000000000b0b0b";
const MASTER: [u8; 32] = [7; 32];

fn fee() -> Fee {
    Fee { builder: BUILDER.parse().unwrap(), rate: "0.001".into(), rate_fixed: dec_to_u256("0.001").unwrap() }
}

/// PopDEX's catalog for the four markets a post can name (specs as PopDEX lists them).
fn popdex_markets() -> Markets {
    let m = |t: &str, symbol: &str, id: u16, tick: f64, lot: f64, lev: u32| MarketInfo {
        market: Market::new(t),
        symbol: symbol.into(),
        symbol_id: id,
        tick,
        lot,
        min_qty: lot,
        min_notional: 10.0,
        max_leverage: lev,
        default_leverage: 20,
    };
    let markets = Markets::new(15.0);
    markets.set(vec![
        m("BTC", "BTCUSDT", 20000, 1.0, 0.0001, 100),
        m("ETH", "ETHUSDT", 20001, 0.1, 0.001, 100),
        m("US500", "US500USDT", 21005, 0.1, 0.0001, 20),
        m("TECH100", "TECH100USDT", 21006, 1.0, 0.0001, 20),
    ]);
    markets
}

fn wallet_of(x_user_id: &str) -> String {
    format!("0x{x_user_id:0>40}")
}

fn creds() -> Credentials {
    Credentials { consumer_key: "ck".into(), consumer_secret: "cs".into(), token: "7-tok".into(), token_secret: "ts".into() }
}

fn now_secs() -> i64 {
    bot_popdex::ws::now_ms() / 1000
}

#[derive(Default)]
struct Mock {
    base: String,
    /// (id, author, text) as X serves them
    posts: Vec<(String, String, String)>,
    replies: Vec<(String, String)>,
    /// how long X takes to post a reply, and when each one was posted
    reply_delay: Duration,
    reply_times: Vec<std::time::Instant>,
    /// the query of every mentions read
    mention_reads: Vec<HashMap<String, String>>,
    rate_limited: bool,
    post_reads: usize,
    /// (post id, text) `GET /2/tweets/:id` returns instead of the stored text
    post_override: Option<(String, String)>,
    model: HashMap<String, (String, f64)>,
    model_calls: usize,
    subscriptions: Vec<Value>,
    subscribe_calls: usize,
    /// one entry per stream connection: the chunks it sends, then it ends; a connection with
    /// nothing scripted is refused with 401
    stream_script: VecDeque<Vec<String>>,
    stream_queries: Vec<HashMap<String, String>>,
    /// Filtered Stream rules: (id, value, tag)
    rules: Vec<(String, String, Option<String>)>,
    rule_changes: Vec<Value>,
    filtered_script: VecDeque<Vec<String>>,
    filtered_queries: Vec<HashMap<String, String>>,
    searches: Vec<HashMap<String, String>>,
    /// posts recent search returned, and so billed
    search_returned: usize,
    /// PopDEX REST: agents and authorized Builders per wallet
    pd_agents: HashMap<String, Vec<Value>>,
    pd_builders: HashMap<String, Vec<Value>>,
    /// "Connect X": the PKCE challenge and redirect the next token exchange must match
    oauth: Option<(String, String)>,
    revoked: Vec<String>,
}

type S = Arc<Mutex<Mock>>;

fn signed(m: &Mock, method: &str, path: &str, query: &[(String, String)], headers: &HeaderMap) -> bool {
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
    oauth1::verify(&creds(), method, &format!("{}{path}", m.base), query, auth)
}

fn bearer(headers: &HeaderMap) -> bool {
    headers.get("authorization").and_then(|v| v.to_str().ok()) == Some(&format!("Bearer {BEARER}"))
}

fn unauthorized() -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({"title": "Unauthorized", "detail": "Unauthorized"}))).into_response()
}

fn post_json(id: &str, author: &str, text: &str) -> Value {
    json!({"id": id, "text": text, "author_id": author, "created_at": format_time(snowflake_secs(id).unwrap_or(0)), "edit_history_tweet_ids": [id]})
}

async fn mentions(State(s): State<S>, UrlPath(user): UrlPath<String>, headers: HeaderMap, Query(q): Query<Vec<(String, String)>>) -> Response {
    let mut m = s.lock().unwrap();
    if !signed(&m, "GET", &format!("/2/users/{user}/mentions"), &q, &headers) {
        return unauthorized();
    }
    let q: HashMap<String, String> = q.into_iter().collect();
    m.mention_reads.push(q.clone());
    if m.rate_limited {
        let reset = (now_secs() + 60).to_string();
        return (StatusCode::TOO_MANY_REQUESTS, [("x-rate-limit-reset", reset)], Json(json!({"title": "Too Many Requests"}))).into_response();
    }
    assert_eq!(user, BOT);
    assert!(q["tweet.fields"].contains("note_tweet"), "the full text of long posts is asked for");
    let since_id: Option<u64> = q.get("since_id").map(|v| v.parse().unwrap());
    let start = q.get("start_time").map(|t| parse_time(t).unwrap());
    let fresh: Vec<&(String, String, String)> = m
        .posts
        .iter()
        .rev()
        .filter(|(id, _, _)| since_id.is_none_or(|s| id.parse::<u64>().unwrap() > s))
        .filter(|(id, _, _)| start.is_none_or(|t| snowflake_secs(id).unwrap() >= t))
        .collect();
    let data: Vec<Value> = fresh.iter().map(|(id, a, t)| post_json(id, a, t)).collect();
    let users: Vec<Value> = fresh.iter().map(|(_, a, _)| json!({"id": a, "username": format!("user{a}")})).collect();
    if data.is_empty() {
        return Json(json!({"meta": {"result_count": 0}})).into_response();
    }
    Json(json!({"data": data, "includes": {"users": users}, "meta": {"result_count": data.len()}})).into_response()
}

async fn read_post(State(s): State<S>, UrlPath(id): UrlPath<String>, headers: HeaderMap, Query(q): Query<Vec<(String, String)>>) -> Response {
    let mut m = s.lock().unwrap();
    if !signed(&m, "GET", &format!("/2/tweets/{id}"), &q, &headers) {
        return unauthorized();
    }
    m.post_reads += 1;
    let over = m.post_override.clone().filter(|(i, _)| *i == id);
    match m.posts.iter().find(|p| p.0 == id) {
        Some((id, a, t)) => {
            let t = over.map(|(_, t)| t).unwrap_or_else(|| t.clone());
            Json(json!({"data": post_json(id, a, &t), "includes": {"users": [{"id": a, "username": format!("user{a}")}]}})).into_response()
        }
        // X answers a missing post with 200 and only `errors`
        None => Json(json!({"errors": [{"title": "Not Found Error", "detail": format!("Could not find tweet with id: [{id}].")}]})).into_response(),
    }
}

async fn x_reply(State(s): State<S>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let delay = {
        let m = s.lock().unwrap();
        if !signed(&m, "POST", "/2/tweets", &[], &headers) {
            return unauthorized();
        }
        m.reply_delay
    };
    tokio::time::sleep(delay).await;
    let mut m = s.lock().unwrap();
    let to = body["reply"]["in_reply_to_tweet_id"].as_str().unwrap().to_string();
    m.replies.push((to, body["text"].as_str().unwrap().to_string()));
    m.reply_times.push(std::time::Instant::now());
    let id = format!("r{}", m.replies.len());
    Json(json!({"data": {"id": id, "text": body["text"]}})).into_response()
}

/// The form fields of an `application/x-www-form-urlencoded` body.
fn form(body: &str) -> HashMap<String, String> {
    body.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (oauth1::decode(k).unwrap(), oauth1::decode(v).unwrap())).collect()
}

const CLIENT_BASIC: &str = "Basic Y2lkOmNzZWNyZXQ="; // base64("cid:csecret")

async fn oauth_token(State(s): State<S>, headers: HeaderMap, body: String) -> Response {
    let m = s.lock().unwrap();
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(CLIENT_BASIC) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "unauthorized_client"}))).into_response();
    }
    let f = form(&body);
    let Some((challenge, redirect)) = m.oauth.clone() else { return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_request"}))).into_response() };
    let ok = f.get("grant_type").map(String::as_str) == Some("authorization_code")
        && f.get("code").map(String::as_str) == Some("good-code")
        && f.get("redirect_uri") == Some(&redirect)
        && f.get("code_verifier").is_some_and(|v| bot::xlogin::challenge(v) == challenge);
    if !ok {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "invalid_request", "error_description": "Value passed for the authorization code was invalid."})),
        )
            .into_response();
    }
    Json(json!({"token_type": "bearer", "expires_in": 7200, "access_token": "user-token", "scope": "tweet.read users.read"})).into_response()
}

async fn oauth_revoke(State(s): State<S>, headers: HeaderMap, body: String) -> Response {
    let mut m = s.lock().unwrap();
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(CLIENT_BASIC) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "unauthorized_client"}))).into_response();
    }
    m.revoked.push(form(&body).get("token").cloned().unwrap_or_default());
    Json(json!({"revoked": true})).into_response()
}

async fn me(State(s): State<S>, headers: HeaderMap) -> Response {
    let m = s.lock().unwrap();
    // a user who connected X on the site, with the token from the code exchange
    if headers.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer user-token") {
        return Json(json!({"data": {"id": "555", "name": "Carol", "username": "carol"}})).into_response();
    }
    if !signed(&m, "GET", "/2/users/me", &[], &headers) {
        return unauthorized();
    }
    Json(json!({"data": {"id": BOT, "name": "Pin Bot", "username": "PinBot"}})).into_response()
}

async fn list_subscriptions(State(s): State<S>, headers: HeaderMap) -> Response {
    if !bearer(&headers) {
        return unauthorized();
    }
    let m = s.lock().unwrap();
    Json(json!({"data": m.subscriptions, "meta": {"total_subscriptions": m.subscriptions.len()}})).into_response()
}

async fn subscribe(State(s): State<S>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let mut m = s.lock().unwrap();
    // private events (mentions, replies) need the user's own token, not the app's
    if !signed(&m, "POST", "/2/activity/subscriptions", &[], &headers) {
        return unauthorized();
    }
    m.subscribe_calls += 1;
    assert!(body.get("webhook_id").is_none() && body.get("expires_at").is_none(), "stream delivery, no expiry: {body}");
    if m.subscriptions.iter().any(|x| x["event_type"] == body["event_type"] && x["filter"]["user_id"] == body["filter"]["user_id"]) {
        return (StatusCode::CONFLICT, Json(json!({"title": "DuplicateSubscription", "detail": "Duplicate subscription"}))).into_response();
    }
    let sub = json!({"subscription_id": format!("sub{}", m.subscriptions.len() + 1), "event_type": body["event_type"], "filter": body["filter"], "tag": body["tag"],
        "created_at": "2026-11-27T10:00:00.000Z"});
    m.subscriptions.push(sub.clone());
    Json(json!({"data": {"subscription": sub}, "meta": {"total_subscriptions": m.subscriptions.len()}})).into_response()
}

/// A stream connection that sends `chunks`, each on its own 20 ms apart (so a line split
/// across chunks is tested), then ends; nothing scripted is refused with 401.
fn scripted(chunks: Option<Vec<String>>) -> Response {
    let Some(chunks) = chunks else { return unauthorized() };
    let body = futures_util::stream::unfold(chunks.into_iter(), |mut it| async move {
        let c = it.next()?;
        tokio::time::sleep(Duration::from_millis(20)).await;
        Some((Ok::<_, Infallible>(c), it))
    });
    Response::builder().header("content-type", "application/json").body(Body::from_stream(body)).unwrap()
}

async fn activity_stream(State(s): State<S>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if !bearer(&headers) {
        return unauthorized();
    }
    let mut m = s.lock().unwrap();
    m.stream_queries.push(q);
    scripted(m.stream_script.pop_front())
}

async fn filtered_stream(State(s): State<S>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if !bearer(&headers) {
        return unauthorized();
    }
    let mut m = s.lock().unwrap();
    m.filtered_queries.push(q);
    scripted(m.filtered_script.pop_front())
}

async fn list_rules(State(s): State<S>, headers: HeaderMap) -> Response {
    if !bearer(&headers) {
        return unauthorized();
    }
    let m = s.lock().unwrap();
    let data: Vec<Value> = m.rules.iter().map(|(id, v, t)| json!({"id": id, "value": v, "tag": t})).collect();
    Json(json!({"data": data, "meta": {"result_count": data.len()}})).into_response()
}

async fn change_rules(State(s): State<S>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    if !bearer(&headers) {
        return unauthorized();
    }
    let mut m = s.lock().unwrap();
    m.rule_changes.push(body.clone());
    if let Some(ids) = body["delete"]["ids"].as_array() {
        m.rules.retain(|(id, _, _)| !ids.iter().any(|x| x.as_str() == Some(id)));
        return Json(json!({"meta": {"summary": {"deleted": ids.len(), "not_deleted": 0}}})).into_response();
    }
    let mut data = Vec::new();
    for r in body["add"].as_array().unwrap() {
        assert!(r["value"].as_str().unwrap().len() <= 512);
        let id = format!("rule{}", m.rules.len() + 10);
        m.rules.push((id.clone(), r["value"].as_str().unwrap().into(), r["tag"].as_str().map(str::to_string)));
        data.push(json!({"id": id, "value": r["value"], "tag": r["tag"]}));
    }
    Json(json!({"data": data, "meta": {"summary": {"created": data.len(), "not_created": 0, "valid": data.len(), "invalid": 0}}})).into_response()
}

/// A rough stand-in for X's matching: the bot is mentioned and the author is in a `from:`.
/// The rules carry no keywords: the parser decides what is a trade.
fn rule_matches(query: &str, author: &str, text: &str) -> bool {
    (query.contains(&format!("from:{author} ")) || query.contains(&format!("from:{author})"))) && text.to_lowercase().contains("@pinbot")
}

async fn search_recent(State(s): State<S>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    if !bearer(&headers) {
        return unauthorized();
    }
    let mut m = s.lock().unwrap();
    m.searches.push(q.clone());
    let start = parse_time(&q["start_time"]).unwrap();
    let hits: Vec<(String, String, String)> =
        m.posts.iter().rev().filter(|(id, a, t)| snowflake_secs(id).unwrap() >= start && rule_matches(&q["query"], a, t)).cloned().collect();
    m.search_returned += hits.len();
    let data: Vec<Value> = hits.iter().map(|(id, a, t)| post_json(id, a, t)).collect();
    let users: Vec<Value> = hits.iter().map(|(_, a, _)| json!({"id": a, "username": format!("user{a}")})).collect();
    Json(json!({"data": data, "includes": {"users": users}, "meta": {"result_count": data.len()}})).into_response()
}

async fn pd_agents(State(s): State<S>, UrlPath(w): UrlPath<String>) -> Response {
    let rows = s.lock().unwrap().pd_agents.get(&w.to_lowercase()).cloned().unwrap_or_default();
    Json(json!({"code": "200", "msg": "success", "data": rows})).into_response()
}

async fn pd_builders(State(s): State<S>, UrlPath(w): UrlPath<String>) -> Response {
    let rows = s.lock().unwrap().pd_builders.get(&w.to_lowercase()).cloned().unwrap_or_default();
    // as PopDEX answers: no rows is `"data": null`, not an empty list
    let data = if rows.is_empty() { Value::Null } else { json!(rows) };
    Json(json!({"code": "200", "msg": "success", "data": data, "cursor": rows.len().to_string(), "total": rows.len().to_string(), "limit": "20"}))
        .into_response()
}

/// PopDEX's leverage tiers, 20 markets a page whatever limit is asked (as mainnet does).
async fn pd_tiers(Query(q): Query<HashMap<String, String>>) -> Response {
    let from: usize = q.get("cursor").and_then(|c| c.parse().ok()).unwrap_or(0);
    let rows: Vec<Value> =
        (from..(from + 20).min(45)).map(|i| json!({"symbol": format!("M{i}USDT"), "symbolId": i.to_string(), "tiers": [{"leverage": "50"}]})).collect();
    let next = (from + rows.len()).to_string();
    Json(json!({"code": "200", "msg": "success", "data": rows, "cursor": next, "total": "45", "limit": "20"})).into_response()
}

async fn decide(State(s): State<S>, Json(body): Json<Value>) -> Response {
    let mut m = s.lock().unwrap();
    m.model_calls += 1;
    let text = body["text"].as_str().unwrap_or("");
    let mut out = serde_json::Map::new();
    for field in body["fields"].as_object().unwrap().keys() {
        let (label, p) = m.model.get(&format!("{text}|{field}")).cloned().unwrap_or(("none".into(), 0.99));
        out.insert(field.clone(), json!({"label": label, "confidence": p}));
    }
    Json(Value::Object(out)).into_response()
}

async fn rig(balance: f64, claims: &Path) -> (Arc<App>, S) {
    rig_with(None, balance, &[ANA], claims).await
}

fn prices() -> PriceBook {
    let prices = PriceBook::default();
    let now = bot_popdex::ws::now_ms();
    prices.set("BTCUSDT", 60_000.0, 60_010.0, now);
    prices.set("ETHUSDT", 3_000.0, 3_001.0, now);
    prices
}

async fn serve() -> (String, S) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let s: S = Arc::new(Mutex::new(Mock { base: base.clone(), ..Default::default() }));
    let router = Router::new()
        .route("/2/users/{id}/mentions", get(mentions))
        .route("/2/users/me", get(me))
        .route("/2/tweets/{id}", get(read_post))
        .route("/2/tweets", post(x_reply))
        .route("/2/activity/subscriptions", get(list_subscriptions).post(subscribe))
        .route("/2/activity/stream", get(activity_stream))
        .route("/2/tweets/search/stream", get(filtered_stream))
        .route("/2/tweets/search/stream/rules", get(list_rules).post(change_rules))
        .route("/2/tweets/search/recent", get(search_recent))
        .route("/decide", post(decide))
        .route("/2/oauth2/token", post(oauth_token))
        .route("/2/oauth2/revoke", post(oauth_revoke))
        .route("/api/v1/account/{w}/agents", get(pd_agents))
        .route("/api/v1/account/{w}/authorized-builders", get(pd_builders))
        .route("/api/v1/config/futures-tier", get(pd_tiers))
        .with_state(s.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, s)
}

/// An active agent with a real key, sealed to `role`.
fn active_agent(master: &MasterKey, wallet: &str, role: &str) -> Agent {
    let now = bot_popdex::ws::now_ms();
    let key = PrivateKeySigner::random();
    let address = format!("{:#x}", key.address());
    let sealed = master.seal(key.to_bytes().as_slice(), &agent_aad(wallet, &address, role)).unwrap();
    Agent { address, sealed: Some(sealed), status: AgentStatus::Active, created_ms: now, expires_at_ms: now + 30 * 86_400_000, replaces: None }
}

/// Writes a user who finished onboarding: X linked, an active PopDEX agent with a real sealed
/// key, and the fee authorized at our rate.
fn make_ready(users: &Users, master: &MasterKey, x_user_id: &str, handle: &str) {
    let now = bot_popdex::ws::now_ms();
    let wallet = wallet_of(x_user_id);
    let pd = active_agent(master, &wallet, "trading");
    users
        .update(&wallet, now, |all, w| {
            let u = all.get_mut(w).unwrap();
            u.x = Some(XLink { user_id: x_user_id.into(), handle: handle.into(), at_ms: now });
            u.agent = Some(pd);
            u.builder_cap = Some("0.001".into());
            Ok(())
        })
        .unwrap();
}

fn side_file(claims: &Path, ext: &str) -> PathBuf {
    let p = claims.with_extension(ext);
    let _ = std::fs::remove_file(&p);
    p
}

/// The app with `authors` onboarded and their paper venues warm; `venue` replaces each
/// author's venue on its exchange.
async fn rig_with(venue: Option<Arc<dyn Venue>>, balance: f64, authors: &[&str], claims: &Path) -> (Arc<App>, S) {
    rig_full(ExecMode::Paper, venue, balance, authors, claims).await
}

/// Like `rig_with`, in `mode`.
async fn rig_full(mode: ExecMode, venue: Option<Arc<dyn Venue>>, balance: f64, authors: &[&str], claims: &Path) -> (Arc<App>, S) {
    let (base, s) = serve().await;
    let markets = popdex_markets();
    let x = Arc::new(XApi::new(&base, creds(), Some(BEARER.into())).unwrap());
    let master = Arc::new(MasterKey::from_bytes(&MASTER).unwrap());
    let users = Arc::new(Users::open(&side_file(claims, "users.redb"), &side_file(claims, "audit.log")).unwrap());
    for a in authors {
        make_ready(&users, &master, a, &format!("user{a}"));
    }
    let rest = RestClient::with_base(&base, shared_budget(700)).unwrap();
    let onboarding = Arc::new(Onboarding::new(users.clone(), master.clone(), rest, Network::Testnet, Some(fee()), "pinbot", 30, Linkers::Anyone));
    let f = fee();
    let popdex = PopdexSide {
        network: Network::Testnet,
        markets: Arc::new(markets),
        prices: prices(),
        fee: Some(BuilderFee { builder: f.builder, rate: f.rate_fixed }),
        maker_fee: Some(BuilderFee { builder: f.builder, rate: f.rate_fixed }),
        budget: shared_budget(700),
        http: bot_popdex::rest::http_client().unwrap(),
    };
    let accounts = Arc::new(Accounts::new(mode, master, users, onboarding.terms(), balance, popdex));
    assert_eq!(accounts.sync(bot_popdex::ws::now_ms()), authors.len(), "every onboarded user is warm");
    if let Some(v) = venue {
        for a in authors {
            accounts.set_venue(a, &wallet_of(a), v.clone());
        }
    }
    let app = Arc::new(App {
        bot_handle: "pinbot".into(),
        bot_user_id: BOT.into(),
        max_age_secs: 600,
        fee_room: 0.002,
        x: x.clone(),
        resolver: Resolver { model: Some(ModelClient::new(&base, 0.85).unwrap()) },
        accounts,
        onboarding,
        replier: Replier::new(ReplyMode::Post, x),
        claims: Mutex::new(ClaimLog::open(claims).unwrap()),
        health: Mutex::new(Health::default()),
        since: Mutex::new(Since::Time(now_secs() - 600)),
        resume_at_ms: Mutex::new(0),
        lanes: Default::default(),
        watch: bot::watch::Watch::default().with_tick(Duration::from_millis(50)),
        makers: bot::maker::Makers::new(bot::maker::Settings {
            on: true,
            markets: vec!["BTC".into(), "ETH".into()],
            quote_usd: 100.0,
            check_ms: 50,
            read_ms: 50,
            yield_ms: 500,
            tick: Duration::from_millis(20),
            ..Default::default()
        }),
        signals: Arc::new(bot::signals::Signals::new()),
        mm_push: Arc::new(bot::signals::Push::off()),
    });
    (app, s)
}

/// A snowflake id for a post `age_secs` old (X ids carry their creation time).
fn snowflake(seq: u64, age_secs: i64) -> String {
    let created_ms = bot_popdex::ws::now_ms() - age_secs * 1000;
    (((created_ms - SNOWFLAKE_EPOCH_MS) as u64) << 22 | seq).to_string()
}

/// A post on the stand-in X, `age_secs` old.
fn add(s: &S, seq: u64, author: &str, text: &str, age_secs: i64) -> String {
    let id = snowflake(seq, age_secs);
    s.lock().unwrap().posts.push((id.clone(), author.to_string(), text.to_string()));
    id
}

/// A mention as the Activity API stream delivers it (no note text: maybe cut short).
fn pushed(id: &str, author: &str, text: &str) -> MentionRef {
    MentionRef {
        id: id.into(),
        author_id: author.into(),
        author_handle: format!("user{author}"),
        text: text.into(),
        created_secs: snowflake_secs(id),
        full_text: false,
        ..MentionRef::default()
    }
}

fn replies(s: &S) -> Vec<(String, String)> {
    s.lock().unwrap().replies.clone()
}

/// A reply without its timing lines, which differ on every run (post to fill, post to order).
fn card(t: &str) -> String {
    t.lines().filter(|l| !l.starts_with("⚡ Post to ") && !l.starts_with("⏱ Post to fill: ")).collect::<Vec<_>>().join("\n")
}

/// Waits until X has `n` replies (the limit watcher answers on its own time).
async fn replies_reach(s: &S, n: usize) -> Vec<(String, String)> {
    for _ in 0..100 {
        if replies(s).len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    replies(s)
}

/// A paper PopDEX venue on a price book the test can move.
fn paper_on(book: &PriceBook) -> Arc<dyn Venue> {
    Arc::new(Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(popdex_markets()), book.clone(), 1_000.0))
}

#[tokio::test]
async fn a_limit_rests_then_fills_and_the_watcher_replies() {
    let claims = temp("limitfill");
    let book = prices();
    let (app, s) = rig_with(Some(paper_on(&book)), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot long btc 500$ limit 59000", 1);
    assert_eq!(app.poll_once().await, 1);
    let placed = replies(&s)[0].1.clone();
    assert_eq!(
        card(&placed),
        "📌 Limit long BTC · 1x\n💵 Size: $500.00\n🎯 Buy 0.0084 BTC at 59,000.00\n⏳ On the book; a reply follows here when it fills\n🏦 PopDEX paper"
    );
    assert!(placed.contains("\n⚡ Post to order: "), "{placed}");
    assert_eq!(app.watch.len(), 1, "handed to the watcher");
    // nothing while the price stays above the limit
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(replies(&s).len(), 1);
    // the price comes down to it: the watcher sees it, the order fills, the reply follows
    book.set("BTCUSDT", 58_980.0, 58_990.0, bot_popdex::ws::now_ms());
    let r = replies_reach(&s, 2).await;
    assert_eq!(r.len(), 2, "{r:?}");
    assert_eq!(r[1].0, r[0].0, "under the same post");
    assert_eq!(card(&r[1].1), "✅ Limit filled: Long BTC · 1x\n🎯 Bought 0.0084 BTC at 59,000.00\n🏦 PopDEX paper");
    assert!(r[1].1.contains("\n⏱ Post to fill: "), "{}", r[1].1);
    assert!(app.watch.is_empty(), "no longer followed");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn cancel_lets_the_orders_go_without_a_word_more() {
    let claims = temp("limitcancel");
    let book = prices();
    let (app, s) = rig_with(Some(paper_on(&book)), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot short eth 100$ limit 3200", 2);
    add(&s, 2, ANA, "@pinbot cancel eth", 1);
    assert_eq!(app.poll_once().await, 2);
    let r = replies(&s);
    assert!(card(&r[0].1).starts_with("📌 Limit short ETH · 1x\n💵 Size: $100.00\n🎯 Sell 0.031 ETH at 3,200.00"), "{}", r[0].1);
    assert_eq!(r[1].1, "🗑 Cancelled your open ETH orders\n🏦 PopDEX paper");
    assert!(app.watch.is_empty());
    // the price passes the old limit: nothing more is said
    book.set("ETHUSDT", 3_300.0, 3_301.0, bot_popdex::ws::now_ms());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(replies(&s).len(), 2);
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_take_profit_close_fills_with_its_pnl() {
    let claims = temp("limittp");
    let book = prices();
    let (app, s) = rig_with(Some(paper_on(&book)), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot long btc 100$ 2x", 2);
    add(&s, 2, ANA, "@pinbot close btc limit 61000", 1);
    assert_eq!(app.poll_once().await, 2);
    let r = replies(&s);
    assert_eq!(card(&r[1].1), "📌 Limit close: BTC long\n🎯 Sell 0.0016 BTC at 61,000.00\n⏳ On the book; a reply follows here when it fills\n🏦 PopDEX paper");
    book.set("BTCUSDT", 61_000.0, 61_010.0, bot_popdex::ws::now_ms());
    let r = replies_reach(&s, 3).await;
    assert_eq!(card(&r[2].1), "✅ Limit filled: closed BTC long\n🎯 Sold 0.0016 BTC at 61,000.00\n📈 PnL: +$1.58 · ROE +3.30%\n🏦 PopDEX paper");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_limit_through_the_price_fills_at_once() {
    let claims = temp("limitnow");
    let book = prices();
    let (app, s) = rig_with(Some(paper_on(&book)), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot long btc 100$ limit 61000", 1);
    assert_eq!(app.poll_once().await, 1);
    assert_eq!(
        card(&replies(&s)[0].1),
        "🟢 Long BTC · 1x\n💵 Size: $100.00\n🎯 Bought 0.0016 BTC at 60,010.00\n📝 Limit 61,000.00 was through the price: filled at once\n🏦 PopDEX paper"
    );
    assert!(app.watch.is_empty(), "nothing to follow");
    let _ = std::fs::remove_file(&claims);
}

/// A reply without the lines that differ on every run (how long market making ran).
fn steady(t: &str) -> String {
    t.lines().filter(|l| !l.starts_with("⏱ Ran ")).collect::<Vec<_>>().join("\n")
}

/// Waits until `ok` holds for the app (market making works on its own time).
async fn until(app: &App, what: &str, ok: impl Fn(&App) -> bool) {
    for _ in 0..400 {
        if ok(app) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("never: {what}");
}

#[tokio::test]
async fn market_making_quotes_every_market_then_stops_and_closes_what_it_holds() {
    let claims = temp("makestop");
    let book = prices();
    let (app, s) = rig_with(Some(paper_on(&book)), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot make start", 1);
    assert_eq!(app.poll_once().await, 1);
    assert_eq!(
        replies(&s)[0].1,
        "🤖 Market making: BTC, ETH · 10x\n💵 Quotes: $100.00 a side to start, up to $200 where fills go well, from your $1,000.00 balance\n🧾 Maker orders only, priced from live outside prices\n🛡 Holds one quote per market at most, 10 min at most, pauses on jumps\n🛑 make stop ends it\n🏦 PopDEX paper",
        "every market, at 10x, small quotes of a set size"
    );
    let btc = key(ANA, "BTC");
    // a buy at the bid and a sell at the ask, in each market (no outside price here: the touch)
    until(&app, "two quotes in each market", |a| a.makers.legs(ANA).len() == 2 && a.makers.legs(ANA).iter().all(|r| r.quotes.len() == 2)).await;
    let quotes = app.makers.get(&btc).unwrap().quotes;
    assert_eq!((quotes[0].side, quotes[0].price, quotes[1].side, quotes[1].price), (1, 60_000.0, -1, 60_010.0));
    assert!((quotes[0].qty - 0.0016).abs() < 1e-12, "$100 at 60,000 is 0.0016 BTC on the lot: {quotes:?}");
    assert!(app.makers.legs(ANA).iter().all(|r| r.leverage == 10));
    // someone sells into the BTC bid: it holds 0.0016 BTC and quotes only the sell back
    book.set("BTCUSDT", 59_990.0, 60_000.0, bot_popdex::ws::now_ms());
    until(&app, "the buy filled", |a| a.makers.get(&btc).is_some_and(|r| (r.inventory - 0.0016).abs() < 1e-12 && r.quotes.iter().all(|q| q.side < 0))).await;
    // the price falls away; the user stops it: every quote goes, and what it holds is sold
    book.set("BTCUSDT", 59_900.0, 59_910.0, bot_popdex::ws::now_ms());
    add(&s, 2, ANA, "@pinbot make stop", 0);
    assert_eq!(app.poll_once().await, 1);
    let r = replies(&s);
    assert_eq!(
        steady(&r[1].1),
        "⏹ Market making stopped\n🔄 2 fills · $191.84 traded\n🎯 Closed what it held in BTC\n📉 PnL: -$0.16 after $0.00 in fees\n🏦 PopDEX paper"
    );
    assert!(r[1].1.contains("\n⏱ Ran "), "{}", r[1].1);
    assert!(app.makers.is_empty());
    // nothing is left on the book or in a position
    let venue = app.accounts.pick(ANA, None, bot_popdex::ws::now_ms()).unwrap();
    for m in ["BTC", "ETH"] {
        assert_eq!(venue.position_qty(&Market::new(m)).await.unwrap(), 0.0, "{m}");
    }
    assert!(venue.open_order_ids().await.unwrap().is_empty());
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_trade_in_one_of_its_markets_pulls_that_market_s_quotes_and_market_making_goes_on() {
    let claims = temp("maketrade");
    let book = prices();
    let (app, s) = rig_with(Some(paper_on(&book)), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot make start", 1);
    assert_eq!(app.poll_once().await, 1);
    let (eth, btc) = (key(ANA, "ETH"), key(ANA, "BTC"));
    until(&app, "two quotes in each market", |a| a.makers.legs(ANA).len() == 2 && a.makers.legs(ANA).iter().all(|r| r.quotes.len() == 2)).await;
    add(&s, 2, ANA, "@pinbot long eth 100$", 0);
    assert_eq!(app.poll_once().await, 1);
    // the trade went through; the ETH leg pulled its quotes for it and did not stop
    let r = replies(&s);
    assert!(r[1].1.starts_with("🟢 Long ETH · 1x\n💵 Size: $100.00"), "{r:?}");
    let run = app.makers.get(&eth).expect("still running");
    assert!(run.quotes.is_empty() && run.rebase, "no quotes while the user trades: {run:?}");
    assert_eq!(app.makers.get(&btc).unwrap().quotes.len(), 2, "BTC is left alone");
    // then it quotes again, with the user's own position set apart from its own
    until(&app, "quotes again", |a| a.makers.get(&eth).is_some_and(|r| r.quotes.len() == 2 && !r.rebase)).await;
    let run = app.makers.get(&eth).unwrap();
    assert!((run.base_qty - 0.033).abs() < 1e-9 && run.inventory == 0.0, "{run:?}");
    assert_eq!(replies(&s).len(), 2, "never stopped, so nothing more was said");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_run_kept_from_before_gains_the_markets_it_lacks_without_stopping() {
    let claims = temp("makecomplete");
    let book = prices();
    let (app, s) = rig_with(Some(paper_on(&book)), 1_000.0, &[ANA], &claims).await;
    // a run from when it quoted BTC alone, with what it did then
    let mut old = bot::maker::Run::new(ANA, "BTC", "PopDEX paper", 10, 1, 1_000.0, 100.0, 0.0);
    old.post_id = "1111".into();
    old.fills = 7_934;
    old.traded_usd = 742_423.27;
    app.makers.put(old);
    assert!(app.complete_runs().await, "nothing lacking any more");
    let legs = app.makers.legs(ANA);
    assert_eq!(legs.iter().map(|r| r.market.as_str()).collect::<Vec<_>>(), vec!["BTC", "ETH"]);
    let (btc, eth) = (&legs[0], &legs[1]);
    assert_eq!((btc.fills, btc.traded_usd, btc.started_ms), (7_934, 742_423.27, 1), "the BTC leg goes on as it was");
    assert_eq!((eth.post_id.as_str(), eth.leverage, eth.fills), ("1111", 10, 0), "the new leg answers under the same post, at 10x, from zero");
    assert!(eth.started_ms > 1);
    // and it quotes like any other leg
    app.start_workers();
    until(&app, "ETH quoting", |a| a.makers.get(&key(ANA, "ETH")).is_some_and(|r| r.quotes.len() == 2)).await;
    assert!(replies(&s).is_empty(), "nothing said: the run never stopped");
    let _ = std::fs::remove_file(&claims);
}

/// A venue that refuses every quote, with the balance the test sets (None: the paper one).
struct Refuses {
    inner: Paper,
    balance: Mutex<Option<f64>>,
}

#[async_trait::async_trait]
impl Venue for Refuses {
    fn label(&self) -> &'static str {
        self.inner.label()
    }
    fn exchange(&self) -> Exchange {
        self.inner.exchange()
    }
    fn spec(&self, m: &Market) -> Result<bot::venues::Spec, String> {
        self.inner.spec(m)
    }
    async fn available_usd(&self) -> Result<f64, String> {
        let set = *self.balance.lock().unwrap();
        match set {
            Some(b) => Ok(b),
            None => self.inner.available_usd().await,
        }
    }
    async fn open(&self, m: &Market, side: i8, usd: f64, leverage: u32) -> Result<bot::venues::Fill, String> {
        self.inner.open(m, side, usd, leverage).await
    }
    async fn close(&self, m: &Market) -> Result<bot::venues::Fill, String> {
        self.inner.close(m).await
    }
    fn price(&self, m: &Market) -> Option<(f64, f64)> {
        self.inner.price(m)
    }
    async fn maker_orders(&self, m: &Market, cancel: &[u128], place: &[bot::venues::MakerOrder]) -> Result<Vec<Option<u128>>, String> {
        if place.is_empty() { self.inner.maker_orders(m, cancel, place).await } else { Err("PopDEX refused the quote (code 3010)".into()) }
    }
    async fn order_states(&self, m: &Market, ids: &[u128]) -> Result<Vec<bot::venues::OrderState>, String> {
        self.inner.order_states(m, ids).await
    }
    async fn position_qty(&self, m: &Market) -> Result<f64, String> {
        self.inner.position_qty(m).await
    }
    async fn set_leverage(&self, m: &Market, leverage: u32) -> Result<u32, String> {
        self.inner.set_leverage(m, leverage).await
    }
    async fn reduce_by(&self, m: &Market, qty: f64) -> Result<bot::venues::Reduced, String> {
        self.inner.reduce_by(m, qty).await
    }
    async fn others_open(&self, m: &Market, own: &[u128]) -> Result<bool, String> {
        self.inner.others_open(m, own).await
    }
}

#[tokio::test]
async fn market_making_tries_again_shrinks_its_quotes_and_ends_only_when_the_balance_is_spent() {
    let claims = temp("makespent");
    let book = prices();
    let v =
        Arc::new(Refuses { inner: Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(popdex_markets()), book.clone(), 1_000.0), balance: Mutex::new(None) });
    let (app, s) = rig_with(Some(v.clone()), 1_000.0, &[ANA], &claims).await;
    let started = add(&s, 1, ANA, "@pinbot make start", 1);
    assert_eq!(app.poll_once().await, 1);
    let btc = key(ANA, "BTC");
    // refused again and again, with money left: it never stops and says nothing
    until(&app, "five refusals and still going", |a| a.makers.get(&btc).is_some_and(|r| r.errors >= 5)).await;
    assert_eq!(replies(&s).len(), 1);
    // the balance runs down to $10: at 10x each market's share ($5 of it, over two markets)
    // carries $22.72 quotes, and it goes on
    *v.balance.lock().unwrap() = Some(10.0);
    until(&app, "smaller quotes", |a| a.makers.legs(ANA).iter().all(|r| (r.quote_usd - 22.72).abs() < 1e-9)).await;
    assert_eq!(replies(&s).len(), 1);
    // money comes back: the next refusal measures it, and the quotes are the set size again
    *v.balance.lock().unwrap() = None;
    until(&app, "the set size again", |a| a.makers.get(&btc).is_some_and(|r| r.quote_usd == 100.0)).await;
    *v.balance.lock().unwrap() = Some(10.0);
    until(&app, "smaller again", |a| a.makers.get(&btc).is_some_and(|r| (r.quote_usd - 22.72).abs() < 1e-9)).await;
    // spent: under the smallest quote, now the whole run ends, once, under the post that started it
    *v.balance.lock().unwrap() = Some(1.0);
    let r = replies_reach(&s, 2).await;
    until(&app, "every leg gone", |a| a.makers.is_empty()).await;
    assert_eq!(r[1].0, started);
    assert!(r[1].1.starts_with("⚪ Market making ended\n📝 Your balance is spent: it can no longer carry the smallest quote\n⏱ Ran "), "{}", r[1].1);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(replies(&s).len(), 2, "one reply for the whole run");
    let _ = std::fs::remove_file(&claims);
}

/// A paper venue the test can turn against market making: quotes refused, or put off for a
/// busy weight budget, the balance it says, and position reads that take a while (on PopDEX
/// ending a market takes seconds: cancels, receipts, reads).
struct Gated {
    inner: Paper,
    balance: Mutex<Option<f64>>,
    refuse: std::sync::atomic::AtomicBool,
    busy: std::sync::atomic::AtomicBool,
    slow_reads_ms: std::sync::atomic::AtomicU64,
}

impl Gated {
    fn new(book: &PriceBook) -> Arc<Self> {
        Arc::new(Self {
            inner: Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(popdex_markets()), book.clone(), 1_000.0),
            balance: Mutex::new(None),
            refuse: Default::default(),
            busy: Default::default(),
            slow_reads_ms: Default::default(),
        })
    }
}

#[async_trait::async_trait]
impl Venue for Gated {
    fn label(&self) -> &'static str {
        self.inner.label()
    }
    fn exchange(&self) -> Exchange {
        self.inner.exchange()
    }
    fn spec(&self, m: &Market) -> Result<bot::venues::Spec, String> {
        self.inner.spec(m)
    }
    async fn available_usd(&self) -> Result<f64, String> {
        let set = *self.balance.lock().unwrap();
        match set {
            Some(b) => Ok(b),
            None => self.inner.available_usd().await,
        }
    }
    async fn open(&self, m: &Market, side: i8, usd: f64, leverage: u32) -> Result<bot::venues::Fill, String> {
        self.inner.open(m, side, usd, leverage).await
    }
    async fn close(&self, m: &Market) -> Result<bot::venues::Fill, String> {
        self.inner.close(m).await
    }
    fn price(&self, m: &Market) -> Option<(f64, f64)> {
        self.inner.price(m)
    }
    async fn maker_orders(&self, m: &Market, cancel: &[u128], place: &[bot::venues::MakerOrder]) -> Result<Vec<Option<u128>>, String> {
        use std::sync::atomic::Ordering::SeqCst;
        if !place.is_empty() && self.busy.load(SeqCst) {
            return Err(bot::venues::BUDGET_BUSY.into());
        }
        if !place.is_empty() && self.refuse.load(SeqCst) {
            return Err("PopDEX refused the quote (code 3010)".into());
        }
        self.inner.maker_orders(m, cancel, place).await
    }
    async fn order_states(&self, m: &Market, ids: &[u128]) -> Result<Vec<bot::venues::OrderState>, String> {
        self.inner.order_states(m, ids).await
    }
    async fn position_qty(&self, m: &Market) -> Result<f64, String> {
        let slow = self.slow_reads_ms.load(std::sync::atomic::Ordering::SeqCst);
        if slow > 0 {
            tokio::time::sleep(Duration::from_millis(slow)).await;
        }
        self.inner.position_qty(m).await
    }
    async fn set_leverage(&self, m: &Market, leverage: u32) -> Result<u32, String> {
        self.inner.set_leverage(m, leverage).await
    }
    async fn reduce_by(&self, m: &Market, qty: f64) -> Result<bot::venues::Reduced, String> {
        self.inner.reduce_by(m, qty).await
    }
    async fn others_open(&self, m: &Market, own: &[u128]) -> Result<bool, String> {
        self.inner.others_open(m, own).await
    }
    async fn open_order_ids(&self) -> Result<Vec<u128>, String> {
        self.inner.open_order_ids().await
    }
}

#[tokio::test]
async fn two_markets_that_end_at_once_end_the_run_with_one_reply() {
    let claims = temp("makeboth");
    let book = prices();
    let v = Gated::new(&book);
    v.refuse.store(true, std::sync::atomic::Ordering::SeqCst);
    let (app, s) = rig_with(Some(v.clone()), 1_000.0, &[ANA], &claims).await;
    let started = add(&s, 1, ANA, "@pinbot make start", 1);
    assert_eq!(app.poll_once().await, 1);
    until(&app, "both markets refused and going on", |a| a.makers.legs(ANA).len() == 2 && a.makers.legs(ANA).iter().all(|r| r.errors >= 3)).await;
    // the balance is spent, and ending a market takes a while: both markets end inside the
    // same window, each in its own check
    v.slow_reads_ms.store(1_500, std::sync::atomic::Ordering::SeqCst);
    *v.balance.lock().unwrap() = Some(1.0);
    for _ in 0..600 {
        if replies(&s).len() >= 2 && app.makers.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let r = replies(&s);
    assert_eq!(r.len(), 2, "the run ended with one reply, not one per market that ended: {r:?}");
    assert!(app.makers.is_empty(), "every market gone");
    assert_eq!(r[1].0, started);
    assert!(r[1].1.starts_with("⚪ Market making ended\n📝 Your balance is spent"), "{}", r[1].1);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(replies(&s).len(), 2, "one reply for the whole run, not one per market");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_market_whose_account_cannot_be_used_now_is_kept_and_tried_again() {
    let claims = temp("makenoacct");
    let (app, _s) = rig_with(Some(paper_on(&prices())), 1_000.0, &[ANA], &claims).await;
    // a run of an account that is not ready (still loading after a restart, say)
    app.makers.put(bot::maker::Run::new("7770001", "BTC", "PopDEX paper", 10, 1, 1_000.0, 100.0, 0.0));
    let at = bot_popdex::ws::now_ms();
    app.start_workers();
    let k = key("7770001", "BTC");
    until(&app, "looked at once", |a| a.makers.get(&k).is_some_and(|r| r.errors == 1)).await;
    let r = app.makers.get(&k).expect("kept, never dropped: its quotes may still be on the book");
    assert!(r.next_check_ms >= at + bot::maker::ACCOUNT_RETRY_MS, "tried again in a minute, not every tick: {r:?}");
    assert!(r.last_error.as_deref().is_some_and(|e| e.contains("getting your account ready")), "{r:?}");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn with_the_weight_budget_busy_a_quote_that_became_a_risk_is_still_cancelled() {
    let claims = temp("makebusy");
    let book = prices();
    let v = Gated::new(&book);
    let (app, s) = rig_with(Some(v.clone()), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot make start", 1);
    assert_eq!(app.poll_once().await, 1);
    let btc = key(ANA, "BTC");
    until(&app, "two quotes in each market", |a| a.makers.legs(ANA).len() == 2 && a.makers.legs(ANA).iter().all(|r| r.quotes.len() == 2)).await;
    let sell = app.makers.get(&btc).unwrap().quotes.iter().find(|q| q.side < 0).unwrap().id;
    // the budget is busy with trades, and BTC's ask comes up to 60,015: the sell at 60,010 is
    // now the best ask, keener than wanted. Its move waits for the budget; its cancel does not
    v.busy.store(true, std::sync::atomic::Ordering::SeqCst);
    book.set("BTCUSDT", 60_005.0, 60_015.0, bot_popdex::ws::now_ms());
    until(&app, "the keen sell cancelled", |a| a.makers.get(&btc).is_some_and(|r| r.quotes.len() == 1 && r.quotes[0].side > 0)).await;
    assert!(!v.open_order_ids().await.unwrap().contains(&sell), "off the book");
    // the budget frees: the sell comes back where it should be
    v.busy.store(false, std::sync::atomic::Ordering::SeqCst);
    until(&app, "the sell back at 60,015", |a| a.makers.get(&btc).is_some_and(|r| r.quotes.iter().any(|q| q.side < 0 && q.price == 60_015.0))).await;
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn make_stop_closes_what_market_making_holds_never_the_user_s_own_trade() {
    let claims = temp("makeown");
    let book = prices();
    let venue = paper_on(&book);
    let (app, s) = rig_with(Some(venue.clone()), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot make start", 2);
    assert_eq!(app.poll_once().await, 1);
    let btc = key(ANA, "BTC");
    until(&app, "two quotes in each market", |a| a.makers.legs(ANA).len() == 2 && a.makers.legs(ANA).iter().all(|r| r.quotes.len() == 2)).await;
    book.set("BTCUSDT", 59_990.0, 60_000.0, bot_popdex::ws::now_ms());
    until(&app, "the buy filled", |a| a.makers.get(&btc).is_some_and(|r| (r.inventory - 0.0016).abs() < 1e-12)).await;
    // the user buys BTC themselves, then stops market making before it has read the position
    // again
    add(&s, 2, ANA, "@pinbot long btc 100$", 1);
    assert_eq!(app.poll_once().await, 1);
    let with_theirs = venue.position_qty(&Market::new("BTC")).await.unwrap();
    assert!(app.makers.get(&btc).unwrap().rebase, "still in the pause after their trade");
    add(&s, 3, ANA, "@pinbot make stop", 0);
    assert_eq!(app.poll_once().await, 1);
    let r = replies(&s);
    assert!(r[2].1.contains("\n🎯 Closed what it held in BTC\n"), "{}", r[2].1);
    let left = venue.position_qty(&Market::new("BTC")).await.unwrap();
    assert!((left - (with_theirs - 0.0016)).abs() < 1e-12 && left > 0.0, "only its own 0.0016 sold; their trade stays: {left}");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn after_the_user_closes_the_market_themselves_it_quotes_flat_and_opens_nothing() {
    let claims = temp("makeclose");
    let book = prices();
    let venue = paper_on(&book);
    let (app, s) = rig_with(Some(venue.clone()), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot make start", 2);
    assert_eq!(app.poll_once().await, 1);
    let btc = key(ANA, "BTC");
    until(&app, "two quotes in each market", |a| a.makers.legs(ANA).len() == 2 && a.makers.legs(ANA).iter().all(|r| r.quotes.len() == 2)).await;
    book.set("BTCUSDT", 59_990.0, 60_000.0, bot_popdex::ws::now_ms());
    until(&app, "the buy filled", |a| a.makers.get(&btc).is_some_and(|r| (r.inventory - 0.0016).abs() < 1e-12)).await;
    // their close takes the whole position, market making's part with it
    add(&s, 2, ANA, "@pinbot close btc", 1);
    assert_eq!(app.poll_once().await, 1);
    assert!(replies(&s)[1].1.starts_with("✅ Closed BTC long"), "{:?}", replies(&s));
    // after the pause it holds nothing, so it quotes both sides; it never sells to "get flat"
    until(&app, "flat, both sides", |a| {
        a.makers.get(&btc).is_some_and(|r| !r.rebase && r.inventory == 0.0 && r.quotes.len() == 2 && r.quotes.iter().any(|q| q.side > 0))
    })
    .await;
    assert_eq!(venue.position_qty(&Market::new("BTC")).await.unwrap(), 0.0, "no position opened");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_trade_of_the_user_s_own_the_other_way_leaves_market_making_s_part_its_own() {
    let claims = temp("makeother");
    let book = prices();
    let venue = paper_on(&book);
    let (app, s) = rig_with(Some(venue.clone()), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot make start", 2);
    assert_eq!(app.poll_once().await, 1);
    let btc = key(ANA, "BTC");
    until(&app, "two quotes in each market", |a| a.makers.legs(ANA).len() == 2 && a.makers.legs(ANA).iter().all(|r| r.quotes.len() == 2)).await;
    book.set("BTCUSDT", 59_990.0, 60_000.0, bot_popdex::ws::now_ms());
    until(&app, "the buy filled", |a| a.makers.get(&btc).is_some_and(|r| (r.inventory - 0.0016).abs() < 1e-12)).await;
    // the user shorts BTC: on PopDEX it nets against market making's long
    add(&s, 2, ANA, "@pinbot short btc 100$", 1);
    assert_eq!(app.poll_once().await, 1);
    assert!(replies(&s)[1].1.starts_with("🔴 Short BTC"), "{:?}", replies(&s));
    let pos = venue.position_qty(&Market::new("BTC")).await.unwrap();
    let theirs = pos - 0.0016;
    assert!(theirs < 0.0, "their short: {theirs}");
    // after the pause the leg still holds its long and sells it back; the user's short stays theirs
    until(&app, "read again", |a| a.makers.get(&btc).is_some_and(|r| !r.rebase)).await;
    let run = app.makers.get(&btc).unwrap();
    assert!((run.inventory - 0.0016).abs() < 1e-12 && (run.base_qty - theirs).abs() < 1e-12, "{run:?}");
    book.set("BTCUSDT", 60_010.0, 60_020.0, bot_popdex::ws::now_ms());
    until(&app, "its way back filled", |a| a.makers.get(&btc).is_some_and(|r| r.inventory.abs() < 1e-12)).await;
    let left = venue.position_qty(&Market::new("BTC")).await.unwrap();
    assert!((left - theirs).abs() < 1e-12, "the account holds the user's short, all of it: {left} vs {theirs}");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_limit_of_the_user_s_own_that_fills_later_is_counted_apart_from_market_making() {
    let claims = temp("makelimit");
    let book = prices();
    let venue = paper_on(&book);
    let (app, s) = rig_with(Some(venue.clone()), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot make start", 2);
    assert_eq!(app.poll_once().await, 1);
    let btc = key(ANA, "BTC");
    until(&app, "two quotes in each market", |a| a.makers.legs(ANA).len() == 2 && a.makers.legs(ANA).iter().all(|r| r.quotes.len() == 2)).await;
    // a buy limit of the user's own under the market, resting
    add(&s, 2, ANA, "@pinbot long btc 100$ limit 59950", 1);
    assert_eq!(app.poll_once().await, 1);
    assert!(replies(&s)[1].1.starts_with("📌 Limit long BTC"), "{:?}", replies(&s));
    until(&app, "quoting again after its pause", |a| a.makers.get(&btc).is_some_and(|r| !r.rebase && r.quotes.len() == 2)).await;
    // the price comes down through both: market making's bid fills, and so does their limit
    book.set("BTCUSDT", 59_940.0, 59_950.0, bot_popdex::ws::now_ms());
    let r = replies_reach(&s, 3).await;
    assert!(r.len() == 3 && r[2].1.starts_with("✅ Limit filled"), "{r:?}");
    // the leg counts the user's filled limit as theirs, not as something it does not know of
    until(&app, "their fill counted apart", |a| a.makers.get(&btc).is_some_and(|r| !r.rebase && r.base_qty > 0.0)).await;
    let run = app.makers.get(&btc).unwrap();
    let pos = venue.position_qty(&Market::new("BTC")).await.unwrap();
    assert!((run.base_qty + run.inventory - pos).abs() < 1e-12, "the leg's count adds up to the account: {run:?} {pos}");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn market_making_refusals_say_why() {
    let claims = temp("makerefuse");
    let poor: Arc<dyn Venue> = Arc::new(Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(popdex_markets()), prices(), 2.0));
    let (app, s) = rig_with(Some(poor), 2.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "@pinbot make stop", 4);
    add(&s, 2, ANA, "@pinbot make start", 3);
    add(&s, 3, ANA, "@pinbot make start 500$", 2);
    add(&s, 4, ANA, "@pinbot make start btc 10x", 1);
    assert_eq!(app.poll_once().await, 4);
    let r: Vec<String> = replies(&s).into_iter().map(|(_, t)| t).collect();
    assert_eq!(r[0], "⛔ Not executed\n📝 Market making is not running\n💡 Try: make start");
    assert_eq!(r[1], "⛔ Not executed\n📝 Market making at 10x needs $3.30 available for $15.00 quotes on BTC");
    assert!(r[2].starts_with("⛔ Not executed\n📝 I found market making quotes with your balance, so it takes no amount"), "{}", r[2]);
    assert!(
        r[3].starts_with(
            "⛔ Not executed\n📝 I found make start takes no market and no leverage: it quotes BTC, ETH, gold, the S&P 500 and the Nasdaq 100 at 10x"
        ),
        "{}",
        r[3]
    );
    assert!(app.makers.is_empty());
    // one run at a time
    let claims2 = temp("maketwice");
    let (app, s) = rig_with(Some(paper_on(&prices())), 1_000.0, &[ANA], &claims2).await;
    add(&s, 1, ANA, "@pinbot make start", 2);
    add(&s, 2, ANA, "@pinbot make start", 1);
    assert_eq!(app.poll_once().await, 2);
    assert_eq!(replies(&s)[1].1, "⛔ Not executed\n📝 Market making already runs; make stop ends it first");
    let _ = std::fs::remove_file(&claims);
    let _ = std::fs::remove_file(&claims2);
}

fn temp(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("bot-flow-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

#[tokio::test]
async fn mention_to_reply_for_the_spec_examples() {
    let claims = temp("examples");
    let (app, s) = rig(1_000.0, &claims).await;
    let first = add(&s, 1, ANA, "@pinbot open long 10x btc 20$", 5);
    add(&s, 2, ANA, "@pinbot short eth 50 PD", 4);
    add(&s, 4, STRANGER, "@pinbot long btc 20$", 2);
    let last = add(&s, 6, ANA, "@pinbot close eth *", 1);
    assert_eq!(app.poll_once().await, 3, "the stranger's post is not handled");

    let r = replies(&s);
    assert_eq!(r.len(), 3);
    assert_eq!(r[0].0, first);
    assert_eq!(card(&r[0].1), "🟢 Long BTC · 10x\n💵 Size: $20.00\n🎯 Bought 0.0003 BTC at 60,010.00\n🏦 PopDEX paper", "PopDEX, the only venue");
    assert!(r[0].1.contains("\n⚡ Post to fill: "), "every trade reply says how long after the post it filled: {}", r[0].1);
    assert_eq!(card(&r[1].1), "🔴 Short ETH · 1x\n💵 Size: $50.00\n🎯 Sold 0.016 ETH at 3,000.00\n🏦 PopDEX paper");
    assert_eq!(card(&r[2].1), "✅ Closed ETH short\n🎯 Bought 0.016 ETH at 3,001.00\n📉 PnL: -$0.02 · ROE -0.03%\n🏦 PopDEX paper", "* is PopDEX");

    // the first read starts at a time, the next from the newest id seen
    assert_eq!(app.poll_once().await, 0);
    let reads = s.lock().unwrap().mention_reads.clone();
    assert!(reads[0].contains_key("start_time") && !reads[0].contains_key("since_id"));
    assert_eq!(reads[1].get("since_id"), Some(&last));

    // nothing is handled twice, here or after a restart
    let (again, s2) = rig(1_000.0, &claims).await;
    s2.lock().unwrap().posts.push((first.clone(), ANA.into(), "@pinbot open long 10x btc 20$".into()));
    assert_eq!(again.poll_once().await, 0, "the claim log survives a restart");
    assert!(replies(&s2).is_empty());
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn implied_leverage_and_refusals() {
    let claims = temp("lev");
    let (app, s) = rig(10.0, &claims).await;
    add(&s, 1, ANA, "long btc 50$", 4);
    add(&s, 2, ANA, "long btc 20$ 50x", 3);
    add(&s, 3, ANA, "long btc 50$ 500x", 2);
    add(&s, 4, ANA, "lb19", 1);
    app.poll_once().await;
    let r = replies(&s);
    assert_eq!(
        card(&r[0].1),
        "🟢 Long BTC · 5x\n💵 Size: $49.50\n🎯 Bought 0.0008 BTC at 60,010.00\n📝 Cut from $50.00 to fit your $10.00 balance\n🏦 PopDEX paper",
        "5 times the balance: 5x, room left for fees"
    );
    assert_eq!(
        card(&r[1].1),
        "🟢 Long BTC · 50x\n💵 Size: $20.00\n🎯 Bought 0.0003 BTC at 60,010.00\n🏦 PopDEX paper",
        "written leverage is taken as written: no cap of PINS's own"
    );
    assert_eq!(r[2].1, "⛔ Not executed\n📝 500x is above this market's 100x maximum");
    assert!(r[3].1.starts_with("⛔ Not executed\n📝 The smallest BTC trade is $15"), "cut to what is left, under the minimum: {}", r[3].1);
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_bare_number_beside_an_amount_is_the_leverage() {
    let claims = temp("barelev");
    let (app, s) = rig(1_000.0, &claims).await;
    // as @daosfdao wrote it on testnet, 2026-12-04
    add(&s, 1, ANA, "@pinbot long btc 500$ 25", 2);
    add(&s, 2, ANA, "@pinbot long eth 100 lev 5", 1);
    assert_eq!(app.poll_once().await, 2);
    let r = replies(&s);
    assert_eq!(card(&r[0].1), "🟢 Long BTC · 25x\n💵 Size: $500.00\n🎯 Bought 0.0083 BTC at 60,010.00\n🏦 PopDEX paper");
    assert!(r[1].1.starts_with("🟢 Long ETH · 5x\n💵 Size: $100.00"), "{}", r[1].1);
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn the_model_only_fills_a_missing_action_or_market_when_sure() {
    let claims = temp("model");
    let (app, s) = rig(1_000.0, &claims).await;
    {
        let mut m = s.lock().unwrap();
        m.model.insert("buy some btc 20$|action".into(), ("long".into(), 0.95));
        m.model.insert("maybe btc 20$|action".into(), ("short".into(), 0.40));
    }
    add(&s, 1, ANA, "buy some btc 20$", 3);
    add(&s, 2, ANA, "maybe btc 20$", 2);
    add(&s, 3, ANA, "long btc eth 20$", 1);
    app.poll_once().await;
    let r = replies(&s);
    assert!(r[0].1.starts_with("🟢 Long BTC · 1x\n💵 Size: $20.00"), "{}", r[0].1);
    assert!(r[1].1.starts_with("⛔ Not executed\n📝 I could not tell"), "low confidence is not used: {}", r[1].1);
    assert!(r[2].1.contains("two markets"), "a conflict never goes to the model: {}", r[2].1);
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_post_is_read_by_id_only_when_it_may_have_been_cut_short() {
    let claims = temp("read");
    let (app, s) = rig(1_000.0, &claims).await;
    let reads = |s: &S| s.lock().unwrap().post_reads;

    // a pushed mention whose text is already a complete command runs at once
    let id = add(&s, 1, ANA, "@pinbot long btc 20$", 1);
    assert!(app.dispatch(pushed(&id, ANA, "@pinbot long btc 20$")).await.unwrap().unwrap().contains("🟢 Long BTC · 1x\n💵 Size: $20.00"));
    assert_eq!(reads(&s), 0);

    // a pushed mention that is not a complete command is read in full once
    let id = add(&s, 2, ANA, "@pinbot short eth", 1);
    s.lock().unwrap().post_override = Some((id.clone(), "@pinbot short eth 50 PD".into()));
    assert_eq!(
        card(&app.dispatch(pushed(&id, ANA, "@pinbot short eth")).await.unwrap().unwrap()),
        "🔴 Short ETH · 1x\n💵 Size: $50.00\n🎯 Sold 0.016 ETH at 3,000.00\n🏦 PopDEX paper"
    );
    assert_eq!(reads(&s), 1);

    // the full text is talk, not a command: claimed, never executed, never answered
    let id = add(&s, 5, ANA, "@pinbot short eth", 1);
    s.lock().unwrap().post_override = Some((id.clone(), "@pinbot short eth tonight maybe".into()));
    let before = replies(&s).len();
    assert_eq!(app.dispatch(pushed(&id, ANA, "@pinbot short eth")).await.unwrap(), Some(String::new()));
    assert_eq!(replies(&s).len(), before, "no reply");
    assert_eq!(reads(&s), 2);
    s.lock().unwrap().post_override = None;

    // a post X cannot find falls back to the delivered text, but an open with no size (the
    // whole balance) runs only on the whole post: claimed, never executed, never answered
    let before = replies(&s).len();
    assert_eq!(app.dispatch(pushed(&snowflake(3, 1), ANA, "@pinbot short btc")).await.unwrap(), Some(String::new()));
    assert_eq!(reads(&s), 3);
    // a refused try with its size still gets the reason
    let r = app.dispatch(pushed(&snowflake(6, 1), ANA, "@pinbot short btc 5000$ 500x")).await.unwrap().unwrap();
    assert!(r.contains("above this market's 100x maximum"), "{r}");

    // the poll asks for the full text already, so an open with no size there runs with the
    // whole balance, without a second read
    add(&s, 4, ANA, "@pinbot short eth", 1);
    assert_eq!(app.poll_once().await, 1);
    assert_eq!(reads(&s), 3);
    let r = replies(&s);
    assert_eq!(r.len(), before + 2);
    assert!(r[before + 1].1.starts_with("🔴 Short ETH · 1x\n💵 Size: $") && r[before + 1].1.contains("\n📝 All of your $"), "{}", r[before + 1].1);
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn old_posts_reposts_and_own_posts_are_not_executed() {
    let claims = temp("old");
    let (app, s) = rig(1_000.0, &claims).await;
    let old = snowflake(1, 3_600);
    assert_eq!(app.dispatch(pushed(&old, ANA, "@pinbot short btc 20$")).await.unwrap(), Some(String::new()), "claimed, not executed");
    let mut rt = pushed(&snowflake(2, 1), ANA, "RT @someone: @pinbot long btc 20$");
    rt.repost = true;
    assert_eq!(app.dispatch(rt).await.unwrap(), None);
    // the bot's own id is never on the list, so its own posts never get a queue
    assert_eq!(app.dispatch(pushed(&snowflake(3, 1), BOT, "@pinbot long btc 20$")).await.unwrap(), None);
    assert!(replies(&s).is_empty());
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_rate_limited_poll_waits_for_the_reset() {
    let claims = temp("ratelimit");
    let (app, s) = rig(1_000.0, &claims).await;
    s.lock().unwrap().rate_limited = true;
    assert_eq!(app.poll_once().await, 0);
    assert!(app.health.lock().unwrap().last_error.as_deref().is_some_and(|e| e.contains("rate limited")));
    assert_eq!(app.poll_once().await, 0);
    assert_eq!(s.lock().unwrap().mention_reads.len(), 1, "no call to X before the reset time");
    let _ = std::fs::remove_file(&claims);
}

/// Paper execution that takes `delay` per order, to make parallel work visible.
struct Slow(Paper, Duration);

#[async_trait::async_trait]
impl Venue for Slow {
    fn label(&self) -> &'static str {
        self.0.label()
    }
    fn exchange(&self) -> Exchange {
        self.0.exchange()
    }
    fn spec(&self, m: &Market) -> Result<Spec, String> {
        self.0.spec(m)
    }
    async fn available_usd(&self) -> Result<f64, String> {
        self.0.available_usd().await
    }
    async fn open(&self, m: &Market, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        tokio::time::sleep(self.1).await;
        self.0.open(m, side, usd, leverage).await
    }
    async fn close(&self, m: &Market) -> Result<Fill, String> {
        tokio::time::sleep(self.1).await;
        self.0.close(m).await
    }
}

/// Paper execution whose balance read and read-ahead (`prepare`) each take `delay`, and which
/// records what `open` found read ahead.
struct ReadAhead {
    paper: Paper,
    delay: Duration,
    prepared: std::sync::Mutex<Option<String>>,
    log: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl Venue for ReadAhead {
    fn label(&self) -> &'static str {
        self.paper.label()
    }
    fn exchange(&self) -> Exchange {
        self.paper.exchange()
    }
    fn spec(&self, m: &Market) -> Result<Spec, String> {
        self.paper.spec(m)
    }
    async fn available_usd(&self) -> Result<f64, String> {
        tokio::time::sleep(self.delay).await;
        self.paper.available_usd().await
    }
    async fn prepare(&self, m: &Market) {
        tokio::time::sleep(self.delay).await;
        *self.prepared.lock().unwrap() = Some(m.name().to_string());
    }
    async fn open(&self, m: &Market, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        let ahead = self.prepared.lock().unwrap().take();
        self.log.lock().unwrap().push(format!("open {} (read ahead: {})", m.name(), ahead.as_deref().unwrap_or("nothing")));
        self.paper.open(m, side, usd, leverage).await
    }
    async fn close(&self, m: &Market) -> Result<Fill, String> {
        self.paper.close(m).await
    }
}

#[tokio::test]
async fn the_balance_and_the_venues_read_ahead_cost_one_wait() {
    let claims = temp("readahead");
    let venue = Arc::new(ReadAhead {
        paper: Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(popdex_markets()), prices(), 1_000.0),
        delay: Duration::from_millis(300),
        prepared: Default::default(),
        log: Default::default(),
    });
    let (app, s) = rig_with(Some(venue.clone()), 1_000.0, &[ANA], &claims).await;
    // no leverage written: the size needs the balance, and the venue reads ahead meanwhile
    add(&s, 1, ANA, "long eth 20$", 2);
    let t = std::time::Instant::now();
    assert_eq!(app.poll_once().await, 1);
    let took = t.elapsed();
    assert!(took < Duration::from_millis(550), "two reads of 300 ms in {took:?}: at the same time");
    // the leverage written and the amount too: no balance, so nothing is read ahead
    add(&s, 2, ANA, "long btc 20$ 2x", 1);
    assert_eq!(app.poll_once().await, 1);
    assert_eq!(*venue.log.lock().unwrap(), ["open ETH (read ahead: ETH)", "open BTC (read ahead: nothing)"]);
    let r = replies(&s);
    assert!(r.iter().any(|(_, t)| t.contains("Long ETH")) && r.iter().any(|(_, t)| t.contains("Long BTC")), "{r:?}");
    let _ = std::fs::remove_file(&claims);
}

/// Paper execution that notes when each order ran.
struct Clocked(Paper, std::sync::Mutex<Vec<(String, std::time::Instant)>>);

#[async_trait::async_trait]
impl Venue for Clocked {
    fn label(&self) -> &'static str {
        self.0.label()
    }
    fn exchange(&self) -> Exchange {
        self.0.exchange()
    }
    fn spec(&self, m: &Market) -> Result<Spec, String> {
        self.0.spec(m)
    }
    async fn available_usd(&self) -> Result<f64, String> {
        self.0.available_usd().await
    }
    async fn open(&self, m: &Market, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        self.1.lock().unwrap().push((format!("open {}", m.name()), std::time::Instant::now()));
        self.0.open(m, side, usd, leverage).await
    }
    async fn close(&self, m: &Market) -> Result<Fill, String> {
        self.1.lock().unwrap().push((format!("close {}", m.name()), std::time::Instant::now()));
        self.0.close(m).await
    }
}

#[tokio::test]
async fn a_trade_never_waits_for_a_reply() {
    let claims = temp("tradesfirst");
    let venue = Arc::new(Clocked(Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(popdex_markets()), prices(), 1_000.0), Default::default()));
    let (app, s) = rig_with(Some(venue.clone()), 1_000.0, &[ANA], &claims).await;
    s.lock().unwrap().reply_delay = Duration::from_millis(400);
    add(&s, 1, ANA, "long eth 20$ 2x", 2);
    add(&s, 2, ANA, "close eth", 1);
    assert_eq!(app.poll_once().await, 2);
    let orders = venue.1.lock().unwrap().clone();
    assert_eq!(orders.iter().map(|(o, _)| o.as_str()).collect::<Vec<_>>(), ["open ETH", "close ETH"], "in the order posted");
    let first_reply = s.lock().unwrap().reply_times[0];
    assert!(orders[1].1 < first_reply, "the close ran before the long's reply reached X");
    let r = replies(&s);
    assert!(r[0].1.contains("Long ETH") && r[1].1.contains("Closed ETH"), "one person's replies stay in order: {r:?}");
    let _ = std::fs::remove_file(&claims);
}

/// Paper execution that panics on a BTC open, as a bug would.
struct PanicsOnBtc(Paper);

#[async_trait::async_trait]
impl Venue for PanicsOnBtc {
    fn label(&self) -> &'static str {
        self.0.label()
    }
    fn exchange(&self) -> Exchange {
        self.0.exchange()
    }
    fn spec(&self, m: &Market) -> Result<Spec, String> {
        self.0.spec(m)
    }
    async fn available_usd(&self) -> Result<f64, String> {
        self.0.available_usd().await
    }
    async fn open(&self, m: &Market, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        assert!(m.name() != "BTC", "a bug in the venue");
        self.0.open(m, side, usd, leverage).await
    }
    async fn close(&self, m: &Market) -> Result<Fill, String> {
        self.0.close(m).await
    }
}

#[tokio::test]
async fn a_panic_in_one_trade_never_blocks_the_person_or_the_workers() {
    let claims = temp("panic");
    let venue = Arc::new(PanicsOnBtc(Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(popdex_markets()), prices(), 1_000.0)));
    let (app, s) = rig_with(Some(venue), 1_000.0, &[ANA], &claims).await;
    add(&s, 1, ANA, "long btc 20$ 2x", 2);
    add(&s, 2, ANA, "long eth 20$ 2x", 1);
    assert_eq!(app.poll_once().await, 1, "the BTC trade died, the ETH one ran");
    let r = replies(&s);
    assert_eq!(r.len(), 1);
    assert!(r[0].1.contains("Long ETH"), "{r:?}");
    // and the same person trades again afterwards
    add(&s, 3, ANA, "close eth", 0);
    assert_eq!(app.poll_once().await, 1);
    assert!(replies(&s)[1].1.contains("Closed ETH"));
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn with_no_trade_waiting_the_workers_help_with_replies() {
    let claims = temp("replyhelp");
    let authors = [ANA, "222", "333", "444"];
    let (app, s) = rig_with(None, 1_000.0, &authors, &claims).await;
    s.lock().unwrap().reply_delay = Duration::from_millis(300);
    for (i, a) in authors.iter().enumerate() {
        add(&s, i as u64 + 1, a, "long btc 20$ 2x", 4 - i as i64);
    }
    let t = std::time::Instant::now();
    assert_eq!(app.poll_once().await, 4);
    let took = t.elapsed();
    assert!(took < Duration::from_millis(900), "4 replies of 300 ms in {took:?}: not one after another");
    assert_eq!(replies(&s).len(), 4);
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn authors_run_in_parallel_and_each_in_order() {
    let claims = temp("parallel");
    let venue: Arc<dyn Venue> =
        Arc::new(Slow(Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(popdex_markets()), prices(), 1_000.0), Duration::from_millis(300)));
    let (app, s) = rig_with(Some(venue), 1_000.0, &[ANA, "222"], &claims).await;
    add(&s, 1, ANA, "long btc 20$", 4);
    add(&s, 2, "222", "long eth 30$", 3);
    add(&s, 3, ANA, "close btc", 2);
    add(&s, 4, "222", "close eth", 1);
    let t = std::time::Instant::now();
    assert_eq!(app.poll_once().await, 4);
    let took = t.elapsed();
    assert!(took < Duration::from_millis(1_000), "4 orders of 300 ms in {took:?}: two authors at once");
    let r = replies(&s);
    let text = |prefix: &str| r.iter().filter(|(_, t)| t.contains(prefix)).count();
    assert_eq!((text("Long BTC"), text("Closed BTC"), text("Long ETH"), text("Closed ETH")), (1, 1, 1, 1), "{r:?}");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn subscriptions_are_created_once_with_the_user_token() {
    let (base, s) = serve().await;
    let x = XApi::new(&base, creds(), Some(BEARER.into())).unwrap();
    assert_eq!(x.me().await.unwrap(), (BOT.to_string(), "PinBot".to_string()));
    let subs = activity::ensure(&x, BOT, &[activity::MENTION, activity::REPLY]).await.unwrap();
    assert_eq!(subs.iter().map(|s| (s.id.as_str(), s.event_type.as_str())).collect::<Vec<_>>(), [("sub1", activity::MENTION), ("sub2", activity::REPLY)]);
    // the next start finds them in the list and creates nothing
    let again = activity::ensure(&x, BOT, &[activity::MENTION, activity::REPLY]).await.unwrap();
    assert_eq!(again.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["sub1", "sub2"]);
    assert_eq!(s.lock().unwrap().subscribe_calls, 2);
    let stored = s.lock().unwrap().subscriptions.clone();
    assert_eq!((stored[0]["filter"]["user_id"].as_str(), stored[0]["tag"].as_str()), (Some(BOT), Some(activity::TAG)));
    // without the app token the list fails; a duplicate on create counts as subscribed
    let no_bearer = XApi::new(&base, creds(), None).unwrap();
    assert_eq!(activity::ensure(&no_bearer, BOT, &[activity::MENTION]).await.unwrap().len(), 1);
    assert_eq!(s.lock().unwrap().subscriptions.len(), 2);
}

fn event(kind: &str, id: &str, author: &str, text: &str, extra: Value) -> String {
    let mut payload = post_json(id, author, text);
    if let (Some(p), Some(e)) = (payload.as_object_mut(), extra.as_object()) {
        p.extend(e.clone());
    }
    json!({"data": {"event_uuid": format!("ev{id}"), "created_at": "2026-11-27T10:00:00.000Z", "filter": {"user_id": BOT}, "event_type": kind,
        "tag": activity::TAG, "payload": payload, "includes": {"users": [{"id": author, "username": format!("user{author}")}]}}})
    .to_string()
}

#[tokio::test]
async fn the_activity_stream_pushes_mentions_through_the_whole_flow() {
    let claims = temp("stream");
    let (app, s) = rig(1_000.0, &claims).await;
    let base = s.lock().unwrap().base.clone();
    let id = snowflake(1, 1);
    let mention = event(activity::MENTION, &id, ANA, "@pinbot long btc 20$", json!({}));
    let (head, tail) = mention.split_at(mention.len() / 2);
    let reply_id = add(&s, 2, ANA, "@pinbot close btc", 1);
    let chunks = vec![
        "\r\n".to_string(), // keep-alive
        head.to_string(),   // one event split across two chunks
        format!("{tail}\r\n"),
        format!("{mention}\r\n"), // a repeat delivery
        "\r\n".to_string(),
        format!("{}\r\n", event(activity::MENTION, &snowflake(3, 1), STRANGER, "@pinbot long btc 20$", json!({}))),
        format!(
            "{}\r\n",
            event(activity::MENTION, &snowflake(4, 1), ANA, "RT @x: @pinbot long eth 20$", json!({"referenced_tweets": [{"type": "retweeted", "id": "5"}]}))
        ),
        format!("{}\r\n", event("profile.update.bio", &snowflake(5, 1), ANA, "new bio", json!({}))),
        // a reply to one of the bot's posts: "Replying to" is not a mention for X
        format!("{}\r\n", event(activity::REPLY, &reply_id, ANA, "@pinbot close btc", json!({"in_reply_to_user_id": BOT}))),
    ];
    s.lock().unwrap().stream_script.push_back(chunks);

    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let states = Arc::new(Mutex::new(Vec::new()));
    let st = states.clone();
    let runner = tokio::spawn(async move { activity::run(&base, BEARER, BOT, tx, move |up| st.lock().unwrap().push(up)).await });
    let mut handled = Vec::new();
    while let Some(m) = rx.recv().await {
        handled.push(app.dispatch(m).await.unwrap());
    }
    // the stream ended, the client reconnected asking for the minute it missed, and the
    // stand-in then refused it: the client stops instead of retrying a bad token
    assert!(matches!(runner.await.unwrap(), Stop::Refused(e) if e.contains("401")));
    assert!(matches!(states.lock().unwrap()[..], [Link::Up, Link::Down { .. }]));
    let queries = s.lock().unwrap().stream_queries.clone();
    assert_eq!((queries[0].get("backfill_minutes"), queries[1].get("backfill_minutes").map(String::as_str)), (None, Some("1")));

    assert_eq!(handled.iter().filter(|r| r.is_some()).count(), 2, "the repeat, the stranger, the repost and the bio change do nothing: {handled:?}");
    let r = replies(&s);
    assert_eq!((r[0].0.clone(), card(&r[0].1)), (id, "🟢 Long BTC · 1x\n💵 Size: $20.00\n🎯 Bought 0.0003 BTC at 60,010.00\n🏦 PopDEX paper".into()));
    assert_eq!(
        (r[1].0.clone(), card(&r[1].1)),
        (reply_id, "✅ Closed BTC long\n🎯 Sold 0.0003 BTC at 60,000.00\n📉 PnL: -$0.003 · ROE -0.02%\n🏦 PopDEX paper".into())
    );
    assert_eq!(s.lock().unwrap().post_reads, 0, "complete commands are not read again");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn chatter_gets_no_reply_no_second_read_no_model_and_no_claim() {
    let claims = temp("chatter");
    let (app, s) = rig(1_000.0, &claims).await;
    let id = snowflake(1, 1);
    for text in [
        "@pinbot gm",
        "@pinbot thanks!",
        "@pinbot btc to the moon",
        "@pinbot how do I start?",
        "@pinbot what is 50x?",
        "@pinbot gonna long btc tonight",
        "@pinbot should I short eth?",
        "@pinbot should I close btc?",
    ] {
        assert_eq!(app.dispatch(pushed(&id, ANA, text)).await.unwrap(), None, "{text}");
    }
    assert!(replies(&s).is_empty());
    assert!(app.accounts.users.by_x(ANA).unwrap().strikes.is_empty(), "talk is never a strike");
    let (reads, model_calls) = {
        let m = s.lock().unwrap();
        (m.post_reads, m.model_calls)
    };
    assert_eq!((reads, model_calls), (0, 0), "chatter and posts naming two exchanges are never read again, sent to the model or answered");
    // not claimed: the same post, read in full from another source, is still handled
    let mut full = pushed(&id, ANA, "@pinbot gm, long btc 20$");
    full.full_text = true;
    assert!(app.dispatch(full).await.unwrap().unwrap().contains("🟢 Long BTC · 1x\n💵 Size: $20.00"));
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn filtered_stream_rules_are_kept_in_sync() {
    let (base, s) = serve().await;
    let x = XApi::new(&base, creds(), Some(BEARER.into())).unwrap();
    {
        let mut m = s.lock().unwrap();
        m.rules.push(("old".into(), "@pinbot long (from:1)".into(), Some(filtered::TAG.into())));
        m.rules.push(("theirs".into(), "#something".into(), Some("another use".into())));
    }
    let wanted: Vec<(String, String)> =
        filtered::rules("pinbot", &[ANA.to_string(), "222".to_string()]).unwrap().into_iter().map(|r| (r, filtered::TAG.to_string())).collect();
    assert_eq!(wanted.len(), 1);
    let ids = filtered::sync(&x, &wanted).await.unwrap();
    let rules = s.lock().unwrap().rules.clone();
    assert_eq!(rules.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["theirs", "rule12"], "ours added, our stale one deleted, the other kept");
    assert_eq!(ids, HashSet::from(["rule12".to_string()]));
    // a restart with the same authors changes nothing
    assert_eq!(filtered::sync(&x, &wanted).await.unwrap(), ids);
    assert_eq!(s.lock().unwrap().rule_changes.len(), 2, "one add and one delete, the first time only");

    // the book follows the users: a trade rule once someone can trade, none before
    let book = RuleBook::new("pinbot");
    book.refresh(&x, &[]).await.unwrap();
    assert!(book.queries().is_empty(), "nobody ready: nothing is delivered at all");
    book.refresh(&x, &["555".to_string()]).await.unwrap();
    assert!(book.queries()[0].contains("from:555"));
    let rules = s.lock().unwrap().rules.clone();
    assert!(rules.iter().all(|r| r.0 == "theirs" || r.1 == book.queries()[0]), "the earlier trade rule is gone: {rules:?}");
}

#[tokio::test]
async fn the_filtered_stream_delivers_trades_and_a_search_catches_up_after_a_drop() {
    let claims = temp("filtered");
    let (app, s) = rig(1_000.0, &claims).await;
    let base = s.lock().unwrap().base.clone();
    let x = XApi::new(&base, creds(), Some(BEARER.into())).unwrap();
    let book = Arc::new(RuleBook::new("pinbot"));
    book.refresh(&x, &[ANA.to_string()]).await.unwrap();
    let queries = book.queries();
    let rule = s.lock().unwrap().rules.iter().find(|r| r.2.as_deref() == Some(filtered::TAG)).unwrap().0.clone();

    let line = |id: &str, rule: &str, text: &str| {
        json!({"data": post_json(id, ANA, text), "includes": {"users": [{"id": ANA, "username": "ana"}]}, "matching_rules": [{"id": rule, "tag": filtered::TAG}]})
            .to_string()
    };
    let live = snowflake(1, 1);
    let first = line(&live, &rule, "@pinbot long btc 20$");
    let (head, tail) = first.split_at(40);
    let other = line(&snowflake(2, 1), "another-rule", "@pinbot long eth 20$");
    s.lock().unwrap().filtered_script.push_back(vec!["\r\n".into(), head.to_string(), format!("{tail}\r\n"), format!("{other}\r\n")]);
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let links = Arc::new(Mutex::new(Vec::new()));
    let l = links.clone();
    let b = book.clone();
    let runner = tokio::spawn(async move { filtered::run(&x, BEARER, b, tx, move |link| l.lock().unwrap().push(link)).await });
    let mut handled = Vec::new();
    while let Some(m) = rx.recv().await {
        handled.push(app.dispatch(m).await.unwrap());
    }
    assert!(matches!(runner.await.unwrap(), Stop::Refused(e) if e.contains("401")));
    assert_eq!(handled.len(), 1, "a post only another rule matched is not ours");
    let first = replies(&s)[0].clone();
    assert_eq!((first.0, card(&first.1)), (live.clone(), "🟢 Long BTC · 1x\n💵 Size: $20.00\n🎯 Bought 0.0003 BTC at 60,010.00\n🏦 PopDEX paper".into()));
    assert!(matches!(links.lock().unwrap()[..], [Link::Up, Link::Down { .. }]));
    let q = s.lock().unwrap().filtered_queries.clone();
    assert!(q.len() == 2 && q.iter().all(|q| !q.contains_key("backfill_minutes")), "no backfill on pay-per-use: {q:?}");
    assert!(q[0]["tweet.fields"].contains("note_tweet"), "the full text of long posts is asked for");

    // what was posted during the drop comes back through recent search with the same rules:
    // every mention from a registered user is returned (and billed), a stranger's never is,
    // and only the trade is answered
    let missed = add(&s, 3, ANA, "@pinbot close btc", 1);
    add(&s, 4, ANA, "@pinbot gm", 1);
    add(&s, 6, ANA, "@pinbot btc to the moon", 1);
    add(&s, 7, ANA, "@pinbot long day", 1);
    add(&s, 5, STRANGER, "@pinbot long btc 20$", 1);
    s.lock().unwrap().posts.push((live.clone(), ANA.into(), "@pinbot long btc 20$".into()));
    assert_eq!(app.catch_up(&queries, now_secs() - 60).await.unwrap(), 1, "the stream's post is not handled twice");
    let second = replies(&s)[1].clone();
    assert_eq!(
        (second.0, card(&second.1)),
        (missed, "✅ Closed BTC long\n🎯 Sold 0.0003 BTC at 60,000.00\n📉 PnL: -$0.003 · ROE -0.02%\n🏦 PopDEX paper".into())
    );
    let m = s.lock().unwrap();
    assert_eq!(m.search_returned, 5, "the registered author's mentions, chatter included; never the stranger's");
    assert_eq!((m.searches.len(), m.searches[0]["query"].as_str()), (1, queries[0].as_str()), "one search, with the trade rule");
    assert_eq!(m.replies.len(), 2, "no reply to chatter");
    drop(m);
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn the_smallest_trade_counts_after_rounding_to_the_lot() {
    let claims = temp("min");
    let (app, s) = rig(1_000.0, &claims).await;
    let id = add(&s, 1, ANA, "@pinbot long btc 15$ pd", 1);
    let r = app.dispatch(pushed(&id, ANA, "@pinbot long btc 15$ pd")).await.unwrap().unwrap();
    assert_eq!(
        r, "⛔ Not executed\n📝 The smallest BTC trade is $15; BTC trades in steps of $6.00 at this price, so use $18.01 or more",
        "$15 of BTC rounds down to $12 on PopDEX"
    );
    let id = add(&s, 2, ANA, "@pinbot short eth 16$ pd", 1);
    let r = app.dispatch(pushed(&id, ANA, "@pinbot short eth 16$ pd")).await.unwrap().unwrap();
    assert_eq!(card(&r), "🔴 Short ETH · 1x\n💵 Size: $16.00\n🎯 Sold 0.005 ETH at 3,000.00\n🏦 PopDEX paper", "$15.00 after rounding is enough");
    let id = add(&s, 3, ANA, "@pinbot lb18.01", 1);
    let r = app.dispatch(pushed(&id, ANA, "@pinbot lb18.01")).await.unwrap().unwrap();
    assert_eq!(card(&r), "🟢 Long BTC · 1x\n💵 Size: $18.01\n🎯 Bought 0.0003 BTC at 60,010.00\n🏦 PopDEX paper", "the size the reply named is enough");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn each_user_trades_only_their_own_account() {
    let claims = temp("own");
    let (app, s) = rig_with(None, 1_000.0, &[ANA, "222"], &claims).await;
    let a = add(&s, 1, ANA, "@pinbot long btc 20$", 2);
    assert!(app.dispatch(pushed(&a, ANA, "@pinbot long btc 20$")).await.unwrap().unwrap().starts_with("🟢 Long BTC"));
    let b = add(&s, 2, "222", "@pinbot close btc", 1);
    assert_eq!(
        app.dispatch(pushed(&b, "222", "@pinbot close btc")).await.unwrap().unwrap(),
        "⛔ Not executed\n📝 There is no open BTC position",
        "Ana's position is not 222's"
    );
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn an_x_account_trades_one_wallet_and_only_if_allowed() {
    let claims = temp("link");
    let (app, _s) = rig_with(None, 1_000.0, &[], &claims).await;
    let ob = app.onboarding.clone();
    let now = bot_popdex::ws::now_ms();
    let (alice, bob) = (wallet_of("a11ce"), wallet_of("b0b"));
    assert_eq!(ob.link_x(&alice, "555", "carol", now).unwrap()["x"]["handle"], "carol");
    // the same X account connecting from another wallet moves there
    ob.link_x(&bob, "555", "carol", now).unwrap();
    assert_eq!((ob.status(&alice, now)["x"].clone(), ob.status(&bob, now)["x"]["handle"].clone()), (Value::Null, json!("carol")), "one X account, one wallet");
    let only = Onboarding::new(
        app.accounts.users.clone(),
        Arc::new(MasterKey::from_bytes(&MASTER).unwrap()),
        RestClient::with_base("http://127.0.0.1:9", shared_budget(10)).unwrap(),
        Network::Testnet,
        None,
        "pinbot",
        30,
        Linkers::Only(HashSet::from(["777".to_string()])),
    );
    assert_eq!(only.link_x(&alice, "555", "carol", now).unwrap_err().status, 403, "not on BOT_ALLOWED_AUTHORS");
    // a post that looks like the old link post is just chatter: never a trade, never answered
    assert_eq!(app.dispatch(pushed(&snowflake(1, 1), "555", "@pinbot #pinslink ABCDEFGHJK")).await.unwrap(), None);
    let _ = std::fs::remove_file(&claims);
}

struct Http {
    base: String,
    cookie: Option<String>,
    http: reqwest::Client,
}

/// A GET as the browser makes it on X's redirect back: the session cookie is not sent (it is
/// SameSite=Strict), only `cookie`. Returns the status and where it sends the browser.
async fn x_return(http: &reqwest::Client, url: &str, cookie: Option<&str>) -> (u16, String) {
    let mut rb = http.get(url);
    if let Some(c) = cookie {
        rb = rb.header("cookie", c);
    }
    let r = rb.send().await.unwrap();
    (r.status().as_u16(), r.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("").to_string())
}

fn query_of(url: &str) -> HashMap<String, String> {
    url.split_once('?').map(|(_, q)| form(q)).unwrap_or_default()
}

impl Http {
    async fn get(&self, path: &str) -> (u16, Value) {
        let mut rb = self.http.get(format!("{}/api{path}", self.base));
        if let Some(c) = &self.cookie {
            rb = rb.header("cookie", c);
        }
        let r = rb.send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }

    async fn post_with(&self, path: &str, body: Value, header: bool, origin: &str) -> (u16, Value, Option<String>) {
        let mut rb = self.http.post(format!("{}/api{path}", self.base)).header("origin", origin).json(&body);
        if header {
            rb = rb.header("x-bot", "1");
        }
        if let Some(c) = &self.cookie {
            rb = rb.header("cookie", c);
        }
        let r = rb.send().await.unwrap();
        let set = r.headers().get("set-cookie").and_then(|v| v.to_str().ok()).map(str::to_string);
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null), set)
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let (s, v, _) = self.post_with(path, body, true, &self.base.clone()).await;
        (s, v)
    }
}

fn sign_action(key: &PrivateKeySigner, call: &Value, nonce: u64, chain: u64) -> String {
    let action = UserAction {
        targetChainId: Network::Testnet.chain_id(),
        to: call["to"].as_str().unwrap().parse::<Address>().unwrap(),
        nonce,
        gasLimit: eip712::DEFAULT_GAS_LIMIT,
        data: call["data"].as_str().unwrap().parse::<Bytes>().unwrap(),
    };
    let sig = key.sign_hash_sync(&eip712::signing_hash(&action, chain)).unwrap();
    format!("0x{}", hex::encode(sig.as_bytes()))
}

/// pinsider.bot and bot.pinsider.org: one server, each address a whole site of its own. Here
/// 127.0.0.1 is the main address and localhost the second, on the same port.
#[tokio::test]
async fn the_site_answers_on_each_of_its_addresses_on_its_own() {
    let claims = temp("two-addresses");
    let (app, s) = rig(1_000.0, &claims).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (main, other) = (format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}"));
    let base = s.lock().unwrap().base.clone();
    let x_login = Arc::new(bot::xlogin::XLogin::new(&base, bot::xlogin::AUTHORIZE_URL, "cid", "csecret").unwrap());
    let site = Arc::new(Site::new(app.onboarding.clone(), x_login, &[9u8; 32], &main, json!({"bot": "pinbot"})).also_at(std::slice::from_ref(&other)));
    tokio::spawn(async move { axum::serve(listener, web::router(site).into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() });
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let user = PrivateKeySigner::random();
    let nonce_on = async |host: &str| -> Value {
        let url = format!("{main}/api/auth/nonce?address={:#x}", user.address());
        http.get(url).header("host", host).send().await.unwrap().json().await.unwrap()
    };
    let signed = |n: &Value, uri: &str| {
        let message = format!(
            "{} wants you to sign in with your Ethereum account:\n{}\n\nSign in to PINS.\n\nURI: {uri}\nVersion: 1\nChain ID: 1\nNonce: {}\nIssued At: {}",
            n["domain"].as_str().unwrap(),
            n["address"].as_str().unwrap(),
            n["nonce"].as_str().unwrap(),
            format_time(now_secs())
        );
        let signature = format!("0x{}", hex::encode(user.sign_message_sync(message.as_bytes()).unwrap().as_bytes()));
        json!({"message": message, "signature": signature})
    };

    // the sign-in message names the address the page is on
    let n = nonce_on(&format!("127.0.0.1:{port}")).await;
    assert_eq!((n["domain"].as_str(), n["uri"].as_str()), (Some(format!("127.0.0.1:{port}").as_str()), Some(main.as_str())));
    let n = nonce_on(&format!("localhost:{port}")).await;
    assert_eq!((n["domain"].as_str(), n["uri"].as_str()), (Some(format!("localhost:{port}").as_str()), Some(other.as_str())));
    let body = signed(&n, &other);

    // a message for the second address is refused on the main one, and from anywhere else
    let mut web = Http { base: main.clone(), cookie: None, http: http.clone() };
    let (status, err, _) = web.post_with("/auth/sign-in", body.clone(), true, &main).await;
    assert_eq!(status, 401, "{err}");
    assert!(err.to_string().contains("the message is for"), "{err}");
    assert_eq!(web.post_with("/auth/sign-in", body.clone(), true, "https://evil.example").await.0, 403);
    // and signs in on its own
    let (status, me, cookie) = web.post_with("/auth/sign-in", body, true, &other).await;
    assert_eq!((status, me["wallet"].as_str()), (200, Some(format!("{:#x}", user.address()).as_str())));
    web.cookie = Some(cookie.unwrap().split(';').next().unwrap().to_string());

    // Connect X from the second address goes out and comes back there
    let (status, start, flow) = web.post_with("/x/connect", json!({}), true, &other).await;
    assert_eq!(status, 200);
    let q = query_of(start["url"].as_str().unwrap());
    assert_eq!(q["redirect_uri"], format!("{other}/api/x/callback"));
    // the stand-in X checks that the token exchange names the same callback
    s.lock().unwrap().oauth = Some((q["code_challenge"].clone(), q["redirect_uri"].clone()));
    let flow = flow.unwrap().split(';').next().unwrap().to_string();
    let back = format!("{main}/api/x/callback?state={}&code=good-code", q["state"]);
    assert_eq!(x_return(&http, &back, Some(&flow)).await, (303, "/?x=linked".into()), "a relative return: the browser stays on its address");

    // the main address still works as before
    let (status, start, _) = web.post_with("/x/connect", json!({}), true, &main).await;
    assert_eq!((status, query_of(start["url"].as_str().unwrap())["redirect_uri"].clone()), (200, format!("{main}/api/x/callback")));
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn a_user_onboards_on_the_site_trades_their_own_account_and_leaves() {
    let claims = temp("onboard");
    let (app, s) = rig(1_000.0, &claims).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site_url = format!("http://{}", listener.local_addr().unwrap());
    let base = s.lock().unwrap().base.clone();
    let x_login = Arc::new(bot::xlogin::XLogin::new(&base, bot::xlogin::AUTHORIZE_URL, "cid", "csecret").unwrap());
    let site = Arc::new(Site::new(app.onboarding.clone(), x_login, &[9u8; 32], &site_url, json!({"bot": "pinbot"})));
    tokio::spawn(async move { axum::serve(listener, web::router(site).into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() });
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let mut web = Http { base: site_url.clone(), cookie: None, http: http.clone() };
    let user = PrivateKeySigner::random();
    let wallet = format!("{:#x}", user.address());

    // 1. sign in with the wallet
    let (_, n) = web.get(&format!("/auth/nonce?address={wallet}")).await;
    assert_eq!(n["address"].as_str().unwrap(), user.address().to_checksum(None), "the message gets the checksummed address");
    let message = format!(
        "{} wants you to sign in with your Ethereum account:\n{}\n\nSign in to PINS.\n\nURI: {site_url}\nVersion: 1\nChain ID: 1\nNonce: {}\nIssued At: {}",
        n["domain"].as_str().unwrap(),
        n["address"].as_str().unwrap(),
        n["nonce"].as_str().unwrap(),
        format_time(now_secs())
    );
    let signature = format!("0x{}", hex::encode(user.sign_message_sync(message.as_bytes()).unwrap().as_bytes()));
    let body = json!({"message": message, "signature": signature});
    assert_eq!(web.post_with("/auth/sign-in", body.clone(), false, &site_url).await.0, 403, "writes need the x-bot header");
    assert_eq!(web.post_with("/auth/sign-in", body.clone(), true, "https://evil.example").await.0, 403, "and this site's origin");
    let (status, me, cookie) = web.post_with("/auth/sign-in", body.clone(), true, &site_url).await;
    assert_eq!((status, me["wallet"].as_str()), (200, Some(wallet.as_str())));
    let cookie = cookie.unwrap();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"), "{cookie}");
    assert_eq!(web.post_with("/auth/sign-in", body, true, &site_url).await.0, 401, "a nonce signs in once");
    assert_eq!(web.get("/me").await.0, 401, "no cookie, no session");
    web.cookie = Some(cookie.split(';').next().unwrap().to_string());
    assert_eq!(web.get("/me").await.1["wallet"].as_str(), Some(wallet.as_str()));

    // 2. Connect X: X's consent page, read-only scopes, then back to the site
    let (status, start, flow_cookie) = web.post_with("/x/connect", json!({}), true, &site_url).await;
    assert_eq!(status, 200);
    let url = start["url"].as_str().unwrap().to_string();
    let q = query_of(&url);
    assert!(url.starts_with("https://x.com/i/oauth2/authorize?"), "{url}");
    assert_eq!((q["scope"].as_str(), q["code_challenge_method"].as_str()), ("tweet.read users.read", "S256"));
    assert_eq!(q["redirect_uri"], format!("{site_url}/api/x/callback"));
    let flow_cookie = flow_cookie.unwrap();
    assert!(flow_cookie.contains("HttpOnly") && flow_cookie.contains("SameSite=Lax"), "{flow_cookie}");
    let flow = flow_cookie.split(';').next().unwrap().to_string();
    assert_eq!(flow, format!("bot_xflow={}", q["state"]));
    s.lock().unwrap().oauth = Some((q["code_challenge"].clone(), q["redirect_uri"].clone()));
    let back = |extra: &str| format!("{site_url}/api/x/callback?state={}&code=good-code{extra}", q["state"]);
    assert_eq!(x_return(&http, &back(""), None).await, (303, "/?x=failed".into()), "a return without this browser's flow cookie links nothing");
    assert_eq!(web.get("/me").await.1["x"], Value::Null);
    assert_eq!(x_return(&http, &back(""), Some(&flow)).await, (303, "/?x=linked".into()));
    assert_eq!(web.get("/me").await.1["x"]["handle"], "carol");
    assert_eq!(s.lock().unwrap().revoked, ["user-token"], "the X token is revoked right after reading the account");
    assert_eq!(x_return(&http, &back(""), Some(&flow)).await, (303, "/?x=failed".into()), "a flow works once");
    assert_eq!(x_return(&http, &format!("{site_url}/api/x/callback?error=access_denied&state=x"), Some(&flow)).await, (303, "/?x=denied".into()));
    let trade = || pushed(&snowflake(9, 0), "555", "@pinbot long eth 30$ pd");
    assert_eq!(
        app.dispatch(trade()).await.unwrap().unwrap(),
        "⛔ Not executed\n📝 PopDEX access is not approved; approve it on the PINS site",
        "linked, not set up yet: a try at a trade gets the reason"
    );

    // 3. the trading agent: only the prepared call can be signed, only by this wallet
    let (_, prep) = web.post("/agent/prepare", json!({})).await;
    let step = prep["step"].clone();
    assert_eq!((step["kind"].as_str(), step["call"]["to"].as_str()), (Some("approve_agent"), Some("0x0000000000000000000000000000000000001008")));
    let call = step["call"].clone();
    assert_eq!(
        web.post("/tx/typed-data", json!({"to": call["to"], "data": "0x1234", "nonce": 0, "signature_chain_id": 1})).await.0,
        400,
        "not a prepared call"
    );
    let (st, typed) = web.post("/tx/typed-data", json!({"to": call["to"], "data": call["data"], "nonce": 3, "signature_chain_id": 1})).await;
    assert_eq!((st, typed["primaryType"].as_str()), (200, Some("UserAction")));
    let other = PrivateKeySigner::random();
    let tx = |sig: String| json!({"to": call["to"], "data": call["data"], "nonce": 3, "signature_chain_id": 1, "signature": sig});
    assert_eq!(web.post("/tx/encode", tx(sign_action(&other, &call, 3, 1))).await.0, 400, "signed by another wallet");
    let (st, enc) = web.post("/tx/encode", tx(sign_action(&user, &call, 3, 1))).await;
    assert!(st == 200 && enc["raw"].as_str().unwrap().starts_with("0x7f"), "{enc}");
    // the page sent it; PopDEX now lists the agent
    let agent = step["agent"].as_str().unwrap().to_string();
    let listed =
        json!({"agent": agent, "expiresAt": (bot_popdex::ws::now_ms() + 30 * 86_400_000).to_string(), "name": "PINS", "isExpired": false, "agentType": "0"});
    s.lock().unwrap().pd_agents.insert(wallet.clone(), vec![listed]);
    // pressed again before the confirm went through: PopDEX lists it, so nothing to sign again
    assert_eq!(web.post("/agent/prepare", json!({})).await.1["step"], Value::Null, "an approved agent is never prepared twice");
    let (_, me) = web.post("/confirm", json!({})).await;
    assert_eq!((me["popdex"]["agent"]["status"].as_str(), me["ready"].as_bool()), (Some("active"), Some(false)), "the fee is not authorized yet");
    assert_eq!(web.post("/agent/prepare", json!({})).await.1["step"], Value::Null, "nothing more to sign");

    // 4. the fee: exactly our rate, futures only
    let (_, fee) = web.post("/fee/prepare", json!({})).await;
    assert_eq!((fee["step"]["kind"].as_str(), fee["step"]["call"]["to"].as_str()), (Some("authorize_fee"), Some("0x0000000000000000000000000000000000001012")));
    s.lock().unwrap().pd_builders.insert(wallet.clone(), vec![json!({"builderWalletId": BUILDER, "spotMaxFeeRate": "0", "futuresMaxFeeRate": "0.001"})]);
    let (_, me) = web.post("/confirm", json!({})).await;
    assert_eq!((me["popdex"]["fee"]["authorized"].as_bool(), me["popdex"]["ready"].as_bool(), me["ready"].as_bool()), (Some(true), Some(true), Some(true)));
    assert_eq!(me["default_venue"].as_str(), Some("PopDEX"));

    // 5. her venue is warm and her trade runs on her own account
    assert_eq!(app.accounts.sync(bot_popdex::ws::now_ms()), 2, "Ana and Carol");
    assert_eq!(card(&app.dispatch(trade()).await.unwrap().unwrap()), "🟢 Long ETH · 1x\n💵 Size: $30.00\n🎯 Bought 0.009 ETH at 3,001.00\n🏦 PopDEX paper");
    let unnamed = pushed(&snowflake(11, 0), "555", "@pinbot le30");
    assert_eq!(
        card(&app.dispatch(unnamed).await.unwrap().unwrap()),
        "🟢 Long ETH · 1x\n💵 Size: $30.00\n🎯 Bought 0.009 ETH at 3,001.00\n🏦 PopDEX paper",
        "turbo, no exchange named: PopDEX"
    );
    // the agent key is on disk only sealed
    let u = app.accounts.users.get(&wallet).unwrap();
    let key = Onboarding::open_agent(&MasterKey::from_bytes(&MASTER).unwrap(), &u).unwrap();
    assert_eq!(format!("{:#x}", key.address()), agent);
    let file = String::from_utf8_lossy(&std::fs::read(claims.with_extension("users.redb")).unwrap()).to_string();
    assert!(!file.contains(&hex::encode(key.to_bytes())), "the private key never appears in the store");
    let audit = std::fs::read_to_string(claims.with_extension("audit.log")).unwrap();
    assert!(audit.contains("agent.created") && audit.contains("x.linked") && !audit.contains(&hex::encode(key.to_bytes())));

    // 6. leaving: revoke the agent and the fee, then the key is dropped
    let (_, leave) = web.post("/leave/prepare", json!({})).await;
    let kinds: Vec<&str> = leave["calls"].as_array().unwrap().iter().map(|c| c["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["revoke_agent", "revoke_fee"]);
    {
        let mut m = s.lock().unwrap();
        m.pd_agents.insert(wallet.clone(), vec![]);
        m.pd_builders.insert(wallet.clone(), vec![]);
    }
    let (_, me) = web.post("/confirm", json!({})).await;
    assert_eq!(
        (me["popdex"]["agent"]["status"].as_str(), me["popdex"]["fee"]["authorized"].as_bool(), me["ready"].as_bool()),
        (Some("revoked"), Some(false), Some(false))
    );
    assert!(app.accounts.users.get(&wallet).unwrap().agent.unwrap().sealed.is_none(), "the revoked key is gone from the store");
    assert_eq!(app.accounts.sync(bot_popdex::ws::now_ms()), 1);
    let again = pushed(&snowflake(10, 0), "555", "@pinbot long eth 30$ p");
    assert!(app.dispatch(again).await.unwrap().unwrap().starts_with("⛔ Not executed\n📝 PopDEX access is not approved"));
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn processing_time_per_mention() {
    let claims = temp("timing");
    let (app, s) = rig(1_000_000.0, &claims).await;
    let mut times = Vec::new();
    for i in 0..50u64 {
        let text = if i % 2 == 0 { "@pinbot long btc 20$ 2x" } else { "@pinbot close btc" };
        let t = std::time::Instant::now();
        assert!(app.dispatch(pushed(&snowflake(i, 0), ANA, text)).await.unwrap().is_some());
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    eprintln!(
        "per mention (claim, parse, resolve, paper fill, signed reply to a local X): p50 {:.2} ms, p95 {:.2} ms, max {:.2} ms",
        times[25], times[47], times[49]
    );
    assert!(times[25] < 50.0);
    assert_eq!(replies(&s).len(), 50);
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn every_page_of_popdex_leverage_tiers_is_read() {
    let (base, _s) = serve().await;
    let rest = RestClient::with_base(&base, shared_budget(700)).unwrap();
    let tiers = rest.futures_tiers().await.unwrap();
    assert_eq!(tiers.len(), 45, "PopDEX sends 20 a page: the first page alone left most markets on a default leverage");
    assert_eq!((tiers[0].symbol.as_str(), tiers[44].symbol.as_str()), ("M0USDT", "M44USDT"));
}

#[tokio::test]
async fn two_unreadable_turbo_commands_block_the_user_until_the_admin_unblocks() {
    let claims = temp("strikes");
    let (app, s) = rig(1_000.0, &claims).await;
    let now = bot_popdex::ws::now_ms();
    // a word is chatter, never a strike
    assert_eq!(app.dispatch(pushed(&snowflake(1, 1), ANA, "@pinbot lmao")).await.unwrap(), None);
    // a turbo try with a digit that does not read: claimed, no reply, one strike, counted once
    let first = snowflake(2, 1);
    assert_eq!(app.dispatch(pushed(&first, ANA, "@pinbot lzzz50 🚀")).await.unwrap(), Some(String::new()));
    assert_eq!(app.dispatch(pushed(&first, ANA, "@pinbot lzzz50 🚀")).await.unwrap(), None, "the same post from a search does not count twice");
    let u = app.accounts.users.by_x(ANA).unwrap();
    assert_eq!((u.strikes.len(), u.is_blocked()), (1, false));
    assert!(u.strikes[0].reason.contains("unknown market code"), "{}", u.strikes[0].reason);
    // a good trade in between: no amount is the whole balance
    let mut whole = pushed(&snowflake(3, 1), ANA, "@pinbot l10b");
    whole.full_text = true;
    let r = app.dispatch(whole).await.unwrap().unwrap();
    assert!(r.starts_with("🟢 Long BTC · 10x\n💵 Size: $9,803.92\n") && r.contains("\n📝 All of your $1,000.00 balance\n"), "{r}");
    // the second strike blocks, still without a reply
    assert_eq!(app.dispatch(pushed(&snowflake(4, 1), ANA, "@pinbot l0b50")).await.unwrap(), Some(String::new()));
    let u = app.accounts.users.by_x(ANA).unwrap();
    assert!(u.is_blocked() && u.strikes.len() == 2);
    assert_eq!(replies(&s).len(), 1, "only the good trade was answered");
    // blocked: nothing at all, and out of the stream rules (no more billed reads)
    assert_eq!(app.dispatch(pushed(&snowflake(5, 1), ANA, "@pinbot cb")).await.unwrap(), None);
    assert!(app.accounts.users.tradeable(now, app.accounts.terms()).is_empty());
    // the site shows why, so the user knows to message the admin
    let status = app.onboarding.status(&wallet_of(ANA), now);
    assert_eq!(status["strikes"].as_array().unwrap().len(), 2);
    assert!(status["blocked_ms"].is_number() && status["ready"] == false, "{status}");
    assert!(status["strikes"][1]["reason"].as_str().unwrap().contains("leverage 0"));
    // the admin unblocks: strikes cleared, trading again
    app.accounts.users.unblock("@user111", now).unwrap();
    app.accounts.sync(now);
    assert_eq!(app.accounts.users.tradeable(now, app.accounts.terms()), [ANA]);
    let r = app.dispatch(pushed(&snowflake(6, 1), ANA, "@pinbot cb")).await.unwrap().unwrap();
    assert!(r.starts_with("✅ Closed BTC long"), "{r}");
    assert!(app.accounts.users.by_x(ANA).unwrap().strikes.is_empty());
    let audit = std::fs::read_to_string(claims.with_extension("audit.log")).unwrap();
    assert!(audit.contains("\"strike\"") && audit.contains("\"blocked\"") && audit.contains("\"unblocked\""));
    let _ = std::fs::remove_file(&claims);
}
