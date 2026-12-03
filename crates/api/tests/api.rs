//! The API over real HTTP on a local port: wallet sign-in, agent setup calldata, the
//! EIP-712 encode path, estimates, a paper session with its live stream, and the gates.
//! Uses the public Hardhat test key; nothing touches PopDEX.

use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::{Address, Bytes, hex};
use alloy_signer::SignerSync;
use alloy_signer_local::PrivateKeySigner;
use futures_util::StreamExt;
use pinmaker_api::{AppInner, auth::TokenKey, router};
use pinmaker_engine::paper::PaperConfig;
use pinmaker_engine::scheduler::SchedulerConfig;
use pinmaker_engine::{EngineConfig, EngineDeps, EngineInputs, spawn_engine};
use pinmaker_popdex::Network;
use pinmaker_popdex::config::precompile;
use pinmaker_popdex::eip712::{self, UserAction};
use pinmaker_popdex::feeds::MarketEvent;
use pinmaker_popdex::ws::now_ms;
use pinmaker_store::{MasterKey, MemStore, Store};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const KEY: &str = "0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d"; // Hardhat account 1 (public)
const OTHER: &str = "0x5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a"; // Hardhat account 2 (public)
const DOMAIN: &str = "localhost:3100";

struct Server {
    base: String,
    http: reqwest::Client,
    market: mpsc::Sender<MarketEvent>,
}

async fn server() -> Server {
    server_with(false).await
}

async fn server_with(x_sim: bool) -> Server {
    let config = Arc::new(EngineConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap());
    let store: Arc<dyn Store> = Arc::new(MemStore::new());
    let (mtx, mrx) = mpsc::channel(1024);
    let (_rtx, rrx) = mpsc::channel(16);
    let deps = EngineDeps {
        config: config.clone(),
        network: Network::Testnet,
        store: store.clone(),
        paper: PaperConfig { order_latency_ms: 50, event_latency_ms: 50, ..Default::default() },
        scheduler: SchedulerConfig::default(),
        live: None,
    };
    let engine = spawn_engine(deps, EngineInputs { market: mrx, refs: rrx }).await;
    std::mem::forget(_rtx); // keep the reference channel open
    let x = x_sim.then(|| pinmaker_api::XState {
        executor: Arc::new(pinmaker_x::Executor {
            engine: engine.clone(),
            store: store.clone(),
            engine_config: config.clone(),
            rpc: None,
            cfg: pinmaker_x::ExecutorConfig {
                bot_handle: "pinmaker".into(),
                per_user_per_hour: 50,
                cashback_rate: 0.24,
                usd_per_ticket: 30_000.0,
                dry_run: false,
                max_age_ms: 0,
            },
        }),
        mode: pinmaker_api::XMode::Sim,
        bot_handle: "pinmaker".into(),
        cards: Default::default(),
    });
    let state = Arc::new(AppInner {
        engine,
        store,
        config,
        network: Network::Testnet,
        rest: None,
        rpc: None,
        master: Some(Arc::new(MasterKey::from_hex(&"44".repeat(32)).unwrap())),
        tokens: TokenKey::new(b"test secret, not for production"),
        siwe_domain: DOMAIN.into(),
        secure_cookie: false,
        cache: Mutex::new(Default::default()),
        x,
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(state, Some("http://localhost:3100"))).await.unwrap() });
    Server { base: format!("http://{addr}/api"), http: reqwest::Client::new(), market: mtx }
}

impl Server {
    async fn get(&self, path: &str, token: Option<&str>) -> (u16, Value) {
        let mut r = self.http.get(format!("{}{path}", self.base));
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        let resp = r.send().await.unwrap();
        (resp.status().as_u16(), resp.json().await.unwrap_or(Value::Null))
    }
    async fn post(&self, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
        let mut r = self.http.post(format!("{}{path}", self.base)).json(&body);
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        let resp = r.send().await.unwrap();
        (resp.status().as_u16(), resp.json().await.unwrap_or(Value::Null))
    }
}

fn siwe(domain: &str, address: Address, nonce: &str) -> String {
    let issued = chrono_now();
    format!(
        "{domain} wants you to sign in with your Ethereum account:\n{address}\n\nSign in to Pinmaker.\n\nURI: http://{domain}\nVersion: 1\nChain ID: 1\nNonce: {nonce}\nIssued At: {issued}"
    )
}

