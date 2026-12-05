//! PopDEX execution, live, on RPC and REST only (no WebSocket): market orders signed by the
//! user's own trading agent, with PINS's Builder fee on each. Paper trading is `paper.rs`.
//!
//! Each trade reads only what it needs, inside PopDEX's 1,200 weight a minute per IP (shared
//! by REST and RPC):
//! - **open**: the account's leverage on the market (weight 1), read at the same time as the
//!   balance when the size needs that (`prepare`); `updateLeverage` only when it changes, sent
//!   right before the order without waiting for its receipt; the order sized by quantity at
//!   the polled price; the receipts, together; the order's details (weight 5) for the real
//!   fill price and size.
//! - **close**: the position (weight 5), a reduce-only order for exactly that size, the details.
//! - **balance** (weight 1): only when the post wrote no leverage (`available_usd`).
//!
//! Each open and close logs how long every one of these steps took (`stages.rs`). Every call
//! goes over one HTTP/2 client shared by all users and the ticker poll, so it stays warm.
//!
//! A mined transaction can still be a refused order: the Order precompile's event says
//! (`succeeded`, `code`), and that is what decides. The $15 minimum after lot rounding is
//! checked on the ticker the price book polls (`prices.rs`).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use alloy_primitives::{Address, B256};
use alloy_signer_local::PrivateKeySigner;
use async_trait::async_trait;
use bot_popdex::calls::{self, BuilderFee, Call};
use bot_popdex::order_params::stp;
use bot_popdex::receipts::{OrderEvent, leverage_outcome, order_events};
use bot_popdex::rest::{RestClient, SharedBudget};
use bot_popdex::rpc::{RpcClient, SendGate};
use bot_popdex::signer::{AgentSigner, GasParams, NonceClock};
use bot_popdex::ws::now_ms;
use bot_popdex::{Error as PdError, Network};
use serde_json::Value;
use std::sync::Arc;

use super::{Fill, Pnl, Spec, Specs, Venue, check_notional, size};
use crate::command::Exchange;
use crate::markets::{Market, MarketInfo, Markets};
use crate::prices::PriceBook;
use crate::stages::Stages;

/// PopDEX's gas settings for agent transactions (gas price 0, as its docs use).
const GAS: GasParams = GasParams { gas_price: 0, gas_limit: 50_000_000 };
/// A market order may fill up to 10% from the price PopDEX sees: the owner wants no tighter
/// protection than that (2026-12-05), and 10% is PopDEX's own band on every market
/// (`buyLimitPriceRatio` and `sellLimitPriceRatio` 0.1, testnet and mainnet).
const SLIPPAGE: &str = "0.1";

/// The self-trade byte on market orders (`BOT_POPDEX_STP`): `cancel_maker` (the default)
/// cancels the account's own resting order instead of trading with it; `none` leaves the
/// byte at 0. PopDEX's matching engine refused market orders with it set on testnet
/// ("[10402] Operation not supported"), which `none` tests.
fn stp_from_env() -> u8 {
    match std::env::var("BOT_POPDEX_STP").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "none" | "0" => stp::NONE,
        "" | "cancel_maker" => stp::CANCEL_MAKER,
        other => {
            tracing::warn!("BOT_POPDEX_STP={other} is not cancel_maker or none; using cancel_maker");
            stp::CANCEL_MAKER
        }
    }
}
const SEND_LOCKED: &str = "sending is locked on this server (BOT_ALLOW_SEND)";

// -- live ----------------------------------------------------------------------------------

pub struct PopdexLive {
    account: Address,
    fee: Option<BuilderFee>,
    signer: AgentSigner,
    rpc: RpcClient,
    rest: RestClient,
    markets: Arc<Markets>,
    prices: PriceBook,
    nonce: Mutex<NonceClock>,
    /// One order at a time for the account, so nonces, leverage and positions stay in step.
    ops: tokio::sync::Mutex<()>,
    /// The self-trade byte on market orders (`BOT_POPDEX_STP`).
    stp: u8,
    /// The leverage `prepare` read, for the `open` that follows: (symbol, leverage, when).
    prepared: Mutex<Option<(String, u32, Instant)>>,
}

