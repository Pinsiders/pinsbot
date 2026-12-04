//! PopDEX execution: live (market orders signed by the user's own trading agent, with
//! Pinmaker's Builder fee on each) or paper (simulated fills at the live touch, nothing
//! signed or sent).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use alloy_primitives::Address;
use alloy_signer_local::PrivateKeySigner;
use async_trait::async_trait;
use pinmaker_popdex::calls::{self, BuilderFee, Call};
use pinmaker_popdex::feeds::{AccountEvent, PositionUpdate, spawn_account_feed};
use pinmaker_popdex::rest::{RestClient, SharedBudget};
use pinmaker_popdex::rpc::{RpcClient, SendGate};
use pinmaker_popdex::signer::{AgentSigner, GasParams, NonceClock};
use pinmaker_popdex::ws::now_ms;
use pinmaker_popdex::{Error as PdError, Network};
use serde_json::Value;

use super::{Fill, Venue, size};
use crate::markets::{Market, MarketInfo};
use crate::prices::PriceBook;

/// PopDEX's gas settings for agent transactions (gas price 0, as its docs use).
const GAS: GasParams = GasParams { gas_price: 0, gas_limit: 50_000_000 };
/// A market order may fill up to 1% from the price PopDEX sees.
const SLIPPAGE: &str = "0.01";

