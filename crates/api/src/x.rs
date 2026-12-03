//! Routes for Pinmaker on X.
//!
//! Signed in (the site): a one-time link code and the exact post to make, link status,
//! unlink, the caps and mode that bound what posts may do, and the account's recent commands.
//! Public: card images by id (they are posted on X anyway). Simulator only: post a mention
//! without X (`serve --x sim`).

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use pinmaker_store::crypto::random_bytes;
use pinmaker_store::{SessionMode, XSettings};
use pinmaker_x::Mention;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::routes::Authed;
use crate::{ApiError, ApiResult, AppState, XMode, XState};

const CODE_TTL_MS: i64 = 15 * 60_000;
/// No I, O, 0 or 1: nothing to misread when typing the code into a post.
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/x/link-code", post(link_code))
        .route("/x/link", get(link_status))
        .route("/x/unlink", post(unlink))
        .route("/x/settings", get(get_settings).post(put_settings))
        .route("/x/commands", get(commands))
        .route("/x/cards/{id}", get(card))
        .route("/x/sim", post(sim))
}

fn x(s: &AppState) -> ApiResult<&XState> {
    s.x.as_ref().ok_or_else(|| ApiError::unavailable("Pinmaker on X is not enabled on this server"))
}

fn now() -> i64 {
    pinmaker_popdex::ws::now_ms()
}

async fn link_code(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    let xs = x(&s)?;
    let bytes = random_bytes::<6>()?;
    let code: String =
        std::iter::once("PM".to_string()).chain(bytes.iter().map(|b| (CODE_ALPHABET[*b as usize % CODE_ALPHABET.len()] as char).to_string())).collect();
    let t = now();
    s.store.x_issue_code(&code, &w, t, CODE_TTL_MS).await?;
    s.store.audit(t, Some(&w), "x.link_code", &json!({"expires_ms": t + CODE_TTL_MS})).await?;
    let post = format!("@{} link {code}", xs.bot_handle);
    let intent = format!("https://x.com/intent/post?text={}", post.replace('@', "%40").replace(' ', "%20"));
    Ok(Json(json!({"code": code, "post": post, "intent_url": intent, "expires_ms": t + CODE_TTL_MS, "bot_handle": xs.bot_handle})))
}

async fn link_status(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    let xs = x(&s)?;
    let link = s.store.x_link_by_wallet(&w).await?;
    Ok(Json(json!({"link": link.map(|l| json!({"handle": l.handle, "linked_ms": l.linked_ms})), "bot_handle": xs.bot_handle})))
}

async fn unlink(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    x(&s)?;
    let _ = s.engine.stop(&w, "unlinked from X", true).await;
    let removed = s.store.x_unlink(&w).await?;
    if removed {
        s.store.audit(now(), Some(&w), "x.unlinked", &json!({"from": "site"})).await?;
    }
    Ok(Json(json!({"unlinked": removed})))
}

async fn get_settings(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<XSettings>> {
    x(&s)?;
    Ok(Json(s.store.x_settings(&w).await?))
}

fn check_settings(v: &XSettings, max_leverage: u8) -> Result<(), String> {
    let r = |ok: bool, msg: &str| if ok { Ok(()) } else { Err(msg.to_string()) };
    r((50.0..=1_000_000.0).contains(&v.margin_usd), "margin must be $50 to $1,000,000")?;
    r((1..=max_leverage).contains(&v.leverage), &format!("leverage must be 1x to {max_leverage}x"))?;
    r(v.loss_limit_pct > 0.0 && v.loss_limit_pct <= 20.0, "loss limit must be above 0% and at most 20%")?;
    r((12.0..=250.0).contains(&v.order_usd), "order size must be $12 to $250")?;
    r((100.0..=10_000_000.0).contains(&v.max_target_usd), "the largest target per post must be $100 to $10,000,000")?;
    r(v.daily_cap_usd >= v.max_target_usd && v.daily_cap_usd <= 50_000_000.0, "the daily cap must be at least the largest target per post")?;
    r((10.0..=100_000.0).contains(&v.max_trade_usd), "the largest trade must be $10 to $100,000")?;
    Ok(())
}

async fn put_settings(State(s): State<AppState>, Authed(w): Authed, Json(v): Json<XSettings>) -> ApiResult<Json<XSettings>> {
    x(&s)?;
    check_settings(&v, s.config.risk.max_leverage).map_err(ApiError::bad)?;
    let t = now();
    s.store.x_put_settings(&w, &v, t).await?;
    s.store.audit(t, Some(&w), "x.settings", &serde_json::to_value(&v).unwrap_or(Value::Null)).await?;
    Ok(Json(v))
}

async fn commands(State(s): State<AppState>, Authed(w): Authed) -> ApiResult<Json<Value>> {
    x(&s)?;
    let Some(link) = s.store.x_link_by_wallet(&w).await? else { return Ok(Json(json!({"commands": []}))) };
    let rows = s.store.x_mentions_for(&link.x_user_id, 50).await?;
    let list: Vec<Value> = rows
        .iter()
        .filter(|m| m.outcome != "ignored")
        .map(|m| json!({"tweet_id": m.tweet_id, "text": m.text, "command": m.command, "outcome": m.outcome, "reply": m.reply_text, "card": m.card, "received_ms": m.received_ms}))
        .collect();
    Ok(Json(json!({"commands": list, "handle": link.handle})))
}

async fn card(State(s): State<AppState>, Path(id): Path<String>) -> Response {
    let id = id.trim_end_matches(".png");
    match s.x.as_ref().and_then(|x| x.card(id)) {
        Some(png) => ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "public, max-age=86400")], png).into_response(),
        None => (StatusCode::NOT_FOUND, Json(json!({"error": "no such card"}))).into_response(),
    }
}

#[derive(Deserialize)]
struct SimBody {
    author_id: String,
    handle: Option<String>,
    text: String,
    tweet_id: Option<String>,
}

/// A post on the simulator: handled exactly as a real mention would be, reply returned here.
async fn sim(State(s): State<AppState>, Json(b): Json<SimBody>) -> ApiResult<Json<Value>> {
    let xs = x(&s)?;
    if xs.mode != XMode::Sim {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "the simulator is only open with serve --x sim"));
    }
    let t = now();
    let m = Mention {
        tweet_id: b.tweet_id.unwrap_or_else(|| format!("sim{t}{}", u32::from_be_bytes(random_bytes::<4>().unwrap_or([0; 4])))),
        author_id: b.author_id,
        author_handle: b.handle,
        text: b.text,
        created_ms: t,
        repost: false,
    };
    let Some((h, _rec)) = xs.executor.process(&m, t).await else {
        return Ok(Json(json!({"tweet_id": m.tweet_id, "duplicate": true})));
    };
    let card = h.reply.as_ref().and_then(|r| r.card.as_ref()).map(|c| {
        xs.keep_card(&c.id, c.png.clone());
        format!("/api/x/cards/{}.png", c.id)
    });
    Ok(Json(json!({
        "tweet_id": m.tweet_id,
        "command": h.command,
        "outcome": h.outcome,
        "reply": h.reply.as_ref().map(|r| r.text.clone()),
        "card_url": card,
        "mode": SessionMode::Paper.as_str(),
    })))
}
