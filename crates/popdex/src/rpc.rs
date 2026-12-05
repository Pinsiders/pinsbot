//! JSON-RPC (`/api/v1/web3/rpc`): calls, receipts, gas, and the locked send path.

use std::time::Instant;

use alloy_primitives::{Address, B256, Bytes};
use alloy_sol_types::SolCall;
use serde_json::{Value, json};

use crate::abi::{IMegaPop, IReferral, MegaPopEpochInfo, PoolTokenAmountView};
use crate::config::{Network, precompile};
use crate::error::{Error, Result};
use crate::rest::{REQUIRED_WAIT, SharedBudget, gate, header_u32, http_client};

/// Sending is locked unless `BOT_ALLOW_SEND` equals the network's name ("testnet"
/// or "mainnet"). The owner's rule: nothing is sent without an explicit go.
#[derive(Debug, Clone, Copy)]
pub struct SendGate {
    network: Network,
    unlocked: bool,
}

impl SendGate {
    pub fn locked(network: Network) -> Self {
        Self { network, unlocked: false }
    }
    pub fn from_env(network: Network) -> Self {
        Self::from_value(network, std::env::var("BOT_ALLOW_SEND").ok().as_deref())
    }
    /// The rule itself: unlocked only when the value names exactly this network.
    pub fn from_value(network: Network, value: Option<&str>) -> Self {
        Self { network, unlocked: value.is_some_and(|v| v.trim() == network.name()) }
    }
    pub fn is_unlocked(&self) -> bool {
        self.unlocked
    }
    pub fn network(&self) -> Network {
        self.network
    }
}

/// What PopDEX reports after a write.
#[derive(Debug, Clone)]
pub struct SendResult {
    pub tx_hash: B256,
    pub write_quota: Option<u32>,
    pub cancel_quota: Option<u32>,
}

#[derive(Clone)]
pub struct RpcClient {
    http: reqwest::Client,
    url: String,
    budget: SharedBudget,
    gate: SendGate,
}

impl RpcClient {
    pub fn new(network: Network, budget: SharedBudget, gate: SendGate) -> Result<Self> {
        Self::with_http(network, budget, gate, http_client()?)
    }

    /// On a shared client (`rest::http_client`), so its connection stays warm.
    pub fn with_http(network: Network, budget: SharedBudget, gate: SendGate, http: reqwest::Client) -> Result<Self> {
        if gate.network() != network {
            return Err(Error::Invalid("send gate is for a different network".into()));
        }
        Ok(Self { http, url: network.rpc_url().to_string(), budget, gate })
    }

    /// One JSON-RPC call. Every call waits out PopDEX's throttle first (`rest::gate`); a read
    /// refused for the rate (429) asks once more, a send never does (a second send could
    /// place the order twice).
    async fn call_raw(&self, method: &str, params: Value) -> Result<(Value, reqwest::header::HeaderMap)> {
        let may_ask_again = method != "eth_sendRawTransaction";
        let mut asked_again = false;
        let (resp, headers) = loop {
            gate(&self.budget, false).await?;
            let resp = self.http.post(&self.url).json(&json!({"jsonrpc": "2.0", "id": "1", "method": method, "params": params})).send().await?;
            let status = resp.status();
            let headers = resp.headers().clone();
            let now = Instant::now();
            let mut b = self.budget.lock().expect("budget lock");
            b.observe(header_u32(&headers, "x-ratelimit-weight-used"), now);
            if status.as_u16() == 429 {
                let wait = b.on_throttled(header_u32(&headers, "retry-after").map(f64::from), now);
                if !may_ask_again || asked_again || wait > REQUIRED_WAIT.as_secs_f64() {
                    return Err(Error::RateLimited(wait));
                }
                asked_again = true;
                continue;
            }
            break (resp, headers);
        };
        let body: Value = resp.json().await?;
        if let Some(e) = body.get("error") {
            return Err(Error::Rpc {
                code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
                message: e.get("message").and_then(Value::as_str).unwrap_or_default().to_string(),
            });
        }
        Ok((body.get("result").cloned().unwrap_or(Value::Null), headers))
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        Ok(self.call_raw(method, params).await?.0)
    }

