//! Routes. Everything under /api; the web app proxies to it from the same origin.
//!
//! Public: health, markets, estimate, MegaPop, sign-in.
//! Signed in: account check, referral and agent setup (calldata for the user's wallet to
//! sign; this server never signs for the main wallet), session start and stop, status,
//! fills, audit trail, and the live stream.

use std::collections::HashMap;
use std::time::Duration;

use alloy_primitives::hex;
use alloy_primitives::{Address, Bytes};
use alloy_sol_types::SolCall;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use pinmaker_engine::estimate;
use pinmaker_engine::keys::generate_agent;
use pinmaker_engine::{SessionConfig, SessionMode};
use pinmaker_popdex::abi::{IAccount, IReferral};
use pinmaker_popdex::calls::{self, Call};
use pinmaker_popdex::config::precompile;
use pinmaker_popdex::eip712::{self, UserAction};
use pinmaker_popdex::ws::now_ms;
use pinmaker_store::crypto::random_bytes;
use pinmaker_store::{AgentRecord, AgentRole, AgentStatus};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use tower_http::cors::CorsLayer;

use crate::auth::{self, NONCE_MAX_AGE_MS, TOKEN_TTL_MS};
use crate::{ApiError, ApiResult, AppState};

const COOKIE: &str = "pm_session";
const AGENT_NAMES: [(AgentRole, &str); 2] = [(AgentRole::Trading, "PINMAKER"), (AgentRole::Safety, "PMSAFETY")];

pub fn router(state: AppState, allowed_origin: Option<&str>) -> Router {
    let api = Router::new()
        .route("/health", get(health))
        .route("/markets", get(markets))
        .route("/estimate", get(estimate_plan))
        .route("/megapop", get(megapop))
        .route("/auth/nonce", get(nonce))
        .route("/auth/verify", post(verify))
        .route("/auth/logout", post(logout))
        .route("/me", get(me))
        .route("/account", get(account))
        .route("/onboard/referral", post(referral_call))
        .route("/agents/prepare", post(agents_prepare))
        .route("/agents/confirm", post(agents_confirm))
        .route("/agents/revoke", post(agents_revoke))
        .route("/tx/typed-data", post(tx_typed_data))
        .route("/tx/encode", post(tx_encode))
        .route("/session", get(session_status))
        .route("/session/start", post(session_start))
        .route("/session/stop", post(session_stop))
        .route("/fills", get(fills))
        .route("/audit", get(audit_trail))
        .route("/stream", get(stream))
        .merge(crate::x::router());
    let mut app = Router::new().nest("/api", api).with_state(state);
    if let Some(origin) = allowed_origin.and_then(|o| o.parse::<HeaderValue>().ok()) {
        app = app.layer(
            CorsLayer::new()
                .allow_origin(origin)
                .allow_credentials(true)
                .allow_methods([Method::GET, Method::POST])
                .allow_headers([header::CONTENT_TYPE, header::AUTHORIZATION]),
        );
    }
    app
}

// -- auth --------------------------------------------------------------------------------

fn token_from(headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    if let Some(t) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) {
        return Some(t.trim().to_string());
    }
    let from_cookie = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == COOKIE).then(|| v.to_string())
    });
    from_cookie.or_else(|| query?.split('&').find_map(|kv| kv.strip_prefix("token=").map(str::to_string)))
}

fn wallet_from(state: &AppState, headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    state.tokens.verify(&token_from(headers, query)?, now_ms())
}

/// The signed-in wallet (lowercase 0x address).
pub struct Authed(pub String);

impl FromRequestParts<AppState> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        wallet_from(state, &parts.headers, parts.uri.query()).map(Authed).ok_or_else(ApiError::unauthorized)
    }
}

fn address(wallet: &str) -> ApiResult<Address> {
    wallet.parse().map_err(|_| ApiError::bad("bad wallet"))
}

async fn nonce(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let n = hex::encode(random_bytes::<16>()?);
    s.store.issue_nonce(&n, now_ms()).await?;
    Ok(Json(json!({"nonce": n, "domain": s.siwe_domain})))
}

