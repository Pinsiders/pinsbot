//! The JSON API the site (`apps/web`, Next.js) uses for onboarding (`onboarding.rs`). The site
//! proxies `/api` here, so to the browser it is one origin: `BOT_PUBLIC_URL`, or each of its
//! addresses when it lists several (each serves the whole site on its own, no redirect).
//! Served by the same Axum server as `/health`.
//!
//! Security:
//! - Session: an HMAC-signed token in an HttpOnly, SameSite=Strict cookie (Secure on https).
//! - Writes (every POST) need the `x-bot: 1` header and, when the browser sends one, an
//!   Origin that is one of the site's addresses. A cross-site page can send neither without
//!   CORS, which is never enabled.
//! - The wallet sign-in names the address in use, and a message signed for one address is
//!   refused on another.
//! - Responses are never cached or framed, and never sniffed as another type.
//! - "Connect X" (`xlogin.rs`): the callback is matched to the flow the signed-in wallet
//!   started (by `state`, kept on the server) and to this browser (a short-lived cookie with
//!   the same `state`, sent on X's redirect back).
//! - Bodies are capped at 16 KB; sign-in, X connections and setup steps are rate limited, per
//!   client address. The address comes from the proxy's `X-Real-IP` / `X-Forwarded-For` only
//!   when the request came from this machine or `BOT_TRUST_PROXY` is on (a deployment
//!   where only the reverse proxy can reach this server).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use alloy_primitives::{Address, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::onboarding::{Fail, Onboarding};
use crate::siwe::{TOKEN_TTL_MS, TokenKey};
use crate::xlogin::XLogin;

const COOKIE: &str = "bot_session";
/// The X connection in progress on this browser (its OAuth `state`).
const XFLOW_COOKIE: &str = "bot_xflow";

/// (client or wallet, bucket) -> (window start ms, hits in the window)
type Hits = HashMap<(String, &'static str), (i64, u32)>;

/// One address the site answers on.
struct Addr {
    /// `scheme://host[:port]`
    origin: String,
    /// `host[:port]`, as the sign-in message names it.
    domain: String,
    secure: bool,
}

impl Addr {
    fn new(url: &str) -> Self {
        let origin = url.trim().trim_end_matches('/').to_string();
        let domain = origin.split_once("://").map_or(origin.as_str(), |(_, d)| d).to_string();
        Self { secure: origin.starts_with("https://"), origin, domain }
    }
}

pub struct Site {
    pub ob: Arc<Onboarding>,
    x: Arc<XLogin>,
    tokens: TokenKey,
    /// The addresses the site answers on, the main one first.
    addrs: Vec<Addr>,
    /// Take the client address from the reverse proxy's headers.
    trust_proxy: bool,
    config: Value,
    hits: Mutex<Hits>,
}

fn now_ms() -> i64 {
    bot_popdex::ws::now_ms()
}

impl Site {
    /// `public_url` is the site's main address (`BOT_PUBLIC_URL`); `config` is what the page
    /// shows (fee, limits, network, bot).
    pub fn new(ob: Arc<Onboarding>, x: Arc<XLogin>, session_secret: &[u8], public_url: &str, config: Value) -> Self {
        Self { ob, x, tokens: TokenKey::new(session_secret), addrs: vec![Addr::new(public_url)], trust_proxy: false, config, hits: Mutex::default() }
    }

    /// More addresses the site answers on, each on its own (the rest of `BOT_PUBLIC_URL`).
    pub fn also_at(mut self, urls: &[String]) -> Self {
        for u in urls {
            let a = Addr::new(u);
            if !self.addrs.iter().any(|b| b.origin == a.origin) {
                self.addrs.push(a);
            }
        }
        self
    }

    /// The address a request came to: its Origin, or else the host it was sent to, when that is
    /// one of the site's; the main address otherwise.
    fn addr(&self, h: &HeaderMap) -> &Addr {
        let text = |v: Option<&HeaderValue>| v.and_then(|v| v.to_str().ok()).map(|v| v.trim().to_ascii_lowercase());
        if let Some(o) = text(h.get(header::ORIGIN))
            && let Some(a) = self.addrs.iter().find(|a| a.origin == o)
        {
            return a;
        }
        let host = text(h.get("x-forwarded-host")).map(|v| v.split(',').next().unwrap_or_default().trim().to_string()).or_else(|| text(h.get(header::HOST)));
        host.and_then(|host| self.addrs.iter().find(|a| a.domain == host)).unwrap_or(&self.addrs[0])
    }

    /// Trust the reverse proxy's client-address headers from any peer. Only for a deployment
    /// where nothing but the proxy can reach this server.
    pub fn trust_proxy(mut self, on: bool) -> Self {
        self.trust_proxy = on;
        self
    }

    /// At most `max` hits per `window_ms` for `key` in `bucket`.
    fn limit(&self, key: &str, bucket: &'static str, max: u32, window_ms: i64) -> Result<(), Fail> {
        let now = now_ms();
        let mut hits = self.hits.lock().expect("hits lock");
        if hits.len() > 50_000 {
            hits.retain(|_, (start, _)| now - *start < 3_600_000);
        }
        let e = hits.entry((key.to_string(), bucket)).or_insert((now, 0));
        if now - e.0 >= window_ms {
            *e = (now, 0);
        }
        e.1 += 1;
        if e.1 > max {
            return Err(Fail { status: 429, msg: "too many requests; wait a minute and try again".into() });
        }
        Ok(())
    }
}

type S = State<Arc<Site>>;

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        if status.is_server_error() {
            tracing::warn!("site: {}", self.msg);
        }
        (status, Json(json!({"error": self.msg}))).into_response()
    }
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