/// How long a leverage read ahead by `prepare` stays good for `open`, which follows within
/// milliseconds (sizing is all that lies between). Short, so a value read for a trade that
/// stopped at sizing is not used by a later one. A user's posts never run at the same time,
/// so nothing of theirs changes it in between.
const PREPARED_FOR: Duration = Duration::from_secs(2);

/// What the receipt said about an order.
struct Sent {
    hash: String,
    /// The receipt arrived in time.
    confirmed: bool,
    /// The order's id, from its event.
    order_id: Option<u128>,
    /// When the bot had the receipt (ms since the epoch): the fill time when PopDEX's own is
    /// not to be had.
    seen_ms: i64,
}

/// What PopDEX says about a filled order (Get Order Details).
struct Filled {
    /// Signed: + bought, - sold.
    qty: f64,
    px: f64,
    /// PopDEX's time for the fill (`updatedAt`, ms).
    at_ms: Option<i64>,
    /// The trading fee and the Builder fee it took, in USDT.
    fee: f64,
    /// From PopDEX's details, not the estimate.
    exact: bool,
}

/// The position held in a market before a close (Get Position), for its PnL.
struct Held {
    /// Signed: + long, - short.
    qty: f64,
    avg_open: f64,
    /// The opening trading fees, the Builder fee included, as Get Position gives them: a
    /// fee paid is negative there (the order details give it as positive).
    open_fee: f64,
    leverage: f64,
    /// Get Position's initial margin, used only when the leverage is missing.
    margin: f64,
}

impl Held {
    /// What closing `filled` of it made, as PopDEX's own `netProfit` counts it: the price
    /// move, less the opening fees (in proportion) and the closing fees; and its return on
    /// the margin it opened with (PopDEX's `roi`: the opening value over the leverage).
    fn pnl(&self, filled: &Filled) -> Pnl {
        let closed = (-filled.qty).clamp(-self.qty.abs(), self.qty.abs());
        let share = if self.qty.abs() > 0.0 { closed.abs() / self.qty.abs() } else { 1.0 };
        let usd = (filled.px - self.avg_open) * closed + self.open_fee * share - filled.fee;
        let margin = if self.leverage > 0.0 { self.avg_open * closed.abs() / self.leverage } else { self.margin * share };
        Pnl { usd, roe_pct: (margin > 0.0).then(|| usd / margin * 100.0) }
    }
}

