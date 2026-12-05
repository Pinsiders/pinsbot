//! PopDEX REST under the shared per-IP weight budget (1,200 per 60 s, shared by REST and
//! RPC from this machine). The client trusts `X-RateLimit-Weight-Used` over its own
//! arithmetic: optional calls are skipped near a soft limit, 429 blocks for Retry-After
//! (or exponential backoff), and a WAF 403 blocks for five minutes.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alloy_primitives::Address;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::config::Network;
use crate::error::{Error, Result};

#[derive(Debug)]
pub struct WeightBudget {
    pub soft_limit: u32,
    pub last_used: Option<u32>,
    last_seen: Option<Instant>,
    blocked_until: Option<Instant>,
    backoff_attempt: u32,
    pub max_used: u32,
}

impl WeightBudget {
    pub fn new(soft_limit: u32) -> Self {
        Self { soft_limit, last_used: None, last_seen: None, blocked_until: None, backoff_attempt: 0, max_used: 0 }
    }

    pub fn allow(&self, optional: bool, now: Instant) -> std::result::Result<(), Error> {
        if let Some(until) = self.blocked_until
            && now < until
        {
            return Err(Error::RateLimited((until - now).as_secs_f64()));
        }
        if optional
            && let (Some(used), Some(seen)) = (self.last_used, self.last_seen)
            && now.duration_since(seen) < Duration::from_secs(60)
            && used >= self.soft_limit
        {
            return Err(Error::BudgetSkipped);
        }
        Ok(())
    }

    pub fn observe(&mut self, used: Option<u32>, now: Instant) {
        if let Some(u) = used {
            self.last_used = Some(u);
            self.last_seen = Some(now);
            self.max_used = self.max_used.max(u);
            self.backoff_attempt = 0;
        }
    }

    pub fn on_throttled(&mut self, retry_after_s: Option<f64>, now: Instant) -> f64 {
        let wait = retry_after_s.unwrap_or_else(|| {
            let w = 2f64.powi(self.backoff_attempt as i32).min(60.0) * (1.0 + rand::random::<f64>() * 0.25);
            self.backoff_attempt += 1;
            w
        });
        let until = now + Duration::from_secs_f64(wait);
        self.blocked_until = Some(self.blocked_until.map_or(until, |b| b.max(until)));
        wait
    }
}

pub type SharedBudget = Arc<Mutex<WeightBudget>>;

pub fn shared_budget(soft_limit: u32) -> SharedBudget {
    Arc::new(Mutex::new(WeightBudget::new(soft_limit)))
}

pub(crate) fn header_u32(h: &reqwest::header::HeaderMap, name: &str) -> Option<u32> {
    h.get(name)?.to_str().ok()?.trim().parse().ok()
}

#[derive(Clone)]
pub struct RestClient {
    http: reqwest::Client,
    base: String,
    pub budget: SharedBudget,
}

/// A configured futures market (`GET /api/v1/config/symbols`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SymbolConfig {
    pub symbol_id: String,
    pub symbol: String,
    pub status: String,
    pub tick_size: String,
    pub lot_size: String,
    pub min_qty: String,
    pub min_notional: String,
    pub default_leverage: String,
    pub funding_interval: String,
    /// "BTC", "US500", "kPEPE": the market without its quote token.
    #[serde(default)]
    pub base_token: String,
    /// "Crypto" or "Rwa" (stocks, indices, metals, oil).
    #[serde(default)]
    pub asset_class: String,
}

/// A futures market's leverage tiers (`GET /api/v1/config/futures-tier`); the first tier, for
/// the smallest positions, has the highest leverage.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FuturesTier {
    pub symbol: String,
    pub tiers: Vec<TierRow>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TierRow {
    pub leverage: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRow {
    pub agent: String,
    pub expires_at: String,
    pub name: Option<String>,
    pub is_expired: Option<bool>,
    pub agent_type: Option<String>,
}

/// One Builder a wallet authorized, as `GET /api/v1/account/{walletId}/authorized-builders`
/// returns it. Rates are decimals ("0.001" = 0.1%).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedBuilder {
    pub builder_wallet_id: String,
    pub spot_max_fee_rate: String,
    pub futures_max_fee_rate: String,
}