/// The signed-in wallet (lowercase 0x address).
pub struct Wallet(pub String);

impl FromRequestParts<Arc<Site>> for Wallet {
    type Rejection = Fail;

    async fn from_request_parts(parts: &mut Parts, site: &Arc<Site>) -> Result<Self, Self::Rejection> {
        cookie(&parts.headers, COOKIE)
            .and_then(|t| site.tokens.verify(&t, now_ms()))
            .map(Wallet)
            .ok_or_else(|| Fail::unauthorized("sign in with your wallet first"))
    }
}

/// A write from this site's own page.
pub struct SameSite;

impl FromRequestParts<Arc<Site>> for SameSite {
    type Rejection = Fail;

    async fn from_request_parts(parts: &mut Parts, site: &Arc<Site>) -> Result<Self, Self::Rejection> {
        if parts.headers.get("x-bot").and_then(|v| v.to_str().ok()) != Some("1") {
            return Err(Fail { status: 403, msg: "missing x-bot header".into() });
        }
        if let Some(o) = parts.headers.get(header::ORIGIN).and_then(|v| v.to_str().ok())
            && !site.addrs.iter().any(|a| a.origin == o)
        {
            return Err(Fail { status: 403, msg: "this request did not come from the PINS site".into() });
        }
        Ok(SameSite)
    }
}

/// The client's address: the connection's, or, when the connection is a trusted proxy (this
/// machine, or any peer with `BOT_TRUST_PROXY`), its `X-Real-IP` or first
/// `X-Forwarded-For` entry.
fn peer(site: &Site, ci: &ConnectInfo<SocketAddr>, headers: &HeaderMap) -> String {
    let ip = ci.0.ip();
    if ip.is_loopback() || site.trust_proxy {
        let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).and_then(|v| v.split(',').next()).map(|v| v.trim().to_string());
        if let Some(real) = header("x-real-ip").or_else(|| header("x-forwarded-for")).filter(|v| !v.is_empty()) {
            return real;
        }
    }
    ip.to_string()
}

async fn config(State(site): S) -> Json<Value> {
    Json(site.config.clone())
}