    fn hex_u128(v: &Value) -> Result<u128> {
        let s = v.as_str().ok_or_else(|| Error::Invalid(format!("not hex: {v}")))?;
        u128::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|e| Error::Invalid(format!("{s}: {e}")))
    }

    pub async fn block_number(&self) -> Result<u64> {
        Ok(Self::hex_u128(&self.call("eth_blockNumber", json!([])).await?)? as u64)
    }

    pub async fn gas_price(&self) -> Result<u128> {
        Self::hex_u128(&self.call("eth_gasPrice", json!([])).await?)
    }

    pub async fn estimate_gas(&self, from: Address, to: Address, data: &Bytes) -> Result<u64> {
        Ok(Self::hex_u128(&self.call("eth_estimateGas", json!([{"from": from, "to": to, "data": data}])).await?)? as u64)
    }

    pub async fn eth_call(&self, to: Address, data: Bytes) -> Result<Bytes> {
        let v = self.call("eth_call", json!([{"to": to, "data": data}, "latest"])).await?;
        Ok(serde_json::from_value(v)?)
    }

    pub async fn receipt(&self, hash: B256) -> Result<Option<Value>> {
        let v = self.call("eth_getTransactionReceipt", json!([hash])).await?;
        Ok((!v.is_null()).then_some(v))
    }

    pub async fn tx_failure(&self, hash: B256) -> Result<Option<String>> {
        let v = self.call("core_getTransactionFailure", json!([hash])).await?;
        Ok(v.get("message").and_then(Value::as_str).map(str::to_string))
    }

    /// Broadcasts a signed transaction. Refused unless the send gate is unlocked.
    pub async fn send_raw(&self, raw: &Bytes) -> Result<SendResult> {
        if !self.gate.is_unlocked() {
            return Err(Error::SendLocked);
        }
        let (v, headers) = self.call_raw("eth_sendRawTransaction", json!([raw])).await?;
        Ok(SendResult {
            tx_hash: serde_json::from_value(v)?,
            write_quota: header_u32(&headers, "x-ratelimit-writequota"),
            cancel_quota: header_u32(&headers, "x-ratelimit-cancelquota"),
        })
    }

    /// Pending-nonce for a main wallet (EIP-712 and standard transactions share it).
    pub async fn transaction_count(&self, account: Address) -> Result<u64> {
        Ok(Self::hex_u128(&self.call("eth_getTransactionCount", json!([account, "pending"])).await?)? as u64)
    }

    /// The referral code a user is bound to, read on chain (no login needed).
    pub async fn referral_bound_code(&self, user: Address) -> Result<Option<String>> {
        let out = self.eth_call(precompile::REFERRAL, IReferral::getBoundCodeCall { user }.abi_encode().into()).await?;
        Ok(crate::calls::referral_code_string(IReferral::getBoundCodeCall::abi_decode_returns(&out)?))
    }

    // -- MegaPop reads -------------------------------------------------------------------

    pub async fn megapop_latest_epoch(&self) -> Result<u16> {
        let out = self.eth_call(precompile::MEGAPOP, IMegaPop::getLatestEpochIdCall {}.abi_encode().into()).await?;
        Ok(IMegaPop::getLatestEpochIdCall::abi_decode_returns(&out)?)
    }

    pub async fn megapop_epoch(&self, epoch: u16) -> Result<MegaPopEpochInfo> {
        let out = self.eth_call(precompile::MEGAPOP, IMegaPop::getMegaPopEpochInfoCall { epoch }.abi_encode().into()).await?;
        Ok(IMegaPop::getMegaPopEpochInfoCall::abi_decode_returns(&out)?)
    }

    pub async fn megapop_pool(&self, epoch: u16) -> Result<Vec<PoolTokenAmountView>> {
        let out = self.eth_call(precompile::MEGAPOP, IMegaPop::getEpochPoolCall { epoch }.abi_encode().into()).await?;
        Ok(IMegaPop::getEpochPoolCall::abi_decode_returns(&out)?)
    }

    pub async fn megapop_tickets(&self, epoch: u16, account: Address) -> Result<u64> {
        let out = self.eth_call(precompile::MEGAPOP, IMegaPop::getAccountTicketCountCall { epoch, account }.abi_encode().into()).await?;
        Ok(IMegaPop::getAccountTicketCountCall::abi_decode_returns(&out)?)
    }
}
