//! Safety-agent watchdog: a separate process that cancels every live user's orders with
//! their safety agent key if the engine stops heartbeating. The safety key is a second
//! PopDEX agent, so this works even if the engine process (and its trading keys) is gone.

use std::sync::Arc;
use std::time::Duration;

use pinmaker_popdex::Network;
use pinmaker_popdex::calls;
use pinmaker_popdex::signer::{AgentSigner, GasParams, NonceClock};
use pinmaker_store::{AgentRole, AgentStatus, MasterKey, SessionMode, Store};
use serde_json::json;

use crate::keys::load_signer;
use crate::live::{Broadcaster, DEFAULT_GAS_LIMIT};

/// Fires once when the heartbeat is older than `stale_after_ms`; re-arms when it recovers.
#[derive(Debug, Clone)]
pub struct HeartbeatMonitor {
    pub stale_after_ms: i64,
    last_ms: Option<i64>,
    fired: bool,
}

impl HeartbeatMonitor {
    pub fn new(stale_after_ms: i64) -> Self {
        Self { stale_after_ms, last_ms: None, fired: false }
    }

    pub fn observe(&mut self, heartbeat_ms: i64) {
        if self.last_ms.is_none_or(|l| heartbeat_ms > l) {
            self.last_ms = Some(heartbeat_ms);
        }
    }

    /// True exactly once per outage. Before the first heartbeat there is nothing to guard.
    pub fn check(&mut self, now_ms: i64) -> bool {
        let Some(last) = self.last_ms else { return false };
        let stale = now_ms - last > self.stale_after_ms;
        if !stale {
            self.fired = false;
            return false;
        }
        if self.fired {
            return false;
        }
        self.fired = true;
        true
    }
}

pub struct Target {
    pub wallet: String,
    pub signer: AgentSigner,
}

/// Signs and sends `cancelAllOrders(wallet, every market)` with each safety key.
pub async fn cancel_everything(targets: &[Target], broadcaster: &dyn Broadcaster, now_ms: u64) -> Vec<(String, Result<String, String>)> {
    let mut out = Vec::new();
    let mut nonces = NonceClock::default();
    for t in targets {
        let call = calls::cancel_all(t.signer.delegator(), 0);
        let res = match nonces.next(now_ms).and_then(|n| t.signer.sign(&call, n, GasParams { gas_price: 0, gas_limit: DEFAULT_GAS_LIMIT })) {
            Ok(signed) => broadcaster.broadcast(&signed.raw).await.map(|r| format!("{:#x}", r.tx_hash)).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        out.push((t.wallet.clone(), res));
    }
    out
}

/// Safety keys for every running live session.
pub async fn live_targets(store: &dyn Store, master: &MasterKey, network: Network) -> Vec<Target> {
    let mut out = Vec::new();
    for s in store.running_sessions().await.unwrap_or_default() {
        if s.mode != SessionMode::Live {
            continue;
        }
        let agents = store.agents(&s.wallet).await.unwrap_or_default();
        if let Some(rec) = agents.iter().find(|a| a.role == AgentRole::Safety && a.status == AgentStatus::Active)
            && let Ok(signer) = load_signer(master, rec, network)
        {
            out.push(Target { wallet: s.wallet.clone(), signer });
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct WatchdogConfig {
    pub health_url: String,
    pub stale_after_ms: i64,
    pub poll_ms: u64,
    pub network: Network,
}

/// Polls the API's health endpoint for the engine heartbeat. Runs until the process ends.
pub async fn run(cfg: WatchdogConfig, store: Arc<dyn Store>, master: Arc<MasterKey>, broadcaster: Arc<dyn Broadcaster>) {
    let http = reqwest_client();
    let mut mon = HeartbeatMonitor::new(cfg.stale_after_ms);
    let mut tick = tokio::time::interval(Duration::from_millis(cfg.poll_ms));
    loop {
        tick.tick().await;
        let now = pinmaker_popdex::ws::now_ms();
        if let Some(hb) = fetch_heartbeat(&http, &cfg.health_url).await {
            mon.observe(hb);
        }
        if mon.check(now) {
            tracing::warn!("engine heartbeat stale: cancelling every live session's orders with safety agents");
            let targets = live_targets(store.as_ref(), &master, cfg.network).await;
            let results = cancel_everything(&targets, broadcaster.as_ref(), now as u64).await;
            for (wallet, r) in &results {
                let detail = match r {
                    Ok(h) => json!({"result": "sent", "tx": h}),
                    Err(e) => json!({"result": "failed", "error": e}),
                };
                let _ = store.audit(now, Some(wallet), "watchdog.cancel_all", &detail).await;
            }
            let _ = store.audit(now, None, "watchdog.fired", &json!({"targets": results.len()})).await;
        }
    }
}

fn reqwest_client() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_secs(3)).build().expect("http client")
}

async fn fetch_heartbeat(http: &reqwest::Client, url: &str) -> Option<i64> {
    let v: serde_json::Value = http.get(url).send().await.ok()?.json().await.ok()?;
    v.get("heartbeat_ms")?.as_i64()
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Mutex;

    use alloy_primitives::{Address, B256, Bytes};
    use alloy_signer_local::PrivateKeySigner;
    use async_trait::async_trait;
    use pinmaker_popdex::rpc::SendResult;

    use super::*;

    #[test]
    fn fires_once_per_outage_and_only_after_a_first_heartbeat() {
        let mut m = HeartbeatMonitor::new(15_000);
        assert!(!m.check(1_000_000), "no heartbeat yet: nothing is running");
        m.observe(100_000);
        assert!(!m.check(110_000));
        assert!(m.check(115_001));
        assert!(!m.check(120_000), "already fired");
        m.observe(125_000);
        assert!(!m.check(126_000));
        m.observe(120_000); // out-of-order poll result is ignored
        assert!(m.check(140_001), "re-armed after recovery");
    }

    struct Recorder(Mutex<Vec<Bytes>>);

    #[async_trait]
    impl Broadcaster for Recorder {
        async fn broadcast(&self, raw: &Bytes) -> Result<SendResult, pinmaker_popdex::Error> {
            self.0.lock().unwrap().push(raw.clone());
            Ok(SendResult { tx_hash: B256::ZERO, write_quota: None, cancel_quota: None })
        }
    }

    #[tokio::test]
    async fn cancels_every_market_for_every_target() {
        let key = PrivateKeySigner::from_str("0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80").unwrap();
        let wallet: Address = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8".parse().unwrap();
        let targets = vec![Target { wallet: format!("{wallet:#x}"), signer: AgentSigner::new(key, wallet, Network::Testnet) }];
        let rec = Recorder(Mutex::new(vec![]));
        let r = cancel_everything(&targets, &rec, 1_000).await;
        assert!(r[0].1.is_ok());
        let raw = rec.0.lock().unwrap()[0].clone();
        // the signed transaction carries cancelAllOrders(wallet, 0) as its input
        let input = calls::cancel_all(wallet, 0).data;
        assert!(raw.windows(input.len()).any(|w| w == input.as_ref()));
    }
}