/// A sign-in nonce, and the wallet's address in EIP-55 form for the message (wallets expect
/// it checksummed, and the page has no keccak of its own).
async fn nonce(State(site): S, ci: ConnectInfo<SocketAddr>, h: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Result<Json<Value>, Fail> {
    site.limit(&peer(&site, &ci, &h), "nonce", 60, 60_000)?;
    let address = q.get("address").map(|a| a.parse::<Address>().map(|a| a.to_checksum(None)).map_err(|_| Fail::bad("bad address"))).transpose()?;
    let n = site.ob.nonce(now_ms())?;
    let a = site.addr(&h);
    Ok(Json(json!({"nonce": n, "domain": a.domain, "uri": a.origin, "address": address})))
}

#[derive(Deserialize)]
struct SignIn {
    message: String,
    signature: String,
}

async fn sign_in(State(site): S, _: SameSite, ci: ConnectInfo<SocketAddr>, h: HeaderMap, Json(b): Json<SignIn>) -> Result<Response, Fail> {
    site.limit(&peer(&site, &ci, &h), "sign_in", 30, 60_000)?;
    let now = now_ms();
    let a = site.addr(&h);
    let wallet = site.ob.sign_in(&b.message, &b.signature, &a.domain, now)?;
    let token = site.tokens.issue(&wallet, now + TOKEN_TTL_MS);
    let cookie = format!("{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}{}", TOKEN_TTL_MS / 1000, if a.secure { "; Secure" } else { "" });
    Ok(([(header::SET_COOKIE, cookie)], Json(site.ob.status(&wallet, now))).into_response())
}

async fn sign_out(State(site): S, _: SameSite, h: HeaderMap) -> Response {
    let cookie = format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0{}", if site.addr(&h).secure { "; Secure" } else { "" });
    ([(header::SET_COOKIE, cookie)], Json(json!({"ok": true}))).into_response()
}

async fn me(State(site): S, Wallet(w): Wallet) -> Json<Value> {
    Json(site.ob.status(&w, now_ms()))
}

/// Starts "Connect X": X's authorize URL for the page to open, and the flow's cookie. X returns
/// to the address the page is on.
async fn x_connect(State(site): S, _: SameSite, h: HeaderMap, Wallet(w): Wallet) -> Result<Response, Fail> {
    site.limit(&w, "x_connect", 20, 3_600_000)?;
    let a = site.addr(&h);
    let (url, state) = site.x.start(&w, &format!("{}/api/x/callback", a.origin), now_ms())?;
    let flow = format!("{XFLOW_COOKIE}={state}; HttpOnly; SameSite=Lax; Path=/api/x; Max-Age=600{}", if a.secure { "; Secure" } else { "" });
    Ok(([(header::SET_COOKIE, flow)], Json(json!({"url": url}))).into_response())
}

#[derive(Deserialize)]
struct Callback {
    state: Option<String>,
    code: Option<String>,
    error: Option<String>,
}

/// X sends the browser back here. Links the account, then returns to the page with the
/// outcome in `?x=` (`linked`, `denied`, `not_allowed` or `failed`).
async fn x_callback(State(site): S, ci: ConnectInfo<SocketAddr>, h: HeaderMap, Query(q): Query<Callback>) -> Response {
    let secure = site.addr(&h).secure;
    let back = |outcome: &str| {
        let clear = format!("{XFLOW_COOKIE}=; HttpOnly; SameSite=Lax; Path=/api/x; Max-Age=0{}", if secure { "; Secure" } else { "" });
        ([(header::SET_COOKIE, clear), (header::LOCATION, format!("/?x={outcome}"))], StatusCode::SEE_OTHER).into_response()
    };
    if site.limit(&peer(&site, &ci, &h), "x_callback", 30, 60_000).is_err() {
        return back("failed");
    }
    if q.error.is_some() {
        return back("denied");
    }
    let (Some(state), Some(code)) = (q.state, q.code) else { return back("failed") };
    // the flow must have started in this browser
    if cookie(&h, XFLOW_COOKIE).as_deref() != Some(state.as_str()) {
        tracing::warn!("X callback without its flow cookie; not linking");
        return back("failed");
    }
    let now = now_ms();
    let proven = match site.x.finish(&state, &code, now).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("X connection failed: {}", e.msg);
            return back("failed");
        }
    };
    match site.ob.link_x(&proven.wallet, &proven.x_user_id, &proven.handle, now) {
        Ok(_) => back("linked"),
        Err(e) if e.status == 403 => back("not_allowed"),
        Err(e) => {
            tracing::warn!("could not link @{}: {}", proven.handle, e.msg);
            back("failed")
        }
    }
}

