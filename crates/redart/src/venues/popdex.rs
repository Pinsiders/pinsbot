//! PopDEX execution, live: market orders signed by the user's own trading agent, with redart's
//! Builder fee on each. Paper trading is `paper.rs`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::Address;
use alloy_signer_local::PrivateKeySigner;
use async_trait::async_trait;
use redart_popdex::calls::{self, BuilderFee, Call};
use redart_popdex::feeds::{AccountEvent, PositionUpdate, spawn_account_feed};
use redart_popdex::rest::{RestClient, SharedBudget};
use redart_popdex::rpc::{RpcClient, SendGate};
use redart_popdex::signer::{AgentSigner, GasParams, NonceClock};
use redart_popdex::ws::now_ms;
use redart_popdex::{Error as PdError, Network};
use serde_json::Value;

use super::{Fill, Spec, Specs, Venue, check_notional, size};
use crate::command::Exchange;
use crate::markets::{Market, Markets};
use crate::prices::PriceBook;

/// PopDEX's gas settings for agent transactions (gas price 0, as its docs use).
const GAS: GasParams = GasParams { gas_price: 0, gas_limit: 50_000_000 };
/// A market order may fill up to 1% from the price PopDEX sees.
const SLIPPAGE: &str = "0.01";

// -- live ----------------------------------------------------------------------------------

/// What PopDEX's account channel last pushed, while connected. REST fills the gaps.
#[derive(Debug, Default)]
struct AccountView {
    connected: bool,
    available: Option<f64>,
    /// Signed base quantity per symbol, for symbols pushed since the connection opened.
    positions: HashMap<String, f64>,
}

pub struct PopdexLive {
    account: Address,
    fee: Option<BuilderFee>,
    feed: Option<tokio::task::JoinHandle<()>>,
    signer: AgentSigner,
    rpc: RpcClient,
    rest: RestClient,
    markets: Arc<Markets>,
    prices: PriceBook,
    nonce: Mutex<NonceClock>,
    /// Leverage this process last set per symbol (set again only when it changes).
    leverage: Mutex<HashMap<u16, u32>>,
    /// One order at a time for the account, so nonces, leverage and positions stay in step.
    ops: tokio::sync::Mutex<()>,
    view: std::sync::Arc<Mutex<AccountView>>,
}

impl PopdexLive {
    /// One user's account, traded by their own agent `key` (approved for that account only).
    /// Sending also needs `REDART_ALLOW_SEND=<network>`; without it every order is refused
    /// by the PopDEX client's send gate.
    /// `budget` is PopDEX's request budget for this IP, shared by every user's venue.
    pub fn new(
        network: Network,
        account: Address,
        key: PrivateKeySigner,
        markets: Arc<Markets>,
        prices: PriceBook,
        fee: Option<BuilderFee>,
        budget: SharedBudget,
    ) -> Result<Self, String> {
        let rest = RestClient::new(network, budget.clone()).map_err(|e| e.to_string())?;
        let rpc = RpcClient::new(network, budget, SendGate::from_env(network)).map_err(|e| e.to_string())?;
        let view = std::sync::Arc::new(Mutex::new(AccountView::default()));
        // Follow the account channel so the balance and positions are already in memory at
        // trade time; without it every check goes to REST.
        let feed = match spawn_account_feed(network, &[account]) {
            Ok(mut rx) => {
                let v = view.clone();
                let symbol_side = |p: &PositionUpdate| if p.position_side == "Short" { -p.hold_qty } else { p.hold_qty };
                Some(tokio::spawn(async move {
                    while let Some(ev) = rx.recv().await {
                        let mut a = v.lock().expect("account view lock");
                        match ev {
                            AccountEvent::Status { connected, .. } => {
                                a.connected = connected;
                                if !connected {
                                    // pushes may be missed while down: forget what we had
                                    a.available = None;
                                    a.positions.clear();
                                }
                            }
                            AccountEvent::Balance { available_margin: Some(m), .. } => a.available = Some(m),
                            AccountEvent::Position(p) => {
                                let q = symbol_side(&p);
                                a.positions.insert(p.symbol.clone(), q);
                            }
                            _ => {}
                        }
                    }
                }))
            }
            Err(e) => {
                tracing::warn!("PopDEX account feed unavailable ({e}); balance and positions come from REST");
                None
            }
        };
        Ok(Self {
            account,
            fee,
            feed,
            signer: AgentSigner::new(key, account, network),
            rpc,
            rest,
            markets,
            prices,
            nonce: Mutex::default(),
            leverage: Mutex::default(),
            ops: tokio::sync::Mutex::new(()),
            view,
        })
    }

