//! The MVP flow end to end against a stand-in for the X API (which re-checks every OAuth
//! signature and Bearer token, and streams Activity API events in chunks) and the model
//! sidecar, with PopDEX paper execution on fixed prices.

use std::collections::{HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use pinmaker_mvp::activity;
use pinmaker_mvp::config::ReplyMode;
use pinmaker_mvp::filtered;
use pinmaker_mvp::markets::{MarketInfo, Markets};
use pinmaker_mvp::mentions::{MentionRef, SNOWFLAKE_EPOCH_MS, format_time, parse_time, snowflake_secs};
use pinmaker_mvp::oauth1::{self, Credentials};
use pinmaker_mvp::pipeline::{App, Health};
use pinmaker_mvp::prices::PriceBook;
use pinmaker_mvp::push::{Link, Stop};
use pinmaker_mvp::reply::Replier;
use pinmaker_mvp::resolve::{ModelClient, Resolver};
use pinmaker_mvp::state::ClaimLog;
use pinmaker_mvp::venues::popdex::PopdexPaper;
use pinmaker_mvp::venues::{Fill, Venue};
use pinmaker_mvp::xapi::{Since, XApi};
use serde_json::{Value, json};

const BOT: &str = "7";
const ANA: &str = "111";
const STRANGER: &str = "999";
const BEARER: &str = "app-token";

fn creds() -> Credentials {
    Credentials { consumer_key: "ck".into(), consumer_secret: "cs".into(), token: "7-tok".into(), token_secret: "ts".into() }
}

fn now_secs() -> i64 {
    pinmaker_popdex::ws::now_ms() / 1000
}

#[derive(Default)]
struct Mock {
    base: String,
    /// (id, author, text) as X serves them
    posts: Vec<(String, String, String)>,
    replies: Vec<(String, String)>,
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
    let mut m = s.lock().unwrap();
    if !signed(&m, "POST", "/2/tweets", &[], &headers) {
        return unauthorized();
    }
    let to = body["reply"]["in_reply_to_tweet_id"].as_str().unwrap().to_string();
    m.replies.push((to, body["text"].as_str().unwrap().to_string()));
    let id = format!("r{}", m.replies.len());
    Json(json!({"data": {"id": id, "text": body["text"]}})).into_response()
}

async fn me(State(s): State<S>, headers: HeaderMap) -> Response {
    let m = s.lock().unwrap();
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

/// A rough stand-in for X's matching: the bot is mentioned, the author is in a `from:`, and a
/// trade word is in the text.
fn rule_matches(query: &str, author: &str, text: &str) -> bool {
    let words = ["long", "short", "close", "btc", "eth"];
    let t = text.to_lowercase();
    (query.contains(&format!("from:{author} ")) || query.contains(&format!("from:{author})")))
        && t.contains("@pinbot")
        && t.split_whitespace().any(|w| words.contains(&w))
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
    rig_with(Arc::new(PopdexPaper::new(prices(), balance)), &[ANA], claims).await
}

fn prices() -> PriceBook {
    let prices = PriceBook::default();
    let now = pinmaker_popdex::ws::now_ms();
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
        .with_state(s.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (base, s)
}

async fn rig_with(venue: Arc<dyn Venue>, authors: &[&str], claims: &Path) -> (Arc<App>, S) {
    let (base, s) = serve().await;
    let markets = Markets::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/markets.toml")).unwrap();
    let x = Arc::new(XApi::new(&base, creds(), Some(BEARER.into())).unwrap());
    let app = Arc::new(App {
        bot_handle: "pinbot".into(),
        bot_user_id: BOT.into(),
        allowed_authors: authors.iter().map(|a| a.to_string()).collect::<HashSet<_>>(),
        max_age_secs: 600,
        max_leverage: 20,
        x: x.clone(),
        resolver: Resolver { model: Some(ModelClient::new(&base, 0.85).unwrap()), max_trade_usd: 100.0, max_leverage: 20 },
        popdex: venue,
        markets,
        replier: Replier::new(ReplyMode::Post, x),
        claims: Mutex::new(ClaimLog::open(claims).unwrap()),
        health: Mutex::new(Health::default()),
        since: Mutex::new(Since::Time(now_secs() - 600)),
        resume_at_ms: Mutex::new(0),
        queues: Mutex::new(Default::default()),
    });
    (app, s)
}

/// A snowflake id for a post `age_secs` old (X ids carry their creation time).
fn snowflake(seq: u64, age_secs: i64) -> String {
    let created_ms = pinmaker_popdex::ws::now_ms() - age_secs * 1000;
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
        repost: false,
        full_text: false,
    }
}

fn replies(s: &S) -> Vec<(String, String)> {
    s.lock().unwrap().replies.clone()
}

fn temp(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("pmx-flow-{name}-{}", std::process::id()));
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
    let last = add(&s, 5, ANA, "@pinbot close btc", 1);
    assert_eq!(app.poll_once().await, 4, "the stranger's post is not handled");

    let r = replies(&s);
    assert_eq!(r.len(), 4);
    assert_eq!(r[0], (first.clone(), "Long BTC $20.00 at 10x on PopDEX paper: bought 0.0003 at ~60,010.".into()));
    assert_eq!(r[1].1, "Short ETH $50.00 at 1x on PopDEX paper: sold 0.016 at ~3,000.");
    assert_eq!(r[3].1, "Closed BTC on PopDEX paper: sold 0.0003 at ~60,000.");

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
    add(&s, 1, ANA, "long btc 50$", 3);
    add(&s, 2, ANA, "long eth 100$", 2);
    add(&s, 3, ANA, "long btc 50$ 50x", 1);
    app.poll_once().await;
    let r = replies(&s);
    assert_eq!(r[0].1, "Long BTC $50.00 at 5x (implied by size over balance) on PopDEX paper: bought 0.0008 at ~60,010.");
    assert!(r[1].1.starts_with("Not executed: $100.00 on $"), "{}", r[1].1);
    assert!(r[1].1.contains("above the 20x limit"), "{}", r[1].1);
    assert_eq!(r[2].1, "Not executed: 50x is above the 20x limit.");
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
    assert!(r[0].1.starts_with("Long BTC $20.00 at 1x on PopDEX paper"), "{}", r[0].1);
    assert!(r[1].1.starts_with("Not executed: I could not tell"), "low confidence is not used: {}", r[1].1);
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
    assert!(app.dispatch(pushed(&id, ANA, "@pinbot long btc 20$")).await.unwrap().unwrap().starts_with("Long BTC $20.00"));
    assert_eq!(reads(&s), 0);

    // a pushed mention that is not a complete command is read in full once
    let id = add(&s, 2, ANA, "@pinbot short eth", 1);
    s.lock().unwrap().post_override = Some((id.clone(), "@pinbot short eth 50 PD".into()));
    assert_eq!(app.dispatch(pushed(&id, ANA, "@pinbot short eth")).await.unwrap().unwrap(), "Short ETH $50.00 at 1x on PopDEX paper: sold 0.016 at ~3,000.");
    assert_eq!(reads(&s), 1);

    // a post X cannot find falls back to the delivered text
    let r = app.dispatch(pushed(&snowflake(3, 1), ANA, "@pinbot short btc")).await.unwrap().unwrap();
    assert!(r.starts_with("Not executed"), "{r}");
    assert_eq!(reads(&s), 2);

    // the poll asks for the full text already, so an incomplete command there is not re-read
    add(&s, 4, ANA, "@pinbot short eth", 1);
    app.poll_once().await;
    assert_eq!(reads(&s), 2);
    assert!(replies(&s).last().unwrap().1.starts_with("Not executed"));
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
struct Slow(PopdexPaper, Duration);

#[async_trait::async_trait]
impl Venue for Slow {
    fn label(&self) -> &'static str {
        "PopDEX paper"
    }
    async fn available_usd(&self) -> Result<f64, String> {
        self.0.available_usd().await
    }
    async fn open(&self, m: &MarketInfo, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        tokio::time::sleep(self.1).await;
        self.0.open(m, side, usd, leverage).await
    }
    async fn close(&self, m: &MarketInfo) -> Result<Fill, String> {
        tokio::time::sleep(self.1).await;
        self.0.close(m).await
    }
}

#[tokio::test]
async fn authors_run_in_parallel_and_each_in_order() {
    let claims = temp("parallel");
    let venue: Arc<dyn Venue> = Arc::new(Slow(PopdexPaper::new(prices(), 1_000.0), Duration::from_millis(300)));
    let (app, s) = rig_with(venue, &[ANA, "222"], &claims).await;
    add(&s, 1, ANA, "long btc 20$", 4);
    add(&s, 2, "222", "long eth 30$", 3);
    add(&s, 3, ANA, "close btc", 2);
    add(&s, 4, "222", "close eth", 1);
    let t = std::time::Instant::now();
    assert_eq!(app.poll_once().await, 4);
    let took = t.elapsed();
    assert!(took < Duration::from_millis(1_000), "4 orders of 300 ms in {took:?}: two authors at once");
    let r = replies(&s);
    let text = |prefix: &str| r.iter().filter(|(_, t)| t.starts_with(prefix)).count();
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
    assert_eq!(r[0], (id, "Long BTC $20.00 at 1x on PopDEX paper: bought 0.0003 at ~60,010.".into()));
    assert_eq!(r[1], (reply_id, "Closed BTC on PopDEX paper: sold 0.0003 at ~60,000.".into()));
    assert_eq!(s.lock().unwrap().post_reads, 0, "complete commands are not read again");
    let _ = std::fs::remove_file(&claims);
}

#[tokio::test]
async fn chatter_gets_no_reply_no_second_read_no_model_and_no_claim() {
    let claims = temp("chatter");
    let (app, s) = rig(1_000.0, &claims).await;
    let id = snowflake(1, 1);
    for text in ["@pinbot gm", "@pinbot thanks!", "@pinbot btc to the moon", "@pinbot how do I start?", "@pinbot what is 50x?"] {
        assert_eq!(app.dispatch(pushed(&id, ANA, text)).await.unwrap(), None, "{text}");
    }
    assert!(replies(&s).is_empty());
    let (reads, model_calls) = {
        let m = s.lock().unwrap();
        (m.post_reads, m.model_calls)
    };
    assert_eq!((reads, model_calls), (0, 0), "chatter is never read again or sent to the model");
    // not claimed: the same post, read in full from another source, is still handled
    let mut full = pushed(&id, ANA, "@pinbot gm, long btc 20$");
    full.full_text = true;
    assert!(app.dispatch(full).await.unwrap().unwrap().starts_with("Long BTC $20.00"));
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
    let wanted = filtered::rules("pinbot", &[ANA.to_string(), "222".to_string()]).unwrap();
    assert_eq!(wanted.len(), 1);
    let ids = filtered::sync(&x, &wanted).await.unwrap();
    let rules = s.lock().unwrap().rules.clone();
    assert_eq!(rules.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["theirs", "rule12"], "ours added, our stale one deleted, the other kept");
    assert_eq!(ids, HashSet::from(["rule12".to_string()]));
    // a restart with the same authors changes nothing
    assert_eq!(filtered::sync(&x, &wanted).await.unwrap(), ids);
    assert_eq!(s.lock().unwrap().rule_changes.len(), 2, "one add and one delete, the first time only");
}

#[tokio::test]
async fn the_filtered_stream_delivers_trades_and_a_search_catches_up_after_a_drop() {
    let claims = temp("filtered");
    let (app, s) = rig(1_000.0, &claims).await;
    let base = s.lock().unwrap().base.clone();
    let x = XApi::new(&base, creds(), Some(BEARER.into())).unwrap();
    let queries = filtered::rules("pinbot", &[ANA.to_string()]).unwrap();
    let ids = filtered::sync(&x, &queries).await.unwrap();
    let rule = ids.iter().next().unwrap().clone();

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
    let runner = tokio::spawn(async move { filtered::run(&x, BEARER, ids, tx, move |link| l.lock().unwrap().push(link)).await });
    let mut handled = Vec::new();
    while let Some(m) = rx.recv().await {
        handled.push(app.dispatch(m).await.unwrap());
    }
    assert!(matches!(runner.await.unwrap(), Stop::Refused(e) if e.contains("401")));
    assert_eq!(handled.len(), 1, "a post only another rule matched is not ours");
    assert_eq!(replies(&s)[0], (live.clone(), "Long BTC $20.00 at 1x on PopDEX paper: bought 0.0003 at ~60,010.".into()));
    assert!(matches!(links.lock().unwrap()[..], [Link::Up, Link::Down { .. }]));
    let q = s.lock().unwrap().filtered_queries.clone();
    assert!(q.len() == 2 && q.iter().all(|q| !q.contains_key("backfill_minutes")), "no backfill on pay-per-use: {q:?}");
    assert!(q[0]["tweet.fields"].contains("note_tweet"), "the full text of long posts is asked for");

    // what was posted during the drop comes back through recent search with the same rules:
    // X has chatter and a stranger's post too, but never returns (or bills) them
    let missed = add(&s, 3, ANA, "@pinbot close btc", 1);
    add(&s, 4, ANA, "@pinbot gm", 1);
    add(&s, 5, STRANGER, "@pinbot long btc 20$", 1);
    s.lock().unwrap().posts.push((live.clone(), ANA.into(), "@pinbot long btc 20$".into()));
    assert_eq!(app.catch_up(&queries, now_secs() - 60).await.unwrap(), 1, "the stream's post is not handled twice");
    assert_eq!(replies(&s)[1], (missed, "Closed BTC on PopDEX paper: sold 0.0003 at ~60,000.".into()));
    let m = s.lock().unwrap();
    assert_eq!(m.search_returned, 2, "only trades from allowed authors are read");
    assert_eq!(m.searches[0]["query"], queries[0]);
    assert_eq!(m.replies.len(), 2, "no reply to chatter");
    drop(m);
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