#[derive(Deserialize)]
struct VerifyBody {
    message: String,
    signature: String,
}

async fn verify(State(s): State<AppState>, Json(b): Json<VerifyBody>) -> ApiResult<Response> {
    let now = now_ms();
    let (wallet, m) = auth::verify(&b.message, &b.signature, &s.siwe_domain, now).map_err(|e| ApiError::new(StatusCode::UNAUTHORIZED, e))?;
    if !s.store.consume_nonce(&m.nonce, now, NONCE_MAX_AGE_MS).await? {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "nonce is unknown, already used or expired"));
    }
    s.store.upsert_user(&wallet, now).await?;
    s.store.audit(now, Some(&wallet), "auth.sign_in", &json!({"chain_id": m.chain_id})).await?;
    let expires_ms = now + TOKEN_TTL_MS;
    let token = s.tokens.issue(&wallet, expires_ms);
    let cookie = format!("{COOKIE}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={}{}", TOKEN_TTL_MS / 1000, if s.secure_cookie { "; Secure" } else { "" });
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({"wallet": wallet, "token": token, "expires_ms": expires_ms})).into_response()).into_response())
}

async fn logout() -> Response {
    ([(header::SET_COOKIE, format!("{COOKIE}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0"))], Json(json!({"ok": true}))).into_response()
}

async fn me(Authed(w): Authed) -> Json<Value> {
    Json(json!({"wallet": w}))
}

// -- public ------------------------------------------------------------------------------

fn f64_of(v: &Value) -> Option<f64> {
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_f64(),
        _ => None,
    }
}

/// PopDEX's live terms for the referral code (cached 5 minutes).
async fn referral_live(s: &AppState) -> Value {
    let now = now_ms();
    if let Some((t, v)) = s.cache.lock().expect("cache").referral.clone()
        && now - t < 300_000
    {
        return v;
    }
    let Some(rest) = &s.rest else { return Value::Null };
    match rest.referral_code(&s.config.fees.referral.code).await {
        Ok(v) => {
            s.cache.lock().expect("cache").referral = Some((now, v.clone()));
            v
        }
        Err(_) => Value::Null,
    }
}

async fn health(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let h = s.engine.health().await?;
    let r = &s.config.fees.referral;
    let live = referral_live(&s).await;
    let live_share = live.get("refereeShare").and_then(f64_of);
    let mut warnings = Vec::new();
    if let Some(share) = live_share
        && (share - r.share_back).abs() > 1e-9
    {
        warnings.push(format!(
            "PopDEX shows refereeShare {share} for {}, config/fees.toml says {}: users get {:.0}% of fees back until the code is updated",
            r.code,
            r.share_back,
            r.cashback_rate_with(share) * 100.0
        ));
    }
    if s.master.is_none() {
        warnings.push("PINMAKER_MASTER_KEY is not set: agent setup is disabled".into());
    }
    Ok(Json(json!({
        "network": s.network.name(),
        "heartbeat_ms": h.heartbeat_ms,
        "engine": h,
        "fees": {
            "pinmaker_fee_bps": s.config.fees.platform.builder_fee_bps,
            "referral_code": r.code,
            "share_back": r.share_back,
            "cashback_rate": r.cashback_rate(),
            "live_referee_share": live_share,
            "live_cashback_rate": live_share.map(|x| r.cashback_rate_with(x)),
        },
        "warnings": warnings,
    })))
}

async fn markets(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let h = s.engine.health().await?;
    let now = now_ms();
    let list: Vec<Value> = s
        .config
        .markets
        .values()
        .map(|m| {
            let f = h.feeds.get(&m.symbol);
            json!({
                "symbol": m.symbol,
                "display": if m.symbol == "TECH100USDT" { "US100" } else { m.symbol.trim_end_matches("USDT") },
                "tick": m.tick,
                "lot": m.lot,
                "min_notional": m.min_notional,
                "max_leverage": m.max_leverage.min(s.config.risk.max_leverage),
                "session": m.session,
                "open_now": s.config.session_open(&m.symbol, now),
                "mid": f.and_then(|f| f.mid),
                "feed_connected": f.is_some_and(|f| f.connected),
            })
        })
        .collect();
    Ok(Json(json!({"markets": list, "defaults": s.config.risk})))
}