async fn link_remove(State(site): S, _: SameSite, Wallet(w): Wallet) -> Result<Json<Value>, Fail> {
    site.limit(&w, "link_remove", 20, 3_600_000)?;
    Ok(Json(site.ob.unlink(&w, now_ms())?))
}

async fn agent_prepare(State(site): S, _: SameSite, Wallet(w): Wallet) -> Result<Json<Value>, Fail> {
    site.limit(&w, "prepare", 60, 3_600_000)?;
    Ok(Json(json!({"step": site.ob.prepare_agent(&w, now_ms()).await?})))
}

async fn fee_prepare(State(site): S, _: SameSite, Wallet(w): Wallet) -> Result<Json<Value>, Fail> {
    site.limit(&w, "prepare", 60, 3_600_000)?;
    Ok(Json(json!({"step": site.ob.prepare_fee(&w, now_ms()).await?})))
}

async fn confirm(State(site): S, _: SameSite, Wallet(w): Wallet) -> Result<Json<Value>, Fail> {
    site.limit(&w, "confirm", 120, 3_600_000)?;
    Ok(Json(site.ob.confirm(&w, now_ms()).await?))
}

async fn leave_prepare(State(site): S, _: SameSite, Wallet(w): Wallet) -> Result<Json<Value>, Fail> {
    site.limit(&w, "prepare", 60, 3_600_000)?;
    Ok(Json(site.ob.prepare_leave(&w, now_ms()).await?))
}

#[derive(Deserialize)]
struct Tx {
    to: Address,
    data: Bytes,
    nonce: u64,
    signature_chain_id: u64,
    signature: Option<String>,
}

async fn typed_data(State(site): S, _: SameSite, Wallet(w): Wallet, Json(b): Json<Tx>) -> Result<Json<Value>, Fail> {
    site.limit(&w, "sign", 120, 3_600_000)?;
    Ok(Json(site.ob.typed_data(&w, b.to, &b.data, b.nonce, b.signature_chain_id, now_ms())?))
}

async fn encode(State(site): S, _: SameSite, Wallet(w): Wallet, Json(b): Json<Tx>) -> Result<Json<Value>, Fail> {
    site.limit(&w, "sign", 120, 3_600_000)?;
    let sig = b.signature.as_deref().ok_or_else(|| Fail::bad("the signature is missing"))?;
    Ok(Json(site.ob.encode(&w, b.to, &b.data, b.nonce, b.signature_chain_id, sig, now_ms())?))
}

async fn headers(State(site): S, mut res: Response) -> Response {
    let h: &mut HeaderMap = res.headers_mut();
    let mut set = |k: &'static str, v: &str| {
        if let Ok(v) = HeaderValue::from_str(v) {
            h.insert(k, v);
        }
    };
    set("cache-control", "no-store");
    set("x-content-type-options", "nosniff");
    set("x-frame-options", "DENY");
    set("referrer-policy", "no-referrer");
    if site.addrs[0].secure {
        set("strict-transport-security", "max-age=31536000");
    }
    res
}

/// The API. Serve with `into_make_service_with_connect_info::<SocketAddr>()`.
pub fn router(site: Arc<Site>) -> Router {
    Router::new()
        .route("/api/config", get(config))
        .route("/api/auth/nonce", get(nonce))
        .route("/api/auth/sign-in", post(sign_in))
        .route("/api/auth/sign-out", post(sign_out))
        .route("/api/me", get(me))
        .route("/api/x/connect", post(x_connect))
        .route("/api/x/callback", get(x_callback))
        .route("/api/link/remove", post(link_remove))
        .route("/api/agent/prepare", post(agent_prepare))
        .route("/api/fee/prepare", post(fee_prepare))
        .route("/api/confirm", post(confirm))
        .route("/api/leave/prepare", post(leave_prepare))
        .route("/api/tx/typed-data", post(typed_data))
        .route("/api/tx/encode", post(encode))
        .layer(axum::middleware::map_response_with_state(site.clone(), headers))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(site)
}