/// One market's ticker (`GET /api/v1/market/tickers`): the touch and the mark.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ticker {
    pub symbol: String,
    #[serde(default)]
    pub bid1_price: String,
    #[serde(default)]
    pub ask1_price: String,
    #[serde(default)]
    pub mark_price: String,
    #[serde(default)]
    pub status: String,
}

fn cursor_of(body: &Value, key: &str) -> Option<String> {
    body.get(key).and_then(|c| c.as_str().map(str::to_string).or_else(|| c.as_u64().map(|v| v.to_string())))
}

/// The HTTP client for PopDEX's REST and RPC. REST and RPC share one host behind Cloudflare,
/// and the client speaks HTTP/2, so one client for everything (every user's venue and the
/// ticker poll) keeps one multiplexed connection warm: a trade never waits on a new connection
/// (measured from the server on 2026-12-04: about 300 ms a call on a warm connection, 400 to
/// 900 ms on a new one).
pub fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("bot/0.1")
        .timeout(Duration::from_secs(15))
        .pool_idle_timeout(Duration::from_secs(300))
        .tcp_keepalive(Duration::from_secs(30))
        .tcp_nodelay(true)
        .build()?)
}

impl RestClient {
    pub fn new(network: Network, budget: SharedBudget) -> Result<Self> {
        Self::with_base(network.rest_url(), budget)
    }

    /// Against another host (a stand-in for tests).
    pub fn with_base(base: &str, budget: SharedBudget) -> Result<Self> {
        Ok(Self::with_http(base, budget, http_client()?))
    }

    /// On a shared client ([`http_client`]), so its connection stays warm.
    pub fn with_http(base: &str, budget: SharedBudget, http: reqwest::Client) -> Self {
        Self { http, base: base.trim_end_matches('/').to_string(), budget }
    }

    /// Full response body (`code`, `msg`, `data`, paging fields).
    pub async fn get(&self, path: &str, query: &[(&str, String)], optional: bool) -> Result<Value> {
        self.budget.lock().expect("budget lock").allow(optional, Instant::now())?;
        let resp = self.http.get(format!("{}{}", self.base, path)).query(query).send().await?;
        let status = resp.status();
        let used = header_u32(resp.headers(), "x-ratelimit-weight-used");
        let retry = header_u32(resp.headers(), "retry-after").map(f64::from);
        let now = Instant::now();
        {
            let mut b = self.budget.lock().expect("budget lock");
            // The /config/* endpoints report a different counter (observed 300 to 1,160
            // while every other endpoint showed this IP under 15), so they are not used
            // to judge the budget. 429s from them still count.
            if !path.starts_with("/api/v1/config/") {
                b.observe(used, now);
            }
            if status.as_u16() == 429 {
                return Err(Error::RateLimited(b.on_throttled(retry, now)));
            }
            if status.as_u16() == 403 {
                return Err(Error::RateLimited(b.on_throttled(Some(300.0), now)));
            }
        }
        let body: Value = resp.json().await?;
        if !status.is_success() || body.get("code").and_then(|c| c.as_str()) != Some("200") {
            return Err(Error::Api {
                code: body.get("code").map_or_else(|| status.as_str().to_string(), |c| c.to_string()),
                msg: body.get("msg").and_then(|m| m.as_str()).unwrap_or_default().to_string(),
            });
        }
        Ok(body)
    }