#[derive(Deserialize)]
struct EstimateQuery {
    markets: String,
    order_usd: Option<f64>,
    margin_usd: Option<f64>,
    leverage: Option<u8>,
    vip: Option<usize>,
}

async fn estimate_plan(State(s): State<AppState>, Query(q): Query<EstimateQuery>) -> ApiResult<Json<Value>> {
    let d = s.config.risk;
    let plan = SessionConfig {
        markets: q.markets.split(',').map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect(),
        margin_usd: q.margin_usd.unwrap_or(1_000.0),
        leverage: q.leverage.unwrap_or(d.leverage),
        order_usd: q.order_usd.unwrap_or(d.order_usd),
        daily_loss_limit_pct: d.daily_loss_limit_pct,
        mode: SessionMode::Paper,
        target_volume_usd: None,
        origin: Default::default(),
        kind: Default::default(),
    };
    plan.validate(&s.config)?;
    Ok(Json(serde_json::to_value(estimate::estimate(&s.config, &plan, q.vip.unwrap_or(0), now_ms())).unwrap_or(Value::Null)))
}

fn usd18(v: alloy_primitives::U256) -> f64 {
    v.to_string().parse::<f64>().unwrap_or(0.0) / 1e18
}

async fn megapop(State(s): State<AppState>, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let rpc = s.rpc.as_ref().ok_or_else(|| ApiError::unavailable("PopDEX reads are off on this server"))?;
    let now = now_ms();
    let cached = s.cache.lock().expect("cache").megapop.clone().filter(|(t, _)| now - t < 30_000).map(|(_, v)| v);
    let mut out = match cached {
        Some(v) => v,
        None => {
            let epoch = rpc.megapop_latest_epoch().await?;
            let info = rpc.megapop_epoch(epoch).await?;
            let pool = rpc.megapop_pool(epoch).await?;
            // the pool is in the settlement token (USDT, 6 decimals)
            let pool_usd = pool.first().map_or(0.0, |p| p.totalAmount.to_string().parse::<f64>().unwrap_or(0.0) / 1e6);
            let v = json!({
                "epoch": epoch,
                "status": info.status,
                "start_ms": info.startAtMs,
                "end_ms": info.endAtMs,
                "draw_ms": info.drawAtMs,
                "ticket_threshold_usd": usd18(info.config.ticketThreshold),
                "ticket_cap": info.config.ticketCap,
                "pool_usd": pool_usd,
            });
            s.cache.lock().expect("cache").megapop = Some((now, v.clone()));
            v
        }
    };
    if let Some(w) = wallet_from(&s, &headers, None)
        && let Some(epoch) = out["epoch"].as_u64()
    {
        out["tickets"] = json!(rpc.megapop_tickets(epoch as u16, address(&w)?).await?);
    }
    Ok(Json(out))
}

// -- onboarding --------------------------------------------------------------------------

fn call_json(c: &Call) -> Value {
    json!({"to": c.to, "data": c.data})
}