impl PopdexLive {
    /// One user's account, traded by their own agent `key` (approved for that account only).
    /// Sending also needs `BOT_ALLOW_SEND=<network>`; without it every order is refused
    /// by the PopDEX client's send gate.
    /// `budget` is PopDEX's request budget for this IP and `http` its HTTP client, both shared
    /// by every user's venue.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        network: Network,
        account: Address,
        key: PrivateKeySigner,
        markets: Arc<Markets>,
        prices: PriceBook,
        fee: Option<BuilderFee>,
        budget: SharedBudget,
        http: reqwest::Client,
    ) -> Result<Self, String> {
        let rest = RestClient::with_http(network.rest_url(), budget.clone(), http.clone());
        let rpc = RpcClient::with_http(network, budget, SendGate::from_env(network), http).map_err(|e| e.to_string())?;
        Ok(Self {
            account,
            fee,
            signer: AgentSigner::new(key, account, network),
            rpc,
            rest,
            markets,
            prices,
            nonce: Mutex::default(),
            ops: tokio::sync::Mutex::new(()),
            stp: stp_from_env(),
            prepared: Mutex::new(None),
        })
    }

    /// The position held in `symbol` (REST, weight 5).
    async fn position(&self, symbol: &str) -> Result<Held, String> {
        let positions = self.rest.positions(self.account).await.map_err(|e| e.to_string())?;
        Ok(held_in(&positions, symbol))
    }

    /// Signs and sends; the transaction's hash once PopDEX took it. `what` names the stage.
    async fn submit(&self, call: Call, what: &str, t: &mut Stages) -> Result<B256, String> {
        let nonce = self.nonce.lock().expect("nonce lock").next(now_ms() as u64).map_err(|e| e.to_string())?;
        let tx = self.signer.sign(&call, nonce, GAS).map_err(|e| e.to_string())?;
        let accepted = self.rpc.send_raw(&tx.raw).await;
        t.mark(format!("{what} sent"));
        match accepted {
            Ok(_) => Ok(tx.hash),
            Err(PdError::SendLocked) => Err(SEND_LOCKED.into()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Waits briefly for the receipt of `hash`: how many checks it took, and what it said.
    /// `outcome` reads the receipt's event: a mined transaction can still be refused (an
    /// order, a leverage change), which is an error with PopDEX's code.
    async fn confirm(&self, hash: B256, outcome: fn(&Value) -> Result<Option<u128>, String>) -> (u32, Result<Sent, String>) {
        // check often: the reply waits on this receipt
        for checks in 1..=100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Ok(Some(r)) = self.rpc.receipt(hash).await {
                if r["status"].as_str() != Some("0x1") {
                    let why = self.rpc.tx_failure(hash).await.ok().flatten().unwrap_or_else(|| "rejected".into());
                    return (checks, Err(format!("PopDEX rejected the transaction: {why}")));
                }
                let seen_ms = now_ms();
                return (checks, outcome(&r).map(|order_id| Sent { hash: format!("{hash}"), confirmed: true, order_id, seen_ms }));
            }
        }
        (100, Ok(Sent { hash: format!("{hash}"), confirmed: false, order_id: None, seen_ms: now_ms() }))
    }

    /// Submits and confirms one order.
    async fn send(&self, call: Call, what: &str, t: &mut Stages) -> Result<Sent, String> {
        let hash = self.submit(call, what, t).await?;
        let (checks, sent) = self.confirm(hash, order_outcome).await;
        t.mark(confirmed(what, checks, &sent));
        sent
    }

    /// The leverage the account has on `m` (REST, weight 1), or PopDEX's default for it.
    async fn leverage_on(&self, m: &MarketInfo) -> u32 {
        match self.rest.futures_leverage(self.account, &m.symbol).await {
            Ok(Some(l)) => l,
            Ok(None) => m.default_leverage,
            Err(e) => {
                tracing::warn!("could not read the leverage on {} ({e}); setting it", m.symbol);
                0
            }
        }
    }

    /// The leverage `prepare` read on `symbol`, if it is recent; used once.
    fn take_prepared(&self, symbol: &str) -> Option<u32> {
        match self.prepared.lock().expect("prepared lock").take() {
            Some((s, l, at)) if s == symbol && at.elapsed() < PREPARED_FOR => Some(l),
            _ => None,
        }
    }

    /// The real fill of `order_id` (REST, weight 5), read again briefly until PopDEX has it.
    /// None when it cannot be read: the reply then gives the estimate.
    async fn fill_of(&self, order_id: u128, side: i8, t: &mut Stages) -> Result<Option<Filled>, String> {
        t.note(format!("order {order_id}"));
        for attempt in 0..6 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let Ok(o) = self.rest.order(self.account, order_id).await else { continue };
            let status = o["status"].as_str().unwrap_or_default();
            let filled = num(&o["filledQty"]);
            if filled > 0.0 && status != "PartiallyFilled" {
                t.mark(format!("fill read ({} tries)", attempt + 1));
                return Ok(Some(filled_from(&o, side)));
            }
            if matches!(status, "Cancelled" | "Rejected" | "Expired") || status.ends_with("Canceled") {
                t.mark(format!("fill read ({} tries)", attempt + 1));
                return Err(not_filled(status, o["cancelReason"].as_str().unwrap_or_default(), side));
            }
        }
        t.mark("fill not read (6 tries)");
        Ok(None)
    }

    /// The fill of a sent order: PopDEX's details when it has them, else the estimate, timed
    /// when the bot had the receipt.
    async fn fill(&self, sent: &Sent, side: i8, estimate: (f64, f64), t: &mut Stages) -> Result<Filled, String> {
        let read = match sent.order_id {
            Some(id) => self.fill_of(id, side, t).await?,
            None => None,
        };
        Ok(match read {
            Some(f) => Filled { at_ms: f.at_ms.or(Some(sent.seen_ms)), ..f },
            None => Filled { qty: estimate.0, px: estimate.1, at_ms: sent.confirmed.then_some(sent.seen_ms), fee: 0.0, exact: false },
        })
    }

    /// The timing line for one open or close, with the fill or the error.
    fn log_stages(&self, what: &str, symbol: &str, outcome: &Result<Fill, String>, t: &Stages) {
        match outcome {
            Ok(f) => tracing::info!("PopDEX {what} {symbol}: {}; filled {} at {}", t.line(), f.qty, f.px),
            Err(e) => tracing::info!("PopDEX {what} {symbol} not done: {}; {e}", t.line()),
        }
    }

    pub fn account(&self) -> Address {
        self.account
    }

    fn client_id(&self) -> Result<B256, String> {
        calls::client_order_id(&format!("bot-{}", now_ms())).map_err(|e| e.to_string())
    }
}

