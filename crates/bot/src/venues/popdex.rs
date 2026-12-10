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
//! checked on the ticker the price book keeps (`prices.rs`, pushed, else read), or on that one
//! ticker read at once when the book has no current price for the market.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use alloy_primitives::{Address, B256};
use alloy_signer_local::PrivateKeySigner;
use async_trait::async_trait;
use bot_popdex::calls::{self, BuilderFee, Call, NewQuote};
use bot_popdex::order_params::stp;
use bot_popdex::receipts::{OrderEvent, leverage_outcome, order_events};
use bot_popdex::rest::{RestClient, SharedBudget, Ticker};
use bot_popdex::rpc::{RpcClient, SendGate};
use bot_popdex::signer::{AgentSigner, GasParams, NonceClock};
use bot_popdex::ws::now_ms;
use bot_popdex::{Error as PdError, Network};
use serde_json::Value;
use std::sync::Arc;

use super::{BUDGET_BUSY, Entry, Fill, LimitState, MakerOrder, OrderState, Placed, Pnl, Reduced, Resting, Spec, Specs, Venue, check_notional, size};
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
/// How far a limit may sit on the wrong side of the price: PopDEX refuses a buy limit more
/// than this above it, and a sell limit more than this below it (`buyLimitPriceRatio` and
/// `sellLimitPriceRatio`, 0.1 on every market).
const LIMIT_BAND: f64 = 0.1;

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
    /// The Builder fee on market making orders (`BOT_MAKER_BUILDER_FEE`).
    maker_fee: Option<BuilderFee>,
    /// Numbers market making's client order ids (`mm-<n>`), unique on this account.
    next_quote: AtomicU64,
    /// The account's open orders as last read, and when: one read serves all of its market
    /// making legs for [`OPEN_SHARED_MS`]; dropped whenever a quote is placed or cancelled.
    open_shared: Mutex<Option<(i64, Value)>>,
    /// Moves made so far: a read that a move overtook is not kept for the others.
    moves: AtomicU64,
}