async fn account(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    let (Some(rest), Some(rpc)) = (&s.rest, &s.rpc) else { return Err(ApiError::unavailable("PopDEX reads are off on this server")) };
    let addr = address(&w)?;
    let (bal, settings, agents, positions, orders, bound) = tokio::join!(
        rest.usdt_balance(addr),
        rest.settings(addr),
        rest.agents(addr),
        rest.positions(addr),
        rest.open_orders(addr),
        rpc.referral_bound_code(addr)
    );
    let err = |e: pinmaker_popdex::Error| json!({"error": e.to_string()});
    let available = bal.as_ref().ok().and_then(|b| b.get("available").and_then(f64_of)).unwrap_or(0.0);
    let balance = bal.map(|b| json!({"available": b["available"], "balance": b["balance"], "equity": b["equity"]})).unwrap_or_else(err);
    let settings_v = settings
        .map(|st| {
            let fees: HashMap<String, Value> = st["feeRate"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| s.config.markets.contains_key(f["symbol"].as_str().unwrap_or_default()))
                .map(|f| (f["symbol"].as_str().unwrap_or_default().to_string(), json!({"maker": f["makerFeeRate"], "taker": f["takerFeeRate"]})))
                .collect();
            json!({"vip_level": st["vipLevel"], "position_mode": st["positionMode"], "fee_rates": fees})
        })
        .unwrap_or_else(err);
    let code = &s.config.fees.referral.code;
    let referral = match bound {
        Ok(b) => {
            let status = match b.as_deref() {
                None => "unbound",
                Some(c) if c == code => "pinsider",
                Some(_) => "other",
            };
            json!({"bound_code": b, "status": status, "code": code, "cashback_rate": if status == "pinsider" { s.config.fees.referral.cashback_rate() } else { 0.0 }})
        }
        Err(e) => err(e),
    };
    let on_popdex: HashMap<String, (i64, bool)> = agents
        .as_ref()
        .map(|a| a.iter().map(|r| (r.agent.to_lowercase(), (r.expires_at.parse().unwrap_or(0), r.is_expired.unwrap_or(false)))).collect())
        .unwrap_or_default();
    let ours: Vec<Value> = s
        .store
        .agents(&w)
        .await?
        .iter()
        .filter(|a| a.status.is_live())
        .map(|a| json!({"role": a.role, "address": a.address, "status": a.status, "expires_at_ms": a.expires_at_ms, "on_popdex": on_popdex.get(&a.address).is_some_and(|(_, expired)| !expired)}))
        .collect();
    let active = |role: &str| ours.iter().any(|a| a["role"] == role && a["status"] == "active" && a["on_popdex"] == true);
    let pos: Vec<Value> = positions
        .as_ref()
        .map(|p| {
            p.as_array()
                .into_iter()
                .flatten()
                .map(|x| json!({"symbol": x["symbol"], "side": x["positionSide"], "qty": x["holdQty"], "upnl": x["unPnl"]}))
                .collect()
        })
        .unwrap_or_default();
    let open_orders = orders.as_ref().ok().and_then(|o| o.as_array().map(Vec::len));
    Ok(Json(json!({
        "wallet": w,
        "network": s.network.name(),
        "balance": balance,
        "settings": settings_v,
        "referral": referral,
        "agents": ours,
        "agents_on_popdex": agents.map(|a| a.len()).ok(),
        "positions": pos,
        "open_orders": open_orders,
        "ready": {
            "deposit": available > 0.0,
            "referral": referral["status"] == "pinsider",
            "trading_agent": active("trading"),
            "safety_agent": active("safety"),
        },
    })))
}

async fn referral_call(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    let rpc = s.rpc.as_ref().ok_or_else(|| ApiError::unavailable("PopDEX reads are off on this server"))?;
    if let Some(c) = rpc.referral_bound_code(address(&w)?).await? {
        return Err(ApiError::new(StatusCode::CONFLICT, format!("this account is already bound to {c}; PopDEX does not allow changing it")));
    }
    let code = &s.config.fees.referral.code;
    Ok(Json(json!({"code": code, "call": call_json(&calls::bind_referral(code)?)})))
}

async fn agents_prepare(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    let master = s.master.as_ref().ok_or_else(|| ApiError::unavailable("agent setup is disabled on this server (no master key)"))?;
    let now = now_ms();
    let existing = s.store.agents(&w).await?;
    let mut out = Vec::new();
    for (role, name) in AGENT_NAMES {
        let rec: AgentRecord = match existing.iter().find(|a| a.role == role && a.status.is_live()) {
            Some(a) => a.clone(),
            None => {
                let expires = now + s.config.agents.expiry_days * 86_400_000;
                let a = generate_agent(master, &w, role, expires, now)?;
                s.store.insert_agent(&a).await?;
                s.store.audit(now, Some(&w), "agent.created", &json!({"role": role, "agent": a.address, "expires_at_ms": expires})).await?;
                a
            }
        };
        let call = (rec.status == AgentStatus::Pending)
            .then(|| calls::approve_agent(address(&rec.address)?, address(&w)?, name, rec.expires_at_ms as u64, rec.created_ms as u64).map_err(ApiError::from))
            .transpose()?;
        out.push(json!({"role": role, "agent": rec.address, "name": name, "status": rec.status, "expires_at_ms": rec.expires_at_ms, "call": call.as_ref().map(call_json)}));
    }
    Ok(Json(json!({"agents": out, "network": s.network.name(), "target_chain_id": s.network.chain_id()})))
}