/// Why an order did not fill, for the reply: PopDEX's own reason (`cancelReason`), in words.
/// Nothing filled, so no fee was taken.
fn not_filled(status: &str, reason: &str, side: i8) -> String {
    let band = SLIPPAGE.parse::<f64>().map_or_else(|_| SLIPPAGE.to_string(), |s| format!("{}%", s * 100.0));
    match reason {
        "InsufficientLiquidity" => {
            let (who, done) = if side > 0 { ("sellers", "bought") } else { ("buyers", "sold") };
            format!("PopDEX had no {who} within {band} of the price, so nothing was {done} and no fee was charged")
        }
        "" => format!("PopDEX cancelled the order ({status}); nothing was filled and no fee was charged"),
        r => format!("PopDEX cancelled the order ({r}); nothing was filled and no fee was charged"),
    }
}

/// A filled order's details from Get Order Details.
fn filled_from(o: &Value, side: i8) -> Filled {
    let trading: f64 = o["feeDetail"].as_array().into_iter().flatten().map(|f| num(&f["fee"])).sum();
    let at_ms = match &o["updatedAt"] {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    };
    Filled { qty: f64::from(side) * num(&o["filledQty"]), px: num(&o["avgDealPrice"]), at_ms, fee: trading + num(&o["builderFee"]), exact: true }
}

/// The position in `symbol` from Get Position's list (one row in one-way mode).
fn held_in(positions: &Value, symbol: &str) -> Held {
    let rows: Vec<&Value> = positions.as_array().into_iter().flatten().filter(|p| p["symbol"].as_str() == Some(symbol)).collect();
    let signed = |p: &Value| if p["positionSide"].as_str() == Some("Short") { -num(&p["holdQty"]) } else { num(&p["holdQty"]) };
    let qty: f64 = rows.iter().map(|p| signed(p)).sum();
    let size: f64 = rows.iter().map(|p| num(&p["holdQty"]).abs()).sum();
    let avg_open = if size > 0.0 { rows.iter().map(|p| num(&p["holdQty"]).abs() * num(&p["avgOpenPrice"])).sum::<f64>() / size } else { 0.0 };
    Held {
        qty,
        avg_open,
        open_fee: rows.iter().map(|p| num(&p["openFee"])).sum(),
        leverage: rows.first().map_or(0.0, |p| num(&p["symbolLeverage"])),
        margin: rows.iter().map(|p| num(&p["initialMargin"])).sum(),
    }
}