fn chrono_now() -> String {
    // RFC 3339 in UTC without pulling chrono into the test: seconds since epoch -> civil date
    let secs = now_ms() / 1000;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

async fn sign_in(s: &Server, key: &PrivateKeySigner) -> String {
    let (_, n) = s.get("/auth/nonce", None).await;
    let msg = siwe(DOMAIN, key.address(), n["nonce"].as_str().unwrap());
    let sig = key.sign_message_sync(msg.as_bytes()).unwrap();
    let (code, v) = s.post("/auth/verify", None, json!({"message": msg, "signature": hex::encode_prefixed(sig.as_bytes())})).await;
    assert_eq!(code, 200, "{v}");
    v["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn sign_in_rules() {
    let s = server().await;
    let key = PrivateKeySigner::from_str(KEY).unwrap();
    let wallet = format!("{:#x}", key.address());

    let (code, n) = s.get("/auth/nonce", None).await;
    assert_eq!(code, 200);
    let nonce = n["nonce"].as_str().unwrap().to_string();
    let msg = siwe(DOMAIN, key.address(), &nonce);
    let sig = hex::encode_prefixed(key.sign_message_sync(msg.as_bytes()).unwrap().as_bytes());

    // someone else's signature over the same message
    let other = PrivateKeySigner::from_str(OTHER).unwrap();
    let bad = hex::encode_prefixed(other.sign_message_sync(msg.as_bytes()).unwrap().as_bytes());
    assert_eq!(s.post("/auth/verify", None, json!({"message": msg, "signature": bad})).await.0, 401);
    // a message for another site
    let phish = siwe("evil.example", key.address(), &nonce);
    let phish_sig = hex::encode_prefixed(key.sign_message_sync(phish.as_bytes()).unwrap().as_bytes());
    assert_eq!(s.post("/auth/verify", None, json!({"message": phish, "signature": phish_sig})).await.0, 401);
    // the real one works once
    let (code, v) = s.post("/auth/verify", None, json!({"message": msg, "signature": sig})).await;
    assert_eq!((code, v["wallet"].as_str()), (200, Some(wallet.as_str())));
    let (code, v) = s.post("/auth/verify", None, json!({"message": msg, "signature": sig})).await;
    assert_eq!(code, 401, "replay refused: {v}");
    // a made-up nonce
    let fake = siwe(DOMAIN, key.address(), "deadbeefdeadbeef");
    let fake_sig = hex::encode_prefixed(key.sign_message_sync(fake.as_bytes()).unwrap().as_bytes());
    assert_eq!(s.post("/auth/verify", None, json!({"message": fake, "signature": fake_sig})).await.0, 401);

    let token = sign_in(&s, &key).await;
    assert_eq!(s.get("/me", Some(&token)).await.1["wallet"], wallet);
    assert_eq!(s.get("/me", None).await.0, 401);
    assert_eq!(s.get("/me", Some("0xabc.99999999999999.00")).await.0, 401);
    // the cookie works too (same token)
    let resp = s.http.get(format!("{}/me", s.base)).header("cookie", format!("other=1; pm_session={token}")).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
}

#[tokio::test]
async fn onboarding_calls_and_encoding() {
    let s = server().await;
    let key = PrivateKeySigner::from_str(KEY).unwrap();
    let token = sign_in(&s, &key).await;

    assert_eq!(s.post("/agents/prepare", None, json!({})).await.0, 401);
    let (code, v) = s.post("/agents/prepare", Some(&token), json!({})).await;
    assert_eq!(code, 200, "{v}");
    let agents = v["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 2);
    assert_eq!((agents[0]["role"].as_str(), agents[0]["name"].as_str()), (Some("trading"), Some("PINMAKER")));
    assert_eq!((agents[1]["role"].as_str(), agents[1]["name"].as_str()), (Some("safety"), Some("PMSAFETY")));
    let call = &agents[0]["call"];
    assert_eq!(call["to"].as_str().unwrap().to_lowercase(), format!("{:#x}", precompile::ACCOUNT));
    let data = Bytes::from_str(call["data"].as_str().unwrap()).unwrap();
    // approveAgent(agent, delegator = this wallet, ...)
    assert_eq!(&data[4 + 32 + 12..4 + 64], key.address().as_slice());
    // asking again returns the same pending agents
    let (_, again) = s.post("/agents/prepare", Some(&token), json!({})).await;
    assert_eq!(again["agents"][0]["agent"], agents[0]["agent"]);

    // typed data and encoding for the wallet's 0x7f transaction
    let body = json!({"to": call["to"], "data": call["data"], "nonce": 3, "signature_chain_id": 1});
    let (code, td) = s.post("/tx/typed-data", Some(&token), body.clone()).await;
    assert_eq!(code, 200, "{td}");
    assert_eq!(td["domain"]["name"], "PopDEX User Transaction");
    assert_eq!(td["message"]["targetChainId"], 34952);
    let action = UserAction { targetChainId: 34952, to: precompile::ACCOUNT, nonce: 3, gasLimit: eip712::DEFAULT_GAS_LIMIT, data: data.clone() };
    let sig = key.sign_hash_sync(&eip712::signing_hash(&action, 1)).unwrap();
    let mut enc = body.clone();
    enc["signature"] = json!(hex::encode_prefixed(sig.as_bytes()));
    let (code, out) = s.post("/tx/encode", Some(&token), enc).await;
    assert_eq!(code, 200, "{out}");
    let (raw, hash) = eip712::encode(&action, 1, &sig.as_bytes()).unwrap();
    assert_eq!(out["raw"].as_str().unwrap(), raw.to_string());
    assert_eq!(out["hash"].as_str().unwrap(), format!("{hash:#x}"));
    assert!(out["raw"].as_str().unwrap().starts_with("0x7f"));
    // the encoder refuses anything that is not agent or referral setup
    let vault = json!({"to": format!("{:#x}", precompile::VAULT), "data": call["data"], "nonce": 3, "signature_chain_id": 1});
    assert_eq!(s.post("/tx/typed-data", Some(&token), vault).await.0, 400);
    let order = json!({"to": format!("{:#x}", precompile::ORDER), "data": "0xdeadbeef00", "nonce": 3, "signature_chain_id": 1});
    assert_eq!(s.post("/tx/encode", Some(&token), order).await.0, 400);

    // estimate: public, validated
    let (code, e) = s.get("/estimate?markets=BTCUSDT,ETHUSDT&order_usd=25&margin_usd=1000", None).await;
    assert_eq!(code, 200, "{e}");
    assert!((e["fees_per_million_usd"].as_f64().unwrap() - 76.0).abs() < 1e-9);
    assert_eq!(s.get("/estimate?markets=DOGEUSDT", None).await.0, 400);
    assert_eq!(s.get("/estimate?markets=BTCUSDT&order_usd=5", None).await.0, 400);

    let (_, audit) = s.get("/audit", Some(&token)).await;
    let kinds: Vec<&str> = audit["entries"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert!(kinds.contains(&"auth.sign_in") && kinds.iter().filter(|k| **k == "agent.created").count() == 2, "{kinds:?}");
}

#[tokio::test]
async fn paper_session_with_stream_and_gates() {
    let s = server().await;
    let key = PrivateKeySigner::from_str(KEY).unwrap();
    let token = sign_in(&s, &key).await;
    let book = || MarketEvent::Book {
        market: "BTCUSDT".into(),
        recv_ms: now_ms(),
        block_ts_ms: None,
        block: None,
        best_bid: 61_000.0,
        bid_sz: 0.5,
        best_ask: 61_002.0,
        ask_sz: 0.5,
    };
    s.market.send(book()).await.unwrap();

    let (code, h) = s.get("/health", None).await;
    assert_eq!(code, 200);
    assert!((h["fees"]["cashback_rate"].as_f64().unwrap() - 0.24).abs() < 1e-12);
    assert_eq!(h["fees"]["pinmaker_fee_bps"], 0.0);
    assert!(h["heartbeat_ms"].as_i64().unwrap() > 0);

    let plan = json!({"markets": ["BTCUSDT"], "margin_usd": 1000.0, "leverage": 3, "order_usd": 25.0, "daily_loss_limit_pct": 5.0, "mode": "live"});
    let (code, v) = s.post("/session/start", Some(&token), plan.clone()).await;
    assert_eq!(code, 503, "live needs PopDEX reads and an open gate: {v}");
    let mut paper = plan.clone();
    paper["mode"] = json!("paper");
    paper["leverage"] = json!(50);
    assert_eq!(s.post("/session/start", Some(&token), paper.clone()).await.0, 400, "leverage above the cap");
    paper["leverage"] = json!(3);
    let (code, v) = s.post("/session/start", Some(&token), paper.clone()).await;
    assert_eq!(code, 200, "{v}");
    assert_eq!(s.post("/session/start", Some(&token), paper).await.0, 409);

    // live stream over WebSocket (token in the query, as a browser can do)
    let ws_url = format!("{}/stream?token={token}", s.base.replace("http://", "ws://"));
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url).await.unwrap();
    let mut quoting = false;
    for _ in 0..20 {
        let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(2), ws.next()).await else { break };
        if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["data"]["markets"][0]["bid"].is_array() {
                assert_eq!(v["data"]["state"], "quoting");
                quoting = true;
                break;
            }
        }
    }
    assert!(quoting, "the stream shows live quotes");

    let (code, v) = s.post("/session/stop", Some(&token), json!({})).await;
    assert_eq!((code, v["flatten"].as_bool()), (200, Some(true)));
    let mut state = Value::Null;
    for _ in 0..60 {
        let (_, st) = s.get("/session", Some(&token)).await;
        state = st["current"]["state"].clone();
        if state == "stopped" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(state, "stopped");
    let (_, st) = s.get("/session", Some(&token)).await;
    assert_eq!(st["history"].as_array().unwrap().len(), 1);
    assert_eq!(s.post("/session/stop", Some(&token), json!({})).await.0, 404);
    assert_eq!(s.get("/account", Some(&token)).await.0, 503, "no PopDEX reads in this test server");
}

#[tokio::test]
async fn x_link_settings_and_commands_over_http() {
    let s = server_with(true).await;
    let key = PrivateKeySigner::from_str(KEY).unwrap();
    let token = sign_in(&s, &key).await;
    let book = MarketEvent::Book {
        market: "BTCUSDT".into(),
        recv_ms: now_ms(),
        block_ts_ms: None,
        block: None,
        best_bid: 61_000.0,
        bid_sz: 0.5,
        best_ask: 61_002.0,
        ask_sz: 0.5,
    };
    s.market.send(book).await.unwrap();

    assert_eq!(s.post("/x/link-code", None, json!({})).await.0, 401);
    let (code, v) = s.post("/x/link-code", Some(&token), json!({})).await;
    assert_eq!(code, 200, "{v}");
    let link_code = v["code"].as_str().unwrap().to_string();
    assert!(link_code.starts_with("PM") && link_code.len() == 8 && !link_code.contains(['I', 'O', '0', '1']));
    assert_eq!(v["post"], format!("@pinmaker link {link_code}"));
    assert!(v["intent_url"].as_str().unwrap().starts_with("https://x.com/intent/post?text=%40pinmaker%20link%20PM"));
    assert_eq!(s.get("/x/link", Some(&token)).await.1["link"], Value::Null);

    // the user posts the code on X (here: the simulator)
    let (code, r) =
        s.post("/x/sim", None, json!({"author_id": "4242", "handle": "alice", "text": format!("@pinmaker link {}", link_code.to_lowercase())})).await;
    assert_eq!(code, 200, "{r}");
    assert_eq!(r["outcome"], "done");
    assert_eq!(s.get("/x/link", Some(&token)).await.1["link"]["handle"], "alice");

    // caps: invalid ones are refused, valid ones bound the next post
    let (_, mut st) = s.get("/x/settings", Some(&token)).await;
    assert_eq!(st["mode"], "paper");
    st["leverage"] = json!(50);
    assert_eq!(s.post("/x/settings", Some(&token), st.clone()).await.0, 400);
    st["leverage"] = json!(3);
    st["max_target_usd"] = json!(5000.0);
    assert_eq!(s.post("/x/settings", Some(&token), st).await.0, 200);
    let (_, r) = s.post("/x/sim", None, json!({"author_id": "4242", "text": "@pinmaker vol btc 50k"})).await;
    assert!(r["reply"].as_str().unwrap().contains("above your limit of $5,000"), "{r}");
    let (_, r) = s.post("/x/sim", None, json!({"author_id": "4242", "text": "@pinmaker 2k BTC vol"})).await;
    assert!(r["reply"].as_str().unwrap().starts_with("Started: BTC volume to $2,000 (paper)."), "{r}");
    let (_, r) = s.post("/x/sim", None, json!({"author_id": "4242", "text": "@pinmaker stats"})).await;
    let card = r["card_url"].as_str().expect("stats has a card").to_string();
    let png = s.http.get(format!("{}{}", s.base.trim_end_matches("/api"), card)).send().await.unwrap();
    assert_eq!(png.headers()["content-type"], "image/png");
    assert_eq!(&png.bytes().await.unwrap()[1..4], b"PNG");

    // the site shows the account's commands; the session it started is the wallet's session
    let (_, c) = s.get("/x/commands", Some(&token)).await;
    let list = c["commands"].as_array().unwrap();
    assert!(list.len() >= 4 && list.iter().any(|m| m["card"].is_string()));
    let (_, st) = s.get("/session", Some(&token)).await;
    assert_eq!(st["current"]["config"]["origin"], "x");
    assert_eq!(st["current"]["config"]["target_volume_usd"], 2000.0);

    // unlink from the site stops the session and the link
    assert_eq!(s.post("/x/unlink", Some(&token), json!({})).await.1["unlinked"], true);
    assert_eq!(s.get("/x/link", Some(&token)).await.1["link"], Value::Null);
}

#[tokio::test]
async fn x_routes_are_off_unless_enabled() {
    let s = server().await;
    let key = PrivateKeySigner::from_str(KEY).unwrap();
    let token = sign_in(&s, &key).await;
    assert_eq!(s.post("/x/link-code", Some(&token), json!({})).await.0, 503);
    assert_eq!(s.post("/x/sim", None, json!({"author_id": "1", "text": "@pinmaker help"})).await.0, 503);
}
