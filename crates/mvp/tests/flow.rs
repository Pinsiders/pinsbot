//! The MVP flow end to end against stand-ins for twitterapi.io, FxTwitter, the X API (which
//! re-checks every OAuth signature) and the model sidecar, with PopDEX paper execution on
//! fixed prices.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use pinmaker_mvp::config::ReplyMode;
use pinmaker_mvp::fx::FxClient;
use pinmaker_mvp::markets::Markets;
use pinmaker_mvp::mentions::MentionFeed;
use pinmaker_mvp::oauth1::{self, Credentials};
use pinmaker_mvp::pipeline::{App, Health};
use pinmaker_mvp::prices::PriceBook;
use pinmaker_mvp::reply::Replier;
use pinmaker_mvp::resolve::{ModelClient, Resolver};
use pinmaker_mvp::state::ClaimLog;
use pinmaker_mvp::venues::popdex::PopdexPaper;
use serde_json::{Value, json};

const ANA: &str = "111";
const STRANGER: &str = "999";

fn creds() -> Credentials {
    Credentials { consumer_key: "ck".into(), consumer_secret: "cs".into(), token: "7-tok".into(), token_secret: "ts".into() }
}

fn now_secs() -> i64 {
    pinmaker_popdex::ws::now_ms() / 1000
}

#[derive(Default)]
struct Mock {
    base: String,
    /// (id, author, text, created_secs) served as mentions and by FxTwitter
    posts: Vec<(String, String, String, i64)>,
    fx_down: bool,
    replies: Vec<(String, String)>,
    mention_calls: usize,
    model: HashMap<String, (String, f64)>,
}

type S = Arc<Mutex<Mock>>;

async fn mentions(State(s): State<S>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Response {
    let mut m = s.lock().unwrap();
    m.mention_calls += 1;
    assert_eq!(headers.get("x-api-key").and_then(|v| v.to_str().ok()), Some("tio-key"));
    assert_eq!(q.get("userName").map(String::as_str), Some("pinbot"));
    let since: i64 = q["sinceTime"].parse().unwrap();
    let tweets: Vec<Value> = m
        .posts
        .iter()
        .rev()
        .filter(|(_, _, _, c)| *c >= since || *c < now_secs() - 3_000)
        .map(|(id, a, t, _)| json!({"type": "tweet", "id": id, "text": t, "author": {"id": a, "userName": format!("user{a}")}}))
        .collect();
    Json(json!({"tweets": tweets, "has_next_page": false, "next_cursor": "", "status": "success", "msg": ""})).into_response()
}

async fn fx_status(State(s): State<S>, UrlPath(id): UrlPath<String>) -> Response {
    let m = s.lock().unwrap();
    if m.fx_down {
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"code": 500, "message": "upstream"}))).into_response();
    }
    match m.posts.iter().find(|p| p.0 == id) {
        Some((id, a, t, c)) => Json(json!({"code": 200, "message": "OK", "status": {"id": id, "text": t, "created_timestamp": c, "author": {"id": a, "screen_name": format!("user{a}")}}})).into_response(),
        None => (StatusCode::NOT_FOUND, Json(json!({"code": 404, "message": "NOT_FOUND"}))).into_response(),
    }
}

async fn x_reply(State(s): State<S>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
    let mut m = s.lock().unwrap();
    let url = format!("{}/2/tweets", m.base);
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
    if !oauth1::verify(&creds(), "POST", &url, &[], auth) {
        return (StatusCode::UNAUTHORIZED, Json(json!({"title": "Unauthorized"}))).into_response();
    }
    let to = body["reply"]["in_reply_to_tweet_id"].as_str().unwrap().to_string();
    m.replies.push((to, body["text"].as_str().unwrap().to_string()));
    let id = format!("r{}", m.replies.len());
    Json(json!({"data": {"id": id, "text": body["text"]}})).into_response()
}