/// The stage name for a confirmation.
fn confirmed(what: &str, checks: u32, sent: &Result<Sent, String>) -> String {
    match sent {
        Ok(s) if !s.confirmed => format!("{what} not confirmed in time"),
        _ => format!("{what} confirmed ({checks} checks)"),
    }
}

/// Whether a leverage change's receipt says PopDEX took it.
fn leverage_change_outcome(receipt: &Value) -> Result<Option<u128>, String> {
    match leverage_outcome(receipt) {
        Some(l) if !l.succeeded => Err(format!("PopDEX refused the leverage change (code {})", l.code)),
        _ => Ok(None),
    }
}

/// The order a receipt carries: its id, or why PopDEX refused it.
fn order_outcome(receipt: &Value) -> Result<Option<u128>, String> {
    match order_events(receipt).into_iter().next() {
        Some(OrderEvent::Created { succeeded: false, code, .. }) => Err(format!("PopDEX refused the order (code {code})")),
        Some(OrderEvent::Created { order_id, .. }) => Ok(Some(order_id)),
        _ => Ok(None),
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
        let b = self.rest.usdt_balance(self.account).await.map_err(|e| e.to_string())?;
        Ok(num(&b["available"]))
    }

    async fn prepare(&self, market: &Market) {
        let Ok(m) = self.markets.get(market) else { return };
        let leverage = self.leverage_on(&m).await;
        *self.prepared.lock().expect("prepared lock") = Some((m.symbol.clone(), leverage, Instant::now()));
    }

    async fn open(&self, market: &Market, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        let mut t = Stages::start();
        let outcome = self.open_timed(market, side, usd, leverage, &mut t).await;
        self.log_stages("open", market.name(), &outcome, &t);
        outcome
    }

    async fn close(&self, market: &Market) -> Result<Fill, String> {
        let mut t = Stages::start();
        let outcome = self.close_timed(market, &mut t).await;
        self.log_stages("close", market.name(), &outcome, &t);
        outcome
    }
}