async fn agents_confirm(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    let rest = s.rest.as_ref().ok_or_else(|| ApiError::unavailable("PopDEX reads are off on this server"))?;
    let now = now_ms();
    let listed: HashMap<String, (i64, bool)> = rest
        .agents(address(&w)?)
        .await?
        .into_iter()
        .map(|r| (r.agent.to_lowercase(), (r.expires_at.parse().unwrap_or(0), r.is_expired.unwrap_or(false))))
        .collect();
    let mut out = Vec::new();
    for a in s.store.agents(&w).await? {
        let next = match (a.status, listed.get(&a.address)) {
            (AgentStatus::Pending | AgentStatus::Active, Some((_, true))) => Some(AgentStatus::Expired),
            (AgentStatus::Pending, Some(_)) => Some(AgentStatus::Active),
            (AgentStatus::Active, None) => Some(AgentStatus::Revoked),
            _ => None,
        };
        let mut status = a.status;
        if let Some(n) = next {
            let exp = listed.get(&a.address).map(|(e, _)| *e).filter(|e| *e > 0);
            s.store.set_agent_status(&a.address, n, exp, now).await?;
            s.store.audit(now, Some(&w), "agent.status", &json!({"agent": a.address, "role": a.role, "from": a.status, "to": n})).await?;
            status = n;
        }
        if status.is_live() || next.is_some() {
            out.push(json!({"role": a.role, "agent": a.address, "status": status}));
        }
    }
    Ok(Json(json!({"agents": out})))
}

async fn agents_revoke(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    if let Some(snap) = s.engine.snapshot(&w).await?
        && !snap.state.is_final()
    {
        return Err(ApiError::new(StatusCode::CONFLICT, "stop the running session before revoking its agents"));
    }
    let calls: Vec<Value> = s
        .store
        .agents(&w)
        .await?
        .iter()
        .filter(|a| a.status == AgentStatus::Active)
        .map(|a| Ok(json!({"role": a.role, "agent": a.address, "call": call_json(&calls::revoke_agent(address(&a.address)?))})))
        .collect::<ApiResult<_>>()?;
    Ok(Json(json!({"revoke": calls})))
}

#[derive(Deserialize)]
struct TxBody {
    to: Address,
    data: Bytes,
    nonce: u64,
    signature_chain_id: u64,
    gas_limit: Option<u64>,
    signature: Option<String>,
}

/// Only the main-wallet setup calls Pinmaker asks for: agents and the referral bind.
fn setup_call(to: Address, data: &[u8]) -> ApiResult<()> {
    let sel: [u8; 4] = data.get(..4).and_then(|s| s.try_into().ok()).ok_or_else(|| ApiError::bad("calldata too short"))?;
    let ok = (to == precompile::ACCOUNT
        && [
            IAccount::approveAgentCall::SELECTOR,
            IAccount::revokeAgentCall::SELECTOR,
            IAccount::replaceAgentCall::SELECTOR,
            IAccount::updateAgentExpirationCall::SELECTOR,
        ]
        .contains(&sel))
        || (to == precompile::REFERRAL && sel == IReferral::bindCall::SELECTOR);
    if !ok {
        return Err(ApiError::bad("only agent and referral setup calls can be prepared here"));
    }
    Ok(())
}

fn user_action(s: &AppState, b: &TxBody) -> ApiResult<UserAction> {
    setup_call(b.to, &b.data)?;
    Ok(UserAction {
        targetChainId: s.network.chain_id(),
        to: b.to,
        nonce: b.nonce,
        gasLimit: b.gas_limit.unwrap_or(eip712::DEFAULT_GAS_LIMIT),
        data: b.data.clone(),
    })
}