async fn decide(State(s): State<S>, Json(body): Json<Value>) -> Response {
    let m = s.lock().unwrap();
    let text = body["text"].as_str().unwrap_or("");
    let mut out = serde_json::Map::new();
    for field in body["fields"].as_object().unwrap().keys() {
        let (label, p) = m.model.get(&format!("{text}|{field}")).cloned().unwrap_or(("none".into(), 0.99));
        out.insert(field.clone(), json!({"label": label, "confidence": p}));
    }
    Json(Value::Object(out)).into_response()
}

async fn rig(balance: f64, claims: &Path) -> (Arc<App>, S) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let s: S = Arc::new(Mutex::new(Mock { base: base.clone(), ..Default::default() }));
    let router = Router::new()
        .route("/twitter/user/mentions", get(mentions))
        .route("/2/status/{id}", get(fx_status))
        .route("/2/tweets", post(x_reply))
        .route("/decide", post(decide))
        .with_state(s.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let prices = PriceBook::default();
    let now = pinmaker_popdex::ws::now_ms();
    prices.set("BTCUSDT", 60_000.0, 60_010.0, now);
    prices.set("ETHUSDT", 3_000.0, 3_001.0, now);
    let markets = Markets::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/markets.toml")).unwrap();
    let app = Arc::new(App {
        bot_handle: "pinbot".into(),
        bot_user_id: Some("7".into()),
        allowed_authors: HashSet::from([ANA.to_string()]),
        max_age_secs: 600,
        max_leverage: 20,
        mentions: MentionFeed::new(&base, "tio-key", "pinbot").unwrap(),
        fx: FxClient::new(&base).unwrap(),
        resolver: Resolver { model: Some(ModelClient::new(&base, 0.85).unwrap()), max_trade_usd: 100.0, max_leverage: 20 },
        popdex: Arc::new(PopdexPaper::new(prices, balance)),
        markets,
        replier: Replier::new(ReplyMode::Post, &base, Some(creds())).unwrap(),
        claims: Mutex::new(ClaimLog::open(claims).unwrap()),
        health: Mutex::new(Health::default()),
        since_secs: Mutex::new(now_secs() - 600),
    });
    (app, s)
}

fn add(s: &S, id: u64, author: &str, text: &str, age_secs: i64) {
    s.lock().unwrap().posts.push((format!("1900000000000000{id:03}"), author.to_string(), text.to_string(), now_secs() - age_secs));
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
    add(&s, 1, ANA, "@pinbot open long 10x btc 20$", 5);
    add(&s, 2, ANA, "@pinbot short eth 50 PD", 4);
    add(&s, 4, STRANGER, "@pinbot long btc 20$", 2);
    add(&s, 5, ANA, "@pinbot close btc", 1);
    assert_eq!(app.poll_once().await, 4, "the stranger's post is not handled");

    let r = replies(&s);
    assert_eq!(r.len(), 4);
    assert_eq!(r[0], ("1900000000000000001".into(), "Long BTC $20.00 at 10x on PopDEX paper: bought 0.0003 at ~60,010.".into()));
    assert_eq!(r[1].1, "Short ETH $50.00 at 1x on PopDEX paper: sold 0.016 at ~3,000.");
    assert_eq!(r[3].1, "Closed BTC on PopDEX paper: sold 0.0003 at ~60,000.");

    // nothing is handled twice, here or after a restart
    assert_eq!(app.poll_once().await, 0);
    let (again, s2) = rig(1_000.0, &claims).await;
    add(&s2, 1, ANA, "@pinbot open long 10x btc 20$", 5);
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
async fn fxtwitter_down_falls_back_and_old_posts_are_not_executed() {
    let claims = temp("fallback");
    let (app, s) = rig(1_000.0, &claims).await;
    s.lock().unwrap().fx_down = true;
    add(&s, 1, ANA, "long btc 20$", 3);
    app.poll_once().await;
    assert!(replies(&s)[0].1.starts_with("Long BTC $20.00"), "the mention feed's text is used");
    s.lock().unwrap().fx_down = false;
    add(&s, 2, ANA, "short btc 20$", 3_600);
    app.poll_once().await;
    assert_eq!(replies(&s).len(), 1, "an hour-old post is claimed but not executed or answered");
    let _ = std::fs::remove_file(&claims);
}