    pub async fn data<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)], optional: bool) -> Result<T> {
        let body = self.get(path, query, optional).await?;
        Ok(serde_json::from_value(body.get("data").cloned().unwrap_or(Value::Null))?)
    }

    pub async fn server_time_ms(&self) -> Result<i64> {
        let d: Value = self.data("/api/v1/time", &[], false).await?;
        d.get("systemTs").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()).ok_or_else(|| Error::Invalid("no systemTs".into()))
    }

    pub async fn symbols(&self) -> Result<Vec<SymbolConfig>> {
        self.data("/api/v1/config/symbols", &[("category", "Futures".into())], false).await
    }

    /// Every page of a list endpoint, `limit` rows at a time (PopDEX pages with `cursor`).
    pub async fn pages<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)], limit: usize, optional: bool) -> Result<Vec<T>> {
        let mut out: Vec<T> = Vec::new();
        let mut cursor = "0".to_string();
        for _ in 0..50 {
            let mut q = query.to_vec();
            q.push(("cursor", cursor.clone()));
            q.push(("limit", limit.to_string()));
            let body = self.get(path, &q, optional).await?;
            // an empty list comes back as `"data": null` (authorized builders, for one)
            let page: Vec<T> = match body.get("data") {
                None | Some(Value::Null) => Vec::new(),
                Some(rows) => serde_json::from_value(rows.clone())?,
            };
            let n = page.len();
            out.extend(page);
            let next = cursor_of(&body, "cursor").unwrap_or_default();
            let total = cursor_of(&body, "total").and_then(|t| t.parse::<usize>().ok());
            if n == 0 || next.is_empty() || next == cursor || total.is_some_and(|t| out.len() >= t) || (total.is_none() && n < limit) {
                break;
            }
            cursor = next;
        }
        Ok(out)
    }

    /// Every futures market's leverage tiers, all pages (PopDEX sends 20 at a time).
    pub async fn futures_tiers(&self) -> Result<Vec<FuturesTier>> {
        self.pages("/api/v1/config/futures-tier", &[], 100, false).await
    }

    /// Every futures market's ticker, all pages (one request for up to 100 markets, weight 2).
    pub async fn tickers(&self) -> Result<Vec<Ticker>> {
        self.pages("/api/v1/market/tickers", &[("category", "Futures".into())], 100, true).await
    }

    /// The leverage `wallet` has set on `symbol` (weight 1); None when it never set one.
    pub async fn futures_leverage(&self, wallet: Address, symbol: &str) -> Result<Option<u32>> {
        let rows: Vec<Value> = self.data(&format!("/api/v1/account/{wallet}/settings/futures-leverage"), &[("symbol", symbol.into())], false).await?;
        Ok(rows.iter().find(|r| r["symbol"].as_str() == Some(symbol)).and_then(|r| r["leverage"].as_str()).and_then(|l| l.parse().ok()))
    }

    /// One order of `wallet` by id, from the last 30 seconds (weight 5): status, filled size,
    /// average fill price, fees.
    pub async fn order(&self, wallet: Address, order_id: u128) -> Result<Value> {
        self.data(&format!("/api/v1/account/{wallet}/order"), &[("orderId", order_id.to_string())], false).await
    }

    pub async fn fee_rates(&self, symbol: &str) -> Result<Value> {
        self.data("/api/v1/config/fee-rate", &[("category", "Futures".into()), ("symbol", symbol.into())], true).await
    }

    pub async fn agents(&self, wallet: Address) -> Result<Vec<AgentRow>> {
        self.data(&format!("/api/v1/account/{wallet}/agents"), &[], false).await
    }

    /// Every Builder `wallet` authorized, all pages.
    pub async fn authorized_builders(&self, wallet: Address) -> Result<Vec<AuthorizedBuilder>> {
        self.pages(&format!("/api/v1/account/{wallet}/authorized-builders"), &[], 100, false).await
    }

    pub async fn usdt_balance(&self, wallet: Address) -> Result<Value> {
        self.data(&format!("/api/v1/account/{wallet}/token/USDT/balance"), &[], false).await
    }

    pub async fn positions(&self, wallet: Address) -> Result<Value> {
        self.data(&format!("/api/v1/account/{wallet}/positions"), &[("category", "Futures".into())], false).await
    }

    pub async fn open_orders(&self, wallet: Address) -> Result<Value> {
        self.data(&format!("/api/v1/account/{wallet}/orders"), &[("category", "Futures".into())], false).await
    }

    pub async fn settings(&self, wallet: Address) -> Result<Value> {
        self.data(&format!("/api/v1/account/{wallet}/settings"), &[], true).await
    }

    pub async fn referral_code(&self, code: &str) -> Result<Value> {
        self.data(&format!("/api/v1/referral/codes/{code}"), &[], true).await
    }
}