impl PopdexLive {
    async fn open_timed(&self, market: &Market, side: i8, usd: f64, leverage: u32, t: &mut Stages) -> Result<Fill, String> {
        let m = self.markets.get(market)?;
        let spec = self.markets.spec(market)?;
        // the minimum after lot rounding, on the polled ticker; without one, on the amount
        let px = match self.prices.quote(&m.symbol, now_ms()) {
            Ok(q) => {
                let px = q.touch(side);
                check_notional(size(usd, px, m.lot).1, &spec, px, market.name())?;
                px
            }
            Err(_) if usd + 1e-9 < spec.min_notional => return Err(format!("the smallest {} trade is ${:.2}", market.name(), spec.min_notional)),
            Err(_) => 0.0,
        };
        let _one_at_a_time = self.ops.lock().await;
        t.mark("turn");
        let mut used = None;
        let current = match self.take_prepared(&m.symbol) {
            Some(l) => l,
            None => {
                let l = self.leverage_on(&m).await;
                t.mark("leverage read");
                l
            }
        };
        // A quantity-sized market order at the polled price, floored to the lot: PopDEX's
        // matching engine refused a USD-sized one on futures (testnet, 2026-12-04: "[10402]
        // Operation not supported", with qty=0), though the precompile accepted it. Checked
        // before anything is sent, so a trade that cannot go leaves the leverage alone.
        if px <= 0.0 {
            return Err(format!("no price for {} yet; try again in a moment", market.name()));
        }
        let qty = size(usd, px, m.lot).0;
        let call = calls::market_order(self.account, &m.market_ref(), self.client_id()?, side, qty, SLIPPAGE, self.fee, self.stp).map_err(|e| e.to_string())?;
        // A leverage change goes first and the order right behind it, without waiting for the
        // change's receipt: PopDEX takes an account's transactions in the order they arrive
        // (time-based nonces, each above the last), and the two receipts are awaited together.
        let mut leverage_tx = None;
        if current != leverage {
            t.note(format!("leverage {current}x to {leverage}x"));
            let lev = u8::try_from(leverage).map_err(|_| "leverage too high".to_string())?;
            match self.submit(calls::update_leverage(self.account, m.symbol_id, lev), "leverage", t).await {
                Ok(hash) => leverage_tx = Some(hash),
                Err(e) if e == SEND_LOCKED => return Err(e),
                // not sent: the order goes at the leverage the account has
                Err(e) if current > leverage => {
                    tracing::info!("{}: kept {current}x instead of {leverage}x ({e})", m.symbol);
                    used = Some(current);
                }
                Err(e) => return Err(e),
            }
        }
        let order_tx = self.submit(call, "order", t).await?;
        let sent = match leverage_tx {
            None => {
                let (checks, sent) = self.confirm(order_tx, order_outcome).await;
                t.mark(confirmed("order", checks, &sent));
                sent
            }
            Some(lev_tx) => {
                let ((lev_checks, lev_sent), (checks, sent)) =
                    tokio::join!(self.confirm(lev_tx, leverage_change_outcome), self.confirm(order_tx, order_outcome));
                t.mark(format!("{} and {}", confirmed("leverage", lev_checks, &lev_sent), confirmed("order", checks, &sent)));
                match lev_sent {
                    Ok(s) if s.confirmed => {}
                    Ok(_) => tracing::warn!("{}: the change to {leverage}x was not confirmed in time; the order may have used {current}x", m.symbol),
                    // PopDEX does not lower leverage under an open position, and a refused
                    // change leaves the order at the leverage the account has: say which
                    Err(e) => {
                        let now = self.leverage_on(&m).await;
                        t.mark("leverage read again");
                        tracing::info!("{}: kept {now}x instead of {leverage}x ({e})", m.symbol);
                        used = Some(now).filter(|l| *l != 0 && *l != leverage);
                    }
                }
                sent
            }
        };
        let sent = sent?;
        let estimate = if px > 0.0 { f64::from(side) * size(usd, px, m.lot).0 } else { 0.0 };
        let f = self.fill(&sent, side, (estimate, px), t).await?;
        Ok(Fill { qty: f.qty, px: f.px, tx: Some(sent.hash), confirmed: sent.confirmed, leverage: used, filled_at_ms: f.at_ms, pnl: None })
    }