async fn tx_typed_data(State(s): State<AppState>, Authed(_): Authed, Json(b): Json<TxBody>) -> ApiResult<Json<Value>> {
    let action = user_action(&s, &b)?;
    Ok(Json(eip712::typed_data_json(&action, b.signature_chain_id)))
}

async fn tx_encode(State(s): State<AppState>, Authed(_): Authed, Json(b): Json<TxBody>) -> ApiResult<Json<Value>> {
    let action = user_action(&s, &b)?;
    let sig = hex::decode(b.signature.as_deref().ok_or_else(|| ApiError::bad("signature is required"))?.trim_start_matches("0x"))
        .map_err(|_| ApiError::bad("signature is not hex"))?;
    let (raw, hash) = eip712::encode(&action, b.signature_chain_id, &sig).map_err(|e| ApiError::bad(e.to_string()))?;
    // the browser submits this to PopDEX's RPC itself
    Ok(Json(json!({"raw": raw, "hash": hash})))
}

// -- sessions ----------------------------------------------------------------------------

async fn session_start(State(s): State<AppState>, Authed(w): Authed, Json(cfg): Json<SessionConfig>) -> ApiResult<Json<Value>> {
    if cfg.mode == SessionMode::Live {
        let rest = s.rest.as_ref().ok_or_else(|| ApiError::unavailable("PopDEX reads are off on this server"))?;
        let bal = rest.usdt_balance(address(&w)?).await?;
        let available = bal.get("available").and_then(f64_of).unwrap_or(0.0);
        if available < cfg.margin_usd {
            return Err(ApiError::bad(format!("available balance ${available:.2} is below the session margin ${:.2}", cfg.margin_usd)));
        }
    }
    let id = s.engine.start(&w, cfg).await?;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize, Default)]
struct StopBody {
    flatten: Option<bool>,
}

async fn session_stop(State(s): State<AppState>, Authed(w): Authed, body: Option<Json<StopBody>>) -> ApiResult<Json<Value>> {
    let flatten = body.map(|Json(b)| b).unwrap_or_default().flatten.unwrap_or(true);
    let id = s.engine.stop(&w, "user stop", flatten).await?;
    Ok(Json(json!({"id": id, "flatten": flatten})))
}

async fn session_status(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    let current = s.engine.snapshot(&w).await?;
    let history = s.store.sessions(&w, 10).await?;
    Ok(Json(json!({"current": current, "history": history})))
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<i64>,
}

async fn fills(State(s): State<AppState>, Authed(w): Authed, Query(q): Query<Limit>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"fills": s.store.fills(&w, 0, q.limit.unwrap_or(100).clamp(1, 500)).await?})))
}

async fn audit_trail(State(s): State<AppState>, Authed(w): Authed, Query(q): Query<Limit>) -> ApiResult<Json<Value>> {
    Ok(Json(json!({"entries": s.store.audit_for(&w, q.limit.unwrap_or(100).clamp(1, 500)).await?})))
}

async fn stream(State(s): State<AppState>, Authed(w): Authed, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| pump(s, w, socket))
}

async fn pump(s: AppState, wallet: String, mut socket: WebSocket) {
    let mut rx = s.engine.snapshots.subscribe();
    if let Ok(Some(snap)) = s.engine.snapshot(&wallet).await
        && socket.send(Message::Text(json!({"type": "snapshot", "data": snap}).to_string().into())).await.is_err()
    {
        return;
    }
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    loop {
        tokio::select! {
            r = rx.recv() => match r {
                Ok(snap) if snap.wallet == wallet => {
                    if socket.send(Message::Text(json!({"type": "snapshot", "data": snap}).to_string().into())).await.is_err() {
                        return;
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
            m = socket.recv() => match m {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            },
            _ = ping.tick() => {
                if socket.send(Message::Ping(Vec::new().into())).await.is_err() {
                    return;
                }
            }
        }
    }
}