    async fn position(&self, symbol: &str) -> Result<f64, String> {
        {
            let a = self.view.lock().expect("account view lock");
            if a.connected
                && let Some(q) = a.positions.get(symbol)
            {
                return Ok(*q);
            }
        }
        let positions = self.rest.positions(self.account).await.map_err(|e| e.to_string())?;
        Ok(positions
            .as_array()
            .into_iter()
            .flatten()
            .filter(|p| p["symbol"].as_str() == Some(symbol))
            .map(|p| if p["positionSide"].as_str() == Some("Short") { -num(&p["holdQty"]) } else { num(&p["holdQty"]) })
            .sum())
    }

    /// Signs, sends, and waits briefly for the receipt. `Ok((hash, confirmed))`.
    async fn send(&self, call: Call) -> Result<(String, bool), String> {
        let nonce = self.nonce.lock().expect("nonce lock").next(now_ms() as u64).map_err(|e| e.to_string())?;
        let tx = self.signer.sign(&call, nonce, GAS).map_err(|e| e.to_string())?;
        match self.rpc.send_raw(&tx.raw).await {
            Ok(_) => {}
            Err(PdError::SendLocked) => return Err("sending is locked on this server (REDART_ALLOW_SEND)".into()),
            Err(e) => return Err(e.to_string()),
        }
        let hash = tx.hash;
        // check often: the reply waits on this receipt
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Ok(Some(r)) = self.rpc.receipt(hash).await {
                if r["status"].as_str() == Some("0x1") {
                    return Ok((format!("{hash}"), true));
                }
                let why = self.rpc.tx_failure(hash).await.ok().flatten().unwrap_or_else(|| "rejected".into());
                return Err(format!("PopDEX rejected the order: {why}"));
            }
        }
        Ok((format!("{hash}"), false))
    }

    pub fn account(&self) -> Address {
        self.account
    }

    fn client_id(&self) -> Result<alloy_primitives::B256, String> {
        calls::client_order_id(&format!("redart-{}", now_ms())).map_err(|e| e.to_string())
    }
}

impl Drop for PopdexLive {
    fn drop(&mut self) {
        // the account channel belongs to this venue: it stops with it
        if let Some(f) = self.feed.take() {
            f.abort();
        }
    }
}

fn num(v: &Value) -> f64 {
    match v {
        Value::String(s) => s.parse().unwrap_or(0.0),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

#[async_trait]
impl Venue for PopdexLive {
    fn label(&self) -> &'static str {
        "PopDEX"
    }

    fn exchange(&self) -> Exchange {
        Exchange::PopDex
    }

    fn spec(&self, m: &Market) -> Result<Spec, String> {
        self.markets.spec(m)
    }

    async fn available_usd(&self) -> Result<f64, String> {
        {
            let a = self.view.lock().expect("account view lock");
            if a.connected
                && let Some(v) = a.available
            {
                return Ok(v);
            }
        }
        let b = self.rest.usdt_balance(self.account).await.map_err(|e| e.to_string())?;
        Ok(num(&b["available"]))
    }

    async fn open(&self, market: &Market, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        let m = self.markets.get(market)?;
        let spec = self.markets.spec(market)?;
        let _one_at_a_time = self.ops.lock().await;
        let q = self.prices.quote(&m.symbol, now_ms())?;
        let px = q.touch(side);
        let (qty, notional) = size(usd, px, m.lot);
        check_notional(notional, &spec, px, market.name())?;
        let set = self.leverage.lock().expect("leverage lock").get(&m.symbol_id).copied();
        if set != Some(leverage) {
            let lev = u8::try_from(leverage).map_err(|_| "leverage too high".to_string())?;
            self.send(calls::update_leverage(self.account, m.symbol_id, lev)).await?;
            self.leverage.lock().expect("leverage lock").insert(m.symbol_id, leverage);
        }
        let call = calls::market_order(self.account, &m.market_ref(), self.client_id()?, side, qty, SLIPPAGE, self.fee).map_err(|e| e.to_string())?;
        let (tx, confirmed) = self.send(call).await?;
        Ok(Fill { qty: f64::from(side) * qty, px, tx: Some(tx), confirmed })
    }

    async fn close(&self, market: &Market) -> Result<Fill, String> {
        let m = self.markets.get(market)?;
        let _one_at_a_time = self.ops.lock().await;
        let held = self.position(&m.symbol).await?;
        if held.abs() < m.lot / 2.0 {
            return Err(format!("there is no open {} position", market.name()));
        }
        let side: i8 = if held > 0.0 { -1 } else { 1 };
        let px = self.prices.quote(&m.symbol, now_ms()).map(|q| q.touch(side)).unwrap_or(0.0);
        let call =
            calls::reduce_only_market(self.account, &m.market_ref(), self.client_id()?, side, held.abs(), SLIPPAGE, self.fee).map_err(|e| e.to_string())?;
        let (tx, confirmed) = self.send(call).await?;
        Ok(Fill { qty: -held, px, tx: Some(tx), confirmed })
    }
}