/// The position after rounding down to the lot must reach the market's minimum (PopDEX's own,
/// raised to `MVP_MIN_TRADE_USD`). The refusal names the smallest amount that works at this
/// price.
fn check_notional(notional: f64, m: &MarketInfo, px: f64) -> Result<(), String> {
    if notional + 1e-9 < m.min_notional {
        let step = m.lot * px;
        let smallest = (m.min_notional / step - 1e-9).ceil() * step;
        return Err(format!(
            "the smallest {} trade is ${:.0}; {} trades in steps of ${:.2} at this price, so use ${:.2} or more",
            m.market.name(),
            m.min_notional,
            m.market.name(),
            step,
            smallest
        ));
    }
    Ok(())
}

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
    /// Sending also needs `PINMAKER_ALLOW_SEND=<network>`; without it every order is refused
    /// by the PopDEX client's send gate.
    /// `budget` is PopDEX's request budget for this IP, shared by every user's venue.
    pub fn new(
        network: Network,
        account: Address,
        key: PrivateKeySigner,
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
            Err(PdError::SendLocked) => return Err("sending is locked on this server (PINMAKER_ALLOW_SEND)".into()),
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
        calls::client_order_id(&format!("pmx-{}", now_ms())).map_err(|e| e.to_string())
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

    async fn open(&self, m: &MarketInfo, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        let _one_at_a_time = self.ops.lock().await;
        let q = self.prices.quote(m.market.symbol(), now_ms())?;
        let px = q.touch(side);
        let (qty, notional) = size(usd, px, m.lot);
        check_notional(notional, m, px)?;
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

    async fn close(&self, m: &MarketInfo) -> Result<Fill, String> {
        let _one_at_a_time = self.ops.lock().await;
        let held = self.position(m.market.symbol()).await?;
        if held.abs() < m.lot / 2.0 {
            return Err(format!("there is no open {} position", m.market.name()));
        }
        let side: i8 = if held > 0.0 { -1 } else { 1 };
        let px = self.prices.quote(m.market.symbol(), now_ms()).map(|q| q.touch(side)).unwrap_or(0.0);
        let call =
            calls::reduce_only_market(self.account, &m.market_ref(), self.client_id()?, side, held.abs(), SLIPPAGE, self.fee).map_err(|e| e.to_string())?;
        let (tx, confirmed) = self.send(call).await?;
        Ok(Fill { qty: -held, px, tx: Some(tx), confirmed })
    }
}

// -- paper ---------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default)]
struct PaperPos {
    qty: f64,
    entry: f64,
    margin: f64,
}

#[derive(Debug)]
struct PaperBook {
    available: f64,
    positions: HashMap<Market, PaperPos>,
}

/// Fills at the live PopDEX touch, with margin taken from a simulated balance.
pub struct PopdexPaper {
    prices: PriceBook,
    book: Mutex<PaperBook>,
}

impl PopdexPaper {
    pub fn new(prices: PriceBook, balance_usd: f64) -> Self {
        Self { prices, book: Mutex::new(PaperBook { available: balance_usd, positions: HashMap::new() }) }
    }
}

#[async_trait]
impl Venue for PopdexPaper {
    fn label(&self) -> &'static str {
        "PopDEX paper"
    }

    async fn available_usd(&self) -> Result<f64, String> {
        Ok(self.book.lock().expect("paper lock").available)
    }

    async fn open(&self, m: &MarketInfo, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        let px = self.prices.quote(m.market.symbol(), now_ms())?.touch(side);
        let (qty, notional) = size(usd, px, m.lot);
        check_notional(notional, m, px)?;
        let mut b = self.book.lock().expect("paper lock");
        let available = b.available;
        let pos = b.positions.entry(m.market).or_default();
        let s = f64::from(side);
        let (mut released, mut pnl, mut new_margin) = (0.0, 0.0, 0.0);
        if pos.qty.abs() < m.lot / 2.0 || pos.qty.signum() == s {
            new_margin = notional / f64::from(leverage);
            if new_margin > available + 1e-9 {
                return Err(format!("${new_margin:.2} of margin is needed and ${available:.2} is available"));
            }
            let total = pos.qty.abs() + qty;
            pos.entry = (pos.qty.abs() * pos.entry + qty * px) / total;
            pos.qty += s * qty;
            pos.margin += new_margin;
        } else {
            // an opposite order reduces the position first, then opens the rest
            let closing = qty.min(pos.qty.abs());
            pnl = closing * (px - pos.entry) * pos.qty.signum();
            released = pos.margin * closing / pos.qty.abs();
            pos.margin -= released;
            pos.qty += s * closing;
            let rest = qty - closing;
            if rest > m.lot / 2.0 {
                new_margin = rest * px / f64::from(leverage);
                if new_margin > available + released + pnl + 1e-9 {
                    return Err("not enough available balance for the rest of the order".into());
                }
                *pos = PaperPos { qty: s * rest, entry: px, margin: new_margin };
            }
        }
        b.available += released + pnl - new_margin;
        Ok(Fill { qty: s * qty, px, tx: None, confirmed: true })
    }

    async fn close(&self, m: &MarketInfo) -> Result<Fill, String> {
        let mut b = self.book.lock().expect("paper lock");
        let pos = b.positions.get(&m.market).copied().unwrap_or_default();
        if pos.qty.abs() < m.lot / 2.0 {
            return Err(format!("there is no open {} position", m.market.name()));
        }
        let side: i8 = if pos.qty > 0.0 { -1 } else { 1 };
        let px = self.prices.quote(m.market.symbol(), now_ms())?.touch(side);
        b.available += pos.margin + pos.qty * (px - pos.entry);
        b.positions.remove(&m.market);
        Ok(Fill { qty: -pos.qty, px, tx: None, confirmed: true })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markets::Markets;

    fn markets() -> Markets {
        Markets::load(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/markets.toml")).unwrap()
    }

    #[tokio::test]
    async fn paper_opens_nets_and_closes_against_its_balance() {
        let prices = PriceBook::default();
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now_ms());
        let v = PopdexPaper::new(prices.clone(), 100.0);
        let btc = markets().get(Market::Btc).clone();
        let f = v.open(&btc, 1, 300.0, 5).await.unwrap();
        assert!((f.qty - 0.0049).abs() < 1e-12 && f.px == 60_010.0, "{f:?}");
        let avail = v.available_usd().await.unwrap();
        assert!((avail - (100.0 - 0.0049 * 60_010.0 / 5.0)).abs() < 1e-6, "{avail}");
        assert!(v.open(&btc, 1, 5.0, 1).await.unwrap_err().contains("the smallest BTC trade is $10"));
        prices.set("BTCUSDT", 61_000.0, 61_010.0, now_ms());
        let c = v.close(&btc).await.unwrap();
        assert!((c.qty + 0.0049).abs() < 1e-12 && c.px == 61_000.0);
        let after = v.available_usd().await.unwrap();
        assert!((after - (100.0 + 0.0049 * (61_000.0 - 60_010.0))).abs() < 1e-6, "{after}");
        assert!(v.close(&btc).await.unwrap_err().contains("no open BTC position"));
        assert!(v.open(&btc, -1, 10_000.0, 2).await.unwrap_err().contains("margin is needed"));
    }

    #[tokio::test]
    async fn a_stale_price_refuses_the_order() {
        let prices = PriceBook::default();
        prices.set("ETHUSDT", 3_000.0, 3_001.0, now_ms() - 60_000);
        let v = PopdexPaper::new(prices, 100.0);
        assert!(v.open(markets().get(Market::Eth), 1, 50.0, 1).await.unwrap_err().contains("stale"));
    }
}