/// How long one read of an account's open orders serves its other market making legs.
const OPEN_SHARED_MS: i64 = 1_500;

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
    fn entry(&self) -> Entry {
        Entry { qty: self.qty, avg_open: self.avg_open, open_fee: self.open_fee, leverage: self.leverage, margin: self.margin }
    }

    fn from_entry(e: &Entry) -> Self {
        Self { qty: e.qty, avg_open: e.avg_open, open_fee: e.open_fee, leverage: e.leverage, margin: e.margin }
    }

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
            maker_fee: fee,
            next_quote: AtomicU64::new(now_ms() as u64),
            open_shared: Mutex::new(None),
            moves: AtomicU64::new(0),
        })
    }

    /// The Builder fee on market making orders (0.002% by default, not the trades' fee).
    pub fn with_maker_fee(mut self, fee: Option<BuilderFee>) -> Self {
        self.maker_fee = fee;
        self
    }

    /// Waits for the receipt of `hash` as `confirm` does, and gives it whole: None when it did
    /// not arrive in time; an error when the transaction failed.
    async fn receipt_of(&self, hash: B256) -> Result<Option<Value>, String> {
        for _ in 0..100 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if let Ok(Some(r)) = self.rpc.receipt(hash).await {
                if r["status"].as_str() != Some("0x1") {
                    let why = self.rpc.tx_failure(hash).await.ok().flatten().unwrap_or_else(|| "rejected".into());
                    return Err(format!("PopDEX rejected the transaction: {why}"));
                }
                return Ok(Some(r));
            }
        }
        Ok(None)
    }

    /// The account's open orders (weight 5, a background read), read once for all of its
    /// market making legs: a read younger than [`OPEN_SHARED_MS`] serves the next leg that asks.
    async fn open_orders_shared(&self) -> Result<Value, String> {
        let asked = now_ms();
        if let Some((at, open)) = self.open_shared.lock().expect("open orders lock").as_ref()
            && asked - at <= OPEN_SHARED_MS
        {
            return Ok(open.clone());
        }
        let before = self.moves.load(Ordering::SeqCst);
        let open = self.rest.open_orders_quiet(self.account).await.map_err(|e| e.to_string())?;
        // kept for the others only when no move came while it was read
        if self.moves.load(Ordering::SeqCst) == before {
            *self.open_shared.lock().expect("open orders lock") = Some((asked, open.clone()));
        }
        Ok(open)
    }

    /// Takes back a quote whose id is not known (its receipt was late): cancelled by the client
    /// id we gave it, so none is left on the book unfollowed.
    async fn withdraw(&self, symbol_id: u16, quote: &NewQuote, t: &mut Stages) {
        if let Err(e) = self.submit(calls::cancel_order(self.account, 0, quote.client_id), "withdraw", t).await {
            tracing::error!("PopDEX: could not withdraw a quote of {} on symbol {symbol_id} whose id is unknown: {e}", self.account);
        }
    }

    /// The position held in `symbol` (REST, weight 5).
    async fn position(&self, symbol: &str) -> Result<Held, String> {
        let positions = self.rest.positions(self.account).await.map_err(|e| e.to_string())?;
        Ok(held_in(&positions, symbol))
    }

    /// The touch of `m` for an order on `side`: the price book's when it is current, else that
    /// one ticker read now, so a trade is never refused only because the prices kept in the
    /// background missed its market.
    async fn touch_now(&self, m: &MarketInfo, side: i8) -> Option<f64> {
        touch_or_read(&self.prices, &m.symbol, side, || async {
            let read = self.rest.ticker(&m.symbol).await.map_err(|e| e.to_string());
            if let Err(e) = &read {
                tracing::info!("PopDEX ticker of {} not read now ({e})", m.symbol);
            }
            read.ok().flatten()
        })
        .await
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
            if stage_of(status) == Stage::Ended {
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

/// The touch of `symbol` for `side` from `prices` when it is current; else `read` (one ticker
/// read now), put in the book and used, when it gives a two-sided book.
async fn touch_or_read<F, Fut>(prices: &PriceBook, symbol: &str, side: i8, read: F) -> Option<f64>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Option<Ticker>>,
{
    if let Ok(q) = prices.quote(symbol, now_ms()) {
        return Some(q.touch(side));
    }
    let t = read().await?;
    prices.set_tickers(std::slice::from_ref(&t), now_ms());
    prices.quote(symbol, now_ms()).ok().map(|q| q.touch(side))
}

/// A market order always fills (or fails); `Resting` here would be a bug.
fn filled_now(p: Placed) -> Result<Fill, String> {
    match p {
        Placed::Filled(f) => Ok(f),
        Placed::Resting(_) => Err("a market order was left resting".into()),
    }
}

/// `price` on the market's tick, up or down.
fn on_tick(price: f64, tick: f64, up: bool) -> f64 {
    if tick <= 0.0 {
        return price;
    }
    let n = price / tick;
    let n = if up { (n - 1e-9).ceil() } else { (n + 1e-9).floor() };
    ((n * tick) * 1e10).round() / 1e10
}

/// A limit on the wrong side of the price by more than PopDEX's band is refused here, with
/// the reason, rather than by PopDEX.
fn within_band(price: f64, touch: f64, side: i8, name: &str) -> Result<(), String> {
    let pct = LIMIT_BAND * 100.0;
    if side > 0 && price > touch * (1.0 + LIMIT_BAND) {
        return Err(format!("a buy limit on {name} can be at most {pct}% above the price, {touch}"));
    }
    if side < 0 && price < touch * (1.0 - LIMIT_BAND) {
        return Err(format!("a sell limit on {name} can be at most {pct}% below the price, {touch}"));
    }
    Ok(())
}

/// An order id as PopDEX writes it (a string or a number).
fn id_of(v: &Value) -> Option<u128> {
    match v {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_u64().map(u128::from),
        _ => None,
    }
}

/// Where a resting order stands, from its row in the order history.
fn state_from(o: &Value, r: &Resting) -> LimitState {
    let side: i8 = if r.qty > 0.0 { 1 } else { -1 };
    let status = o["status"].as_str().unwrap_or_default();
    let fill = |f: Filled| {
        let pnl = r.entry.as_ref().filter(|_| r.closing).map(|e| Held::from_entry(e).pnl(&f));
        Fill { qty: f.qty, px: f.px, tx: None, confirmed: true, leverage: None, filled_at_ms: f.at_ms, pnl }
    };
    match stage_of(status) {
        Stage::Filled => LimitState::Filled(fill(filled_from(o, side))),
        Stage::Ended => {
            let reason = o["cancelReason"].as_str().filter(|s| !s.is_empty()).unwrap_or(status).to_string();
            let partial = (num(&o["filledQty"]) > 0.0).then(|| fill(filled_from(o, side)));
            LimitState::Cancelled { reason, filled: partial }
        }
        Stage::Live => LimitState::Open,
    }
}

/// Where an order is in its life, from PopDEX's `orderStatus`: `WaitToSend`, `PendingNew`,
/// `PendingCancel`, `NewAccept` and `PartiallyFilled` are live; `FullyFilled` is filled;
/// `Cancelled`, `PartiallyFilledCancelled` (and `Rejected`, which its cancel reasons name)
/// have ended. A filled order is `FullyFilled`, never `Filled` (testnet, 2026-12-05).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Live,
    Filled,
    Ended,
}

fn stage_of(status: &str) -> Stage {
    match status {
        "FullyFilled" | "Filled" => Stage::Filled,
        "Cancelled" | "PartiallyFilledCancelled" | "Rejected" | "Expired" => Stage::Ended,
        s if s.ends_with("Cancelled") || s.ends_with("Canceled") => Stage::Ended,
        _ => Stage::Live,
    }
}

/// Whether a cancel-all's receipt says PopDEX took it.
fn cancel_outcome(receipt: &Value) -> Result<Option<u128>, String> {
    match order_events(receipt).into_iter().find(|e| matches!(e, OrderEvent::AllCancelled { .. })) {
        Some(OrderEvent::AllCancelled { succeeded: false, code, .. }) => Err(format!("PopDEX refused the cancel (code {code})")),
        _ => Ok(None),
    }
}

/// The timing line for a limit order, with where it ended up.
fn log_placed(what: &str, symbol: &str, outcome: &Result<Placed, String>, t: &Stages) {
    match outcome {
        Ok(Placed::Resting(r)) => tracing::info!("PopDEX {what} {symbol}: {}; resting: order {} for {} at {}", t.line(), r.order_id, r.qty, r.price),
        Ok(Placed::Filled(f)) => tracing::info!("PopDEX {what} {symbol}: {}; filled at once: {} at {}", t.line(), f.qty, f.px),
        Err(e) => tracing::info!("PopDEX {what} {symbol} not done: {}; {e}", t.line()),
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

/// The fees an order took, from its details or its history row: the trading fees and the
/// Builder fee, positive there.
fn fee_of(o: &Value) -> f64 {
    o["feeDetail"].as_array().into_iter().flatten().map(|f| num(&f["fee"])).sum::<f64>() + num(&o["builderFee"])
}

/// The order id a quote's receipt gives, or why PopDEX did not take it.
fn quote_id(receipt: &Value) -> Result<u128, String> {
    match order_events(receipt).into_iter().find(|e| matches!(e, OrderEvent::Created { .. })) {
        Some(OrderEvent::Created { succeeded: true, order_id, .. }) if order_id != 0 => Ok(order_id),
        Some(OrderEvent::Created { code, .. }) => Err(format!("PopDEX refused the quote (code {code})")),
        _ => Err("the receipt did not list the quote".into()),
    }
}

/// A filled order's details from Get Order Details.
fn filled_from(o: &Value, side: i8) -> Filled {
    let at_ms = match &o["updatedAt"] {
        Value::String(s) => s.parse().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    };
    Filled { qty: f64::from(side) * num(&o["filledQty"]), px: num(&o["avgDealPrice"]), at_ms, fee: fee_of(o), exact: true }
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

    fn account_address(&self) -> Option<String> {
        Some(format!("{:#x}", self.account))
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
        let outcome = self.open_timed(market, side, usd, leverage, None, &mut t).await.and_then(filled_now);
        self.log_stages("open", market.name(), &outcome, &t);
        outcome
    }

    async fn close(&self, market: &Market) -> Result<Fill, String> {
        let mut t = Stages::start();
        let outcome = self.close_timed(market, None, &mut t).await.and_then(filled_now);
        self.log_stages("close", market.name(), &outcome, &t);
        outcome
    }

    fn price(&self, market: &Market) -> Option<(f64, f64)> {
        let m = self.markets.get(market).ok()?;
        self.prices.quote(&m.symbol, now_ms()).ok().map(|q| (q.bid, q.ask))
    }

    async fn open_limit(&self, market: &Market, side: i8, usd: f64, leverage: u32, price: f64) -> Result<Placed, String> {
        let mut t = Stages::start();
        let outcome = self.open_timed(market, side, usd, leverage, Some(price), &mut t).await;
        log_placed("limit open", market.name(), &outcome, &t);
        outcome
    }

    async fn close_limit(&self, market: &Market, price: f64) -> Result<Placed, String> {
        let mut t = Stages::start();
        let outcome = self.close_timed(market, Some(price), &mut t).await;
        log_placed("limit close", market.name(), &outcome, &t);
        outcome
    }

    async fn cancel_all(&self, market: &Market) -> Result<(), String> {
        let m = self.markets.get(market)?;
        let mut t = Stages::start();
        let _one_at_a_time = self.ops.lock().await;
        t.mark("turn");
        let hash = self.submit(calls::cancel_all(self.account, m.symbol_id), "cancel", &mut t).await?;
        let (checks, sent) = self.confirm(hash, cancel_outcome).await;
        t.mark(confirmed("cancel", checks, &sent));
        tracing::info!("PopDEX cancel {}: {}", market.name(), t.line());
        sent.map(|_| ())
    }

    async fn open_order_ids(&self) -> Result<Vec<u128>, String> {
        let v = self.rest.open_orders_quiet(self.account).await.map_err(|e| e.to_string())?;
        Ok(v.as_array().into_iter().flatten().filter_map(|o| id_of(&o["orderId"])).collect())
    }

    async fn limit_outcome(&self, market: &Market, r: &Resting) -> Result<LimitState, String> {
        let m = self.markets.get(market)?;
        let v = self.rest.order_history_quiet(self.account, &m.symbol).await.map_err(|e| e.to_string())?;
        let found = v.as_array().into_iter().flatten().find(|o| id_of(&o["orderId"]) == Some(r.order_id));
        found.map(|o| state_from(o, r)).ok_or_else(|| "not in PopDEX's order history yet".into())
    }

    /// Each cancel and each quote is a transaction of its own, sent back to back (time-based
    /// nonces keep their order), then their receipts read: PopDEX's RPC refuses batched orders
    /// ("-32007 Method temporarily disabled", testnet, 2026-12-05).
    async fn maker_orders(&self, market: &Market, cancel: &[u128], place: &[MakerOrder]) -> Result<Vec<Option<u128>>, String> {
        if cancel.is_empty() && place.is_empty() {
            return Ok(Vec::new());
        }
        let m = self.markets.get(market)?;
        // quotes give way to trades; a cancel alone never waits for the budget
        if !place.is_empty() && !self.budget_free() {
            return Err(BUDGET_BUSY.into());
        }
        // on the tick and never through it (a buy rounds down, a sell up), on the lot
        let quotes = place
            .iter()
            .map(|o| {
                let n = self.next_quote.fetch_add(1, Ordering::Relaxed);
                let client_id = calls::client_order_id(&format!("mm-{n}")).map_err(|e| e.to_string())?;
                Ok(NewQuote { client_id, side: o.side, px: on_tick(o.price, m.tick, o.side < 0), sz: size(o.qty * o.price, o.price, m.lot).0 })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut t = Stages::start();
        let one_at_a_time = self.ops.lock().await;
        t.mark("turn");
        // what it reads next is after this move
        self.moves.fetch_add(1, Ordering::SeqCst);
        *self.open_shared.lock().expect("open orders lock") = None;
        // the cancels first; a cancel that cannot be sent stops the quotes, so no quote is
        // ever placed beside one that should have gone
        let mut cancels = Vec::new();
        for &id in cancel {
            cancels.push((id, self.submit(calls::cancel_order(self.account, id, B256::ZERO), "cancel", &mut t).await?));
        }
        let mut sent = Vec::new();
        let mut first_error = None;
        for q in &quotes {
            let call = calls::post_only_order(self.account, &m.market_ref(), q.client_id, q.side, q.sz, q.px, self.maker_fee).map_err(|e| e.to_string())?;
            match self.submit(call, "quote", &mut t).await {
                Ok(hash) => sent.push(Some(hash)),
                Err(e) => {
                    first_error.get_or_insert(e);
                    sent.push(None);
                }
            }
        }
        // sent: the account's other markets may send now, while these receipts are awaited (the
        // nonce has its own lock)
        drop(one_at_a_time);
        // a move (cancels beside new quotes) does not wait for its cancels' receipts, which only
        // said what the order's state says anyway (pushed, or read) and cost two weight a poll;
        // cancels alone (a stop, a close, a pause) wait, so nothing fills behind what follows
        if quotes.is_empty() {
            for (id, hash) in cancels {
                // an order that filled meanwhile cannot be cancelled: its state says what happened
                if let Err(e) = self.receipt_of(hash).await {
                    tracing::info!("PopDEX market making cancel of {id} on {}: {e}", m.symbol);
                }
            }
        }
        let mut ids = Vec::new();
        for (q, hash) in quotes.iter().zip(sent) {
            let id = match hash {
                None => None,
                Some(hash) => match self.receipt_of(hash).await {
                    Ok(Some(receipt)) => match quote_id(&receipt) {
                        Ok(id) => Some(id),
                        Err(e) => {
                            first_error.get_or_insert(e);
                            None
                        }
                    },
                    // not confirmed in time: taken back by its client id, so none rests unfollowed
                    Ok(None) => {
                        self.withdraw(m.symbol_id, q, &mut t).await;
                        first_error.get_or_insert("PopDEX did not confirm the quote in time".into());
                        None
                    }
                    Err(e) => {
                        first_error.get_or_insert(e);
                        None
                    }
                },
            };
            ids.push(id);
        }
        t.mark("receipts");
        tracing::debug!("PopDEX market making {}: {}; {} cancelled, {} placed", m.symbol, t.line(), cancel.len(), ids.iter().flatten().count());
        match first_error {
            // none of the quotes went: say why
            Some(e) if !quotes.is_empty() && ids.iter().all(Option::is_none) => Err(e),
            Some(e) => {
                tracing::info!("PopDEX market making on {}: a quote did not go: {e}", m.symbol);
                Ok(ids)
            }
            None => Ok(ids),
        }
    }

    /// The open orders (weight 5), then the history (weight 20) for those that left it; both
    /// background reads.
    async fn order_states(&self, market: &Market, ids: &[u128]) -> Result<Vec<OrderState>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let m = self.markets.get(market)?;
        let open = self.open_orders_shared().await?;
        let rows: Vec<&Value> = open.as_array().into_iter().flatten().collect();
        let mut out = Vec::new();
        let mut gone = Vec::new();
        for &id in ids {
            match rows.iter().find(|o| id_of(&o["orderId"]) == Some(id)) {
                Some(o) => out.push(OrderState { id, filled: num(&o["filledQty"]), live: true, fee: None }),
                None => gone.push(id),
            }
        }
        if !gone.is_empty() {
            let history = self.rest.order_history_quiet(self.account, &m.symbol).await.map_err(|e| e.to_string())?;
            for id in gone {
                if let Some(o) = history.as_array().into_iter().flatten().find(|o| id_of(&o["orderId"]) == Some(id)) {
                    let live = stage_of(o["status"].as_str().unwrap_or_default()) == Stage::Live;
                    out.push(OrderState { id, filled: num(&o["filledQty"]), live, fee: (!live).then(|| fee_of(o)) });
                }
            }
        }
        Ok(out)
    }

    /// The open orders (weight 5), a read that waits out a throttle like a trade's.
    async fn others_open(&self, market: &Market, own: &[u128]) -> Result<bool, String> {
        let m = self.markets.get(market)?;
        let open = self.rest.open_orders(self.account).await.map_err(|e| e.to_string())?;
        Ok(open
            .as_array()
            .into_iter()
            .flatten()
            .any(|o| o["symbol"].as_str() == Some(m.symbol.as_str()) && id_of(&o["orderId"]).is_some_and(|id| !own.contains(&id))))
    }

    async fn position_qty(&self, market: &Market) -> Result<f64, String> {
        let m = self.markets.get(market)?;
        Ok(self.position(&m.symbol).await?.qty)
    }

    fn budget_free(&self) -> bool {
        self.rest.budget.lock().expect("budget lock").allow(true, Instant::now()).is_ok()
    }

    async fn set_leverage(&self, market: &Market, leverage: u32) -> Result<u32, String> {
        let m = self.markets.get(market)?;
        if leverage > m.max_leverage {
            return Err(format!("{} takes at most {}x", market.name(), m.max_leverage));
        }
        let mut t = Stages::start();
        let _one_at_a_time = self.ops.lock().await;
        let current = self.leverage_on(&m).await;
        if current == leverage {
            return Ok(leverage);
        }
        let lev = u8::try_from(leverage).map_err(|_| "leverage too high".to_string())?;
        let hash = self.submit(calls::update_leverage(self.account, m.symbol_id, lev), "leverage", &mut t).await?;
        let (checks, sent) = self.confirm(hash, leverage_change_outcome).await;
        t.mark(confirmed("leverage", checks, &sent));
        tracing::info!("PopDEX leverage {} for market making: {}", m.symbol, t.line());
        match sent {
            Ok(_) => Ok(leverage),
            // PopDEX does not lower leverage under an open position: what it kept
            Err(e) => match self.leverage_on(&m).await {
                0 => Err(e),
                kept => Ok(kept),
            },
        }
    }

    async fn reduce_by(&self, market: &Market, qty: f64) -> Result<Reduced, String> {
        let m = self.markets.get(market)?;
        let side: i8 = if qty > 0.0 { 1 } else { -1 };
        let q = size(qty.abs(), 1.0, m.lot).0;
        if q <= 0.0 {
            return Err(format!("{} {} is less than one lot", qty.abs(), market.name()));
        }
        let px = self.prices.quote(&m.symbol, now_ms()).map(|p| p.touch(side)).unwrap_or(0.0);
        let mut t = Stages::start();
        let _one_at_a_time = self.ops.lock().await;
        t.mark("turn");
        let call = calls::reduce_only_market(self.account, &m.market_ref(), self.client_id()?, side, q, SLIPPAGE, self.maker_fee, self.stp)
            .map_err(|e| e.to_string())?;
        let sent = self.send(call, "close", &mut t).await?;
        let f = self.fill(&sent, side, (f64::from(side) * q, px), &mut t).await?;
        tracing::info!("PopDEX market making close {}: {}; {} at {}", m.symbol, t.line(), f.qty, f.px);
        Ok(Reduced { qty: f.qty, px: f.px, fee: f.fee })
    }
}

impl PopdexLive {
    /// An open: a market order, or with `limit` a limit order at that price (filled at once
    /// when it crosses the price, else resting).
    async fn open_timed(&self, market: &Market, side: i8, usd: f64, leverage: u32, limit: Option<f64>, t: &mut Stages) -> Result<Placed, String> {
        let m = self.markets.get(market)?;
        let spec = self.markets.spec(market)?;
        let touch = self.touch_now(&m, side).await;
        // a limit on the market's tick: a buy rounds down, a sell up (never a worse price)
        let limit = limit.map(|p| on_tick(p, m.tick, side < 0));
        if let (Some(price), Some(touch)) = (limit, touch) {
            within_band(price, touch, side, market.name())?;
        }
        // the minimum after lot rounding, at the limit or on the polled ticker; without either,
        // on the amount
        let px = match limit.or(touch) {
            Some(px) => {
                check_notional(size(usd, px, m.lot).1, &spec, px, market.name())?;
                px
            }
            None if usd + 1e-9 < spec.min_notional => return Err(format!("the smallest {} trade is ${:.2}", market.name(), spec.min_notional)),
            None => 0.0,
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
        let call = match limit {
            None => calls::market_order(self.account, &m.market_ref(), self.client_id()?, side, qty, SLIPPAGE, self.fee, self.stp),
            Some(price) => calls::limit_order(self.account, &m.market_ref(), self.client_id()?, side, qty, price, false, self.fee, self.stp),
        }
        .map_err(|e| e.to_string())?;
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
        if let Some(price) = limit {
            return self.placed(&sent, side, qty, price, None, used, Some(used.unwrap_or(leverage)), t).await;
        }
        let estimate = if px > 0.0 { f64::from(side) * size(usd, px, m.lot).0 } else { 0.0 };
        let f = self.fill(&sent, side, (estimate, px), t).await?;
        Ok(Placed::Filled(Fill { qty: f.qty, px: f.px, tx: Some(sent.hash), confirmed: sent.confirmed, leverage: used, filled_at_ms: f.at_ms, pnl: None }))
    }

    /// What became of a limit order just sent: filled at once, or resting on the book (one
    /// read of its details, which PopDEX keeps for 30 s).
    #[allow(clippy::too_many_arguments)]
    async fn placed(
        &self,
        sent: &Sent,
        side: i8,
        qty: f64,
        price: f64,
        entry: Option<&Held>,
        used: Option<u32>,
        opens_at: Option<u32>,
        t: &mut Stages,
    ) -> Result<Placed, String> {
        let Some(id) = sent.order_id else {
            return Err("PopDEX has not confirmed the order yet; check it on PopDEX".into());
        };
        t.note(format!("order {id}"));
        let read = self.rest.order(self.account, id).await;
        t.mark("order read");
        if let Ok(o) = &read {
            let status = o["status"].as_str().unwrap_or_default();
            let stage = stage_of(status);
            // filled at once, or partly filled at once and the rest cancelled: a fill either way
            if stage == Stage::Filled || (stage == Stage::Ended && num(&o["filledQty"]) > 0.0) {
                let f = filled_from(o, side);
                let pnl = entry.map(|h| h.pnl(&f));
                return Ok(Placed::Filled(Fill {
                    qty: f.qty,
                    px: f.px,
                    tx: Some(sent.hash.clone()),
                    confirmed: true,
                    leverage: used,
                    filled_at_ms: f.at_ms,
                    pnl,
                }));
            }
            if stage == Stage::Ended {
                return Err(not_filled(status, o["cancelReason"].as_str().unwrap_or_default(), side));
            }
        }
        Ok(Placed::Resting(Resting {
            order_id: id,
            qty: f64::from(side) * qty,
            price,
            placed_at_ms: sent.seen_ms,
            closing: entry.is_some(),
            leverage: opens_at,
            entry: entry.map(Held::entry),
        }))
    }

    /// A close: a reduce-only market order, or with `limit` a reduce-only limit at that price
    /// (a take-profit close).
    async fn close_timed(&self, market: &Market, limit: Option<f64>, t: &mut Stages) -> Result<Placed, String> {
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
        let px = self.touch_now(&m, side).await.unwrap_or(0.0);
        if let Some(price) = limit {
            let price = on_tick(price, m.tick, side < 0);
            if px > 0.0 {
                within_band(price, px, side, market.name())?;
            }
            let call = calls::limit_order(self.account, &m.market_ref(), self.client_id()?, side, held.qty.abs(), price, true, self.fee, self.stp)
                .map_err(|e| e.to_string())?;
            let sent = self.send(call, "order", t).await?;
            return self.placed(&sent, side, held.qty.abs(), price, Some(&held), None, None, t).await;
        }
        let call = calls::reduce_only_market(self.account, &m.market_ref(), self.client_id()?, side, held.qty.abs(), SLIPPAGE, self.fee, self.stp)
            .map_err(|e| e.to_string())?;
        let sent = self.send(call, "order", t).await?;
        let f = self.fill(&sent, side, (-held.qty, px), t).await?;
        // a PnL only from PopDEX's own fill: an estimate's price would make one up
        let pnl = f.exact.then(|| held.pnl(&f));
        Ok(Placed::Filled(Fill { qty: f.qty, px: f.px, tx: Some(sent.hash), confirmed: sent.confirmed, leverage: None, filled_at_ms: f.at_ms, pnl }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ticker(bid: &str, ask: &str) -> Ticker {
        Ticker { symbol: "BTCUSDT".into(), bid1_price: bid.into(), ask1_price: ask.into(), mark_price: String::new(), status: "Trading".into() }
    }

    #[tokio::test]
    async fn a_trade_reads_its_market_s_price_at_once_only_when_the_book_has_none_current() {
        let prices = PriceBook::default();
        // current in the book: no read at all
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now_ms());
        let touch = touch_or_read(&prices, "BTCUSDT", 1, || async { panic!("no read when the price is current") }).await;
        assert_eq!(touch, Some(60_010.0));
        // stale (the background prices missed it): read now, used, and kept for the next trade
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now_ms() - 60_000);
        assert_eq!(touch_or_read(&prices, "BTCUSDT", -1, || async { Some(ticker("59990", "60000")) }).await, Some(59_990.0));
        assert_eq!(prices.quote("BTCUSDT", now_ms()).unwrap().ask, 60_000.0);
        // a read with a one-sided book, or no read: no price, as before (the trade is refused)
        let fresh = PriceBook::default();
        assert_eq!(touch_or_read(&fresh, "BTCUSDT", 1, || async { Some(ticker("59990", "")) }).await, None);
        assert_eq!(touch_or_read(&fresh, "BTCUSDT", 1, || async { None }).await, None);
        // with the push up and its price current, a read never runs either
        let pushed = PriceBook::default();
        pushed.live_up(4);
        pushed.push("BTCUSDT", Some(61_000.0), Some(61_010.0), 4, now_ms() - 3_600_000);
        assert_eq!(touch_or_read(&pushed, "BTCUSDT", 1, || async { panic!("pushed and current") }).await, Some(61_010.0));
    }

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
    fn a_limit_sits_on_the_tick_and_inside_popdex_s_band() {
        assert_eq!(on_tick(60_000.7, 1.0, false), 60_000.0, "a buy rounds down");
        assert_eq!(on_tick(60_000.2, 1.0, true), 60_001.0, "a sell rounds up");
        assert_eq!(on_tick(61.836, 0.001, false), 61.836, "already on the tick");
        assert_eq!(on_tick(0.0123456, 0.000001, false), 0.012345);
        assert!(within_band(65_000.0, 60_000.0, 1, "BTC").is_ok(), "a buy above the price fills at once, within the band");
        assert!(within_band(30_000.0, 60_000.0, 1, "BTC").is_ok(), "a buy far below rests");
        assert!(within_band(66_001.0, 60_000.0, 1, "BTC").unwrap_err().contains("at most 10% above"));
        assert!(within_band(53_999.0, 60_000.0, -1, "BTC").unwrap_err().contains("at most 10% below"));
        assert!(within_band(90_000.0, 60_000.0, -1, "BTC").is_ok(), "a sell far above rests");
        assert_eq!((id_of(&json!("1243107303901626371")), id_of(&json!(42)), id_of(&json!(null))), (Some(1_243_107_303_901_626_371), Some(42), None));
    }

    #[test]
    fn a_resting_order_s_outcome_from_the_history() {
        let open = Resting { order_id: 7, qty: 0.0083, price: 60_000.0, placed_at_ms: 0, closing: false, leverage: Some(25), entry: None };
        let filled = json!({"orderId": "7", "status": "FullyFilled", "filledQty": "0.0083", "avgDealPrice": "60000", "updatedAt": "1796500000000", "feeDetail": [{"fee": "0.2"}], "builderFee": "0.5"});
        match state_from(&filled, &open) {
            LimitState::Filled(f) => assert_eq!((f.qty, f.px, f.filled_at_ms, f.pnl), (0.0083, 60_000.0, Some(1_796_500_000_000), None)),
            other => panic!("{other:?}"),
        }
        let part = json!({"orderId": "7", "status": "Cancelled", "cancelReason": "UserRequest", "filledQty": "0.004", "avgDealPrice": "60000"});
        match state_from(&part, &open) {
            LimitState::Cancelled { reason, filled } => assert_eq!((reason.as_str(), filled.map(|f| f.qty)), ("UserRequest", Some(0.004))),
            other => panic!("{other:?}"),
        }
        for live in ["WaitToSend", "PendingNew", "PendingCancel", "NewAccept", "PartiallyFilled"] {
            assert_eq!(state_from(&json!({"status": live, "filledQty": "0.001"}), &open), LimitState::Open, "{live}");
        }
        // partly filled, then the rest cancelled: ended, with what did fill
        let rest_gone = json!({"orderId": "7", "status": "PartiallyFilledCancelled", "cancelReason": "InsufficientLiquidity", "filledQty": "0.003", "avgDealPrice": "60000"});
        match state_from(&rest_gone, &open) {
            LimitState::Cancelled { reason, filled } => assert_eq!((reason.as_str(), filled.map(|f| f.qty)), ("InsufficientLiquidity", Some(0.003))),
            other => panic!("{other:?}"),
        }
        // a take-profit close gives its PnL, as a market close does
        let entry = Entry { qty: 0.0414, avg_open: 48_266.0, open_fee: -2.637641, leverage: 5.0, margin: 398.4 };
        let tp = Resting { order_id: 8, qty: -0.0414, price: 48_087.0, placed_at_ms: 0, closing: true, leverage: None, entry: Some(entry) };
        let sold = json!({"status": "FullyFilled", "filledQty": "0.0414", "avgDealPrice": "48087.739130434784", "feeDetail": [{"fee": "0.6271"}], "builderFee": "2.0008"});
        match state_from(&sold, &tp) {
            LimitState::Filled(f) => assert!((f.pnl.unwrap().usd - -12.645541).abs() < 1e-6, "{:?}", f.pnl),
            other => panic!("{other:?}"),
        }
    }

    /// A receipt carrying one `OrderCreate` event.
    fn create_receipt(order_id: u128, succeeded: bool, code: u32) -> Value {
        use alloy_sol_types::SolEvent;
        let ev = bot_popdex::abi::IOrder::OrderCreate {
            account: Address::ZERO,
            symbol: 20000,
            orderId: order_id,
            clientOid: B256::ZERO,
            price: alloy_primitives::I256::ZERO,
            qty: alloy_primitives::I256::ZERO,
            borrowAmount: alloy_primitives::I256::ZERO,
            status: 0,
            succeeded,
            code,
        };
        let data = ev.encode_log_data();
        let topics: Vec<String> = data.topics().iter().map(|t| format!("{t}")).collect();
        let hex: String = data.data.iter().map(|b| format!("{b:02x}")).collect();
        json!({"status": "0x1", "logs": [{"address": format!("{}", bot_popdex::config::precompile::ORDER), "topics": topics, "data": format!("0x{hex}")}]})
    }

    #[test]
    fn a_quote_reads_its_id_from_its_receipt() {
        assert_eq!(quote_id(&create_receipt(11, true, 0)), Ok(11));
        assert_eq!(quote_id(&create_receipt(0, false, 3010)), Err("PopDEX refused the quote (code 3010)".into()));
        assert_eq!(quote_id(&json!({"status": "0x1", "logs": []})), Err("the receipt did not list the quote".into()), "unknown: withdrawn");
        let row = json!({"feeDetail": [{"fee": "0.12"}, {"fee": "0.03"}], "builderFee": "0.45"});
        assert!((fee_of(&row) - 0.6).abs() < 1e-9);
    }

    #[test]
    fn every_popdex_order_status_has_its_stage() {
        assert_eq!((stage_of("FullyFilled"), stage_of("Filled")), (Stage::Filled, Stage::Filled));
        for ended in ["Cancelled", "PartiallyFilledCancelled", "Rejected", "Expired"] {
            assert_eq!(stage_of(ended), Stage::Ended, "{ended}");
        }
        for live in ["WaitToSend", "PendingNew", "PendingCancel", "NewAccept", "PartiallyFilled", ""] {
            assert_eq!(stage_of(live), Stage::Live, "{live}");
        }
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