    async fn close_timed(&self, market: &Market, t: &mut Stages) -> Result<Fill, String> {
        let m = self.markets.get(market)?;
        let _one_at_a_time = self.ops.lock().await;
        t.mark("turn");
        let held = self.position(&m.symbol).await;
        t.mark("position read");
        let held = held?;
        if held.qty.abs() < m.lot / 2.0 {
            return Err(format!("there is no open {} position", market.name()));
        }
        let side: i8 = if held.qty > 0.0 { -1 } else { 1 };
        let px = self.prices.quote(&m.symbol, now_ms()).map(|q| q.touch(side)).unwrap_or(0.0);
        let call = calls::reduce_only_market(self.account, &m.market_ref(), self.client_id()?, side, held.qty.abs(), SLIPPAGE, self.fee, self.stp)
            .map_err(|e| e.to_string())?;
        let sent = self.send(call, "order", t).await?;
        let f = self.fill(&sent, side, (-held.qty, px), t).await?;
        // a PnL only from PopDEX's own fill: an estimate's price would make one up
        let pnl = f.exact.then(|| held.pnl(&f));
        Ok(Fill { qty: f.qty, px: f.px, tx: Some(sent.hash), confirmed: sent.confirmed, leverage: None, filled_at_ms: f.at_ms, pnl })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_fill_and_a_position_read_from_popdex() {
        let o = json!({"status": "Filled", "filledQty": "0.644", "avgDealPrice": "1552.9", "updatedAt": "1796405588965",
            "feeDetail": [{"feeToken": "USDT", "fee": "0.4"}], "builderFee": "1.0"});
        let f = filled_from(&o, -1);
        assert_eq!((f.qty, f.px, f.at_ms, f.exact), (-0.644, 1552.9, Some(1_796_405_588_965), true));
        assert!((f.fee - 1.4).abs() < 1e-9, "trading fee and Builder fee: {}", f.fee);
        let positions = json!([
            {"symbol": "ETHUSDT", "positionSide": "Long", "holdQty": "0.644", "avgOpenPrice": "1552.1", "openFee": "-1.4", "symbolLeverage": "20", "initialMargin": "50"},
            {"symbol": "BTCUSDT", "positionSide": "Short", "holdQty": "0.01", "avgOpenPrice": "50000", "openFee": "-0.5", "symbolLeverage": "1", "initialMargin": "500"}
        ]);
        let eth = held_in(&positions, "ETHUSDT");
        assert_eq!((eth.qty, eth.avg_open, eth.open_fee, eth.leverage, eth.margin), (0.644, 1552.1, -1.4, 20.0, 50.0));
        assert_eq!(held_in(&positions, "BTCUSDT").qty, -0.01, "a short is negative");
        assert_eq!(held_in(&positions, "SOLUSDT").qty, 0.0);
    }

    #[test]
    fn a_close_reports_its_pnl_as_popdex_counts_it() {
        // testnet, 2026-12-04: l5b2k then cb; PopDEX's history gives realizedPnl -7.38,
        // openFee -2.637641, closeFee -2.6279, netProfit -12.645541, roi -0.031642
        let held = Held { qty: 0.0414, avg_open: 48_266.0, open_fee: -2.637641, leverage: 5.0, margin: 398.4 };
        let sold = Filled { qty: -0.0414, px: 48_087.739_130_434_784, at_ms: None, fee: 2.6279, exact: true };
        let p = held.pnl(&sold);
        assert!((p.usd - -12.645541).abs() < 1e-6, "{p:?}");
        assert!((p.roe_pct.unwrap() - -3.1642).abs() < 1e-3, "{p:?}");
        let short = Held { qty: -0.01, avg_open: 50_000.0, open_fee: -0.5, leverage: 1.0, margin: 500.0 };
        let bought = Filled { qty: 0.01, px: 50_500.0, at_ms: None, fee: 0.5, exact: true };
        assert!((short.pnl(&bought).usd - -6.0).abs() < 1e-9, "a short loses when the price rises, and both fees count");
    }

    #[test]
    fn a_cancelled_order_says_popdex_s_reason() {
        assert_eq!(
            not_filled("Cancelled", "InsufficientLiquidity", 1),
            "PopDEX had no sellers within 10% of the price, so nothing was bought and no fee was charged"
        );
        assert!(not_filled("Cancelled", "InsufficientLiquidity", -1).contains("no buyers within 10% of the price, so nothing was sold"));
        assert_eq!(not_filled("Cancelled", "SelfTrade", 1), "PopDEX cancelled the order (SelfTrade); nothing was filled and no fee was charged");
        assert!(not_filled("Expired", "", 1).starts_with("PopDEX cancelled the order (Expired)"));
    }

    #[test]
    fn confirmations_are_named_for_the_log() {
        let ok = |confirmed| Ok(Sent { hash: "0x1".into(), confirmed, order_id: None, seen_ms: 0 });
        assert_eq!(confirmed("order", 2, &ok(true)), "order confirmed (2 checks)");
        assert_eq!(confirmed("leverage", 100, &ok(false)), "leverage not confirmed in time");
        assert_eq!(confirmed("order", 1, &Err("refused".into())), "order confirmed (1 checks)", "a receipt arrived, saying no");
    }

    #[test]
    fn a_leverage_receipt_without_its_event_counts_as_taken() {
        assert_eq!(leverage_change_outcome(&json!({"status": "0x1", "logs": []})), Ok(None));
    }

    #[test]
    fn a_mined_transaction_can_still_be_a_refused_order() {
        assert_eq!(order_outcome(&json!({"status": "0x1", "logs": []})), Ok(None), "no order event: nothing to read");
        assert_eq!(order_outcome(&json!({"status": "0x1"})), Ok(None));
    }
}
