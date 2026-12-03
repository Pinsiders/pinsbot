//! Live PopDEX path: transaction building, agent signing, one sequential sender per
//! session (timestamp nonces must arrive in order), account-channel mapping, and the
//! REST check that confirms a stopped account is flat.
//!
//! Nothing here can send while the network's send gate is locked: `RpcClient::send_raw`
//! refuses, and the engine refuses to start a live session in the first place.

use std::collections::HashMap;
use std::sync::Arc;

use alloy_primitives::{Address, Bytes};
use async_trait::async_trait;
use pinmaker_core::oms::{Tx, TxKind};
use pinmaker_popdex::calls::{self, Call, MarketRef, NewQuote, client_order_id};
use pinmaker_popdex::feeds::AccountEvent;
use pinmaker_popdex::rest::RestClient;
use pinmaker_popdex::rpc::{RpcClient, SendResult};
use pinmaker_popdex::signer::{AgentSigner, GasParams, NonceClock};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::session::VenueCheck;
use crate::types::{VenueEvent, exit_cloid, parse_cloid, quote_cloid};

/// Exit orders may cross the book by at most 1%.
pub const EXIT_SLIPPAGE: &str = "0.01";
/// `eth_estimateGas` returned 50,000,000 for cancelAllOrders on mainnet; gas is free (price 0).
pub const DEFAULT_GAS_LIMIT: u64 = 50_000_000;

#[async_trait]
pub trait Broadcaster: Send + Sync {
    async fn broadcast(&self, raw: &Bytes) -> Result<SendResult, pinmaker_popdex::Error>;
}

#[async_trait]
impl Broadcaster for RpcClient {
    async fn broadcast(&self, raw: &Bytes) -> Result<SendResult, pinmaker_popdex::Error> {
        self.send_raw(raw).await
    }
}

pub struct LiveCtx {
    pub session: i64,
    pub signer: AgentSigner,
    pub markets: HashMap<String, MarketRef>,
    pub gas: GasParams,
    nonce: NonceClock,
    exits: u64,
    trades: u64,
}

impl LiveCtx {
    pub fn new(session: i64, signer: AgentSigner, markets: HashMap<String, MarketRef>, gas: GasParams) -> Self {
        Self { session, signer, markets, gas, nonce: NonceClock::default(), exits: 0, trades: 0 }
    }

    fn market(&self, m: &Option<String>) -> Result<(String, MarketRef), String> {
        let m = m.clone().ok_or("transaction has no market")?;
        let r = *self.markets.get(&m).ok_or_else(|| format!("unknown market {m}"))?;
        Ok((m, r))
    }

    /// The PopDEX call for one engine transaction.
    pub fn build(&mut self, tx: &Tx) -> Result<Call, String> {
        let account = self.signer.delegator();
        let e = |e: pinmaker_popdex::Error| e.to_string();
        match tx.kind {
            TxKind::Place => {
                let (_, r) = self.market(&tx.market)?;
                let quotes = tx
                    .places
                    .iter()
                    .map(|&(oid, side, px, sz)| Ok(NewQuote { client_id: client_order_id(&quote_cloid(self.session, oid)).map_err(e)?, side, px, sz }))
                    .collect::<Result<Vec<_>, String>>()?;
                calls::batch_place_post_only(account, &r, &quotes).map_err(e)
            }
            TxKind::Cancel => {
                let (_, r) = self.market(&tx.market)?;
                let ids = tx.cancels.iter().map(|&oid| client_order_id(&quote_cloid(self.session, oid)).map_err(e)).collect::<Result<Vec<_>, _>>()?;
                calls::batch_cancel_by_client_id(account, r.symbol_id, &ids).map_err(e)
            }
            TxKind::CancelAll => Ok(calls::cancel_all(account, 0)),
            TxKind::Taker => {
                let (_, r) = self.market(&tx.market)?;
                let (side, size) = tx.taker.ok_or("exit without size")?;
                self.exits += 1;
                let id = client_order_id(&exit_cloid(self.session, self.exits)).map_err(e)?;
                calls::reduce_only_market(account, &r, id, side, size, EXIT_SLIPPAGE).map_err(e)
            }
            TxKind::Market => {
                let (_, r) = self.market(&tx.market)?;
                let (side, size) = tx.taker.ok_or("trade without size")?;
                self.trades += 1;
                let id = client_order_id(&format!("pm-{}-m{}", self.session, self.trades)).map_err(e)?;
                calls::market_order(account, &r, id, side, size, EXIT_SLIPPAGE).map_err(e)
            }
        }
    }

    pub fn leverage(&self, market: &str, leverage: u8) -> Result<Call, String> {
        let r = self.markets.get(market).ok_or_else(|| format!("unknown market {market}"))?;
        Ok(calls::update_leverage(self.signer.delegator(), r.symbol_id, leverage))
    }

    /// Signs with the next timestamp nonce and broadcasts.
    pub async fn send(&mut self, call: &Call, now_ms: u64, b: &dyn Broadcaster) -> Result<SendResult, pinmaker_popdex::Error> {
        let nonce = self.nonce.next(now_ms)?;
        let signed = self.signer.sign(call, nonce, self.gas)?;
        b.broadcast(&signed.raw).await
    }
}

#[derive(Debug, Clone)]
pub enum LiveJob {
    Tx(Tx),
    Leverage { market: String, leverage: u8 },
}

#[derive(Debug, Clone)]
pub struct SendOutcome {
    pub session: i64,
    pub job: LiveJob,
    pub result: Result<SendResult, String>,
    /// Seconds PopDEX asked us to wait, when rate limited.
    pub retry_after_s: Option<f64>,
}

/// One sender per session, so nonces reach PopDEX in order.
pub fn spawn_sender(mut ctx: LiveCtx, broadcaster: Arc<dyn Broadcaster>, outcomes: mpsc::Sender<SendOutcome>) -> mpsc::Sender<LiveJob> {
    let (tx, mut rx) = mpsc::channel::<LiveJob>(32);
    tokio::spawn(async move {
        while let Some(job) = rx.recv().await {
            let call = match &job {
                LiveJob::Tx(t) => ctx.build(t),
                LiveJob::Leverage { market, leverage } => ctx.leverage(market, *leverage),
            };
            let (result, retry_after_s) = match call {
                Err(e) => (Err(e), None),
                Ok(call) => match ctx.send(&call, pinmaker_popdex::ws::now_ms() as u64, broadcaster.as_ref()).await {
                    Ok(r) => (Ok(r), None),
                    Err(pinmaker_popdex::Error::RateLimited(s)) => (Err(format!("rate limited for {s:.1}s")), Some(s)),
                    Err(e) => (Err(e.to_string()), None),
                },
            };
            if outcomes.send(SendOutcome { session: ctx.session, job, result, retry_after_s }).await.is_err() {
                return;
            }
        }
    });
    tx
}

/// Maps an account-channel push to (session, event) for Pinmaker's own orders.
/// `session_of` resolves a wallet to its running session.
pub fn map_account(ev: &AccountEvent, session_of: impl Fn(&str) -> Option<i64>) -> Vec<(i64, VenueEvent)> {
    match ev {
        AccountEvent::Order(o) => {
            let Some((sid, Some(oid))) = o.client_oid.as_deref().and_then(parse_cloid) else { return vec![] };
            let ev = match o.status.as_str() {
                "New" | "PartiallyFilled" => VenueEvent::Accepted { oid },
                "Cancelled" | "PartiallyFilledCancelled" | "Expired" => match o.cancel_reason.as_deref() {
                    Some(r @ "PostOnlyWouldTrade") => VenueEvent::Rejected { oid, reason: r.to_string() },
                    _ => VenueEvent::Cancelled { oid },
                },
                "Rejected" => VenueEvent::Rejected { oid, reason: o.cancel_reason.clone().unwrap_or_else(|| "rejected".into()) },
                _ => return vec![], // PendingNew, Filled: fills arrive on the fill channel
            };
            vec![(sid, ev)]
        }
        AccountEvent::Fill(f) => {
            let (sid, oid) = match f.client_oid.as_deref().and_then(parse_cloid) {
                Some((sid, oid)) => (sid, oid),
                None => match session_of(&f.wallet.to_lowercase()) {
                    // a fill on the wallet that is not ours (manual trade): still the user's inventory
                    Some(sid) => (sid, None),
                    None => return vec![],
                },
            };
            let side = if f.side == "Buy" { 1 } else { -1 };
            vec![(
                sid,
                VenueEvent::Filled {
                    oid,
                    exec_id: f.exec_id.clone(),
                    market: f.symbol.clone(),
                    side,
                    px: f.price,
                    qty: f.qty,
                    fee: f.fee,
                    maker: f.maker,
                    ts_ms: f.updated_at.unwrap_or_else(pinmaker_popdex::ws::now_ms),
                },
            )]
        }
        AccountEvent::Position(p) => {
            let Some(sid) = session_of(&p.wallet.to_lowercase()) else { return vec![] };
            let sign = if p.position_side == "Short" { -1.0 } else { 1.0 };
            vec![(sid, VenueEvent::Position { market: p.symbol.clone(), qty: sign * p.hold_qty })]
        }
        AccountEvent::Balance { .. } => vec![],
        AccountEvent::Status { .. } => vec![],
    }
}

fn num(v: &Value) -> f64 {
    match v {
        Value::String(s) => s.parse().unwrap_or(0.0),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Venue truth from REST: open futures orders and signed positions.
pub fn parse_check(orders: &Value, positions: &Value) -> VenueCheck {
    let open_orders = orders.as_array().map_or(0, |a| a.iter().filter(|o| num(&o["remainingQty"]) > 0.0 || o.get("remainingQty").is_none()).count());
    let positions = positions
        .as_array()
        .map(|a| {
            a.iter()
                .map(|p| {
                    let sign = if p["positionSide"].as_str() == Some("Short") { -1.0 } else { 1.0 };
                    (p["symbol"].as_str().unwrap_or_default().to_string(), sign * num(&p["holdQty"]))
                })
                .collect()
        })
        .unwrap_or_default();
    VenueCheck { open_orders, positions }
}

pub async fn check_account(rest: &RestClient, wallet: Address) -> Result<VenueCheck, String> {
    let orders = rest.open_orders(wallet).await.map_err(|e| e.to_string())?;
    let positions = rest.positions(wallet).await.map_err(|e| e.to_string())?;
    Ok(parse_check(&orders, &positions))
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Mutex;

    use alloy_primitives::B256;
    use alloy_signer_local::PrivateKeySigner;
    use pinmaker_popdex::Network;
    use pinmaker_popdex::feeds::{FillUpdate, OrderUpdate};

    use super::*;

    const KEY: &str = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80"; // public test key
    const USER: &str = "0x70997970C51812dc3A010C7d01b50e0d17dc79C8";

    fn ctx() -> LiveCtx {
        let signer = AgentSigner::new(PrivateKeySigner::from_str(KEY).unwrap(), USER.parse().unwrap(), Network::Testnet);
        let markets = HashMap::from([("BTCUSDT".to_string(), MarketRef { symbol_id: 20000, price_decimals: 0, qty_decimals: 4 })]);
        LiveCtx::new(7, signer, markets, GasParams { gas_price: 0, gas_limit: DEFAULT_GAS_LIMIT })
    }

    struct Recorder(Mutex<Vec<Bytes>>);

    #[async_trait]
    impl Broadcaster for Recorder {
        async fn broadcast(&self, raw: &Bytes) -> Result<SendResult, pinmaker_popdex::Error> {
            self.0.lock().unwrap().push(raw.clone());
            Ok(SendResult { tx_hash: B256::ZERO, write_quota: Some(9_000), cancel_quota: None })
        }
    }

    #[tokio::test]
    async fn engine_transactions_become_the_calls_the_signer_allows() {
        let mut c = ctx();
        let place = Tx {
            kind: TxKind::Place,
            market: Some("BTCUSDT".into()),
            send_ms: 0,
            places: vec![(1, 1, 61_000.0, 0.0004), (2, -1, 61_002.0, 0.0004)],
            cancels: vec![],
            taker: None,
        };
        let cancel = Tx { kind: TxKind::Cancel, market: Some("BTCUSDT".into()), send_ms: 0, places: vec![], cancels: vec![1, 2], taker: None };
        let all = Tx { kind: TxKind::CancelAll, market: None, send_ms: 0, places: vec![], cancels: vec![], taker: None };
        let exit = Tx { kind: TxKind::Taker, market: Some("BTCUSDT".into()), send_ms: 0, places: vec![], cancels: vec![], taker: Some((-1, 0.0008)) };
        let user: Address = USER.parse().unwrap();
        let q = |oid| NewQuote {
            client_id: client_order_id(&quote_cloid(7, oid)).unwrap(),
            side: if oid == 1 { 1 } else { -1 },
            px: if oid == 1 { 61_000.0 } else { 61_002.0 },
            sz: 0.0004,
        };
        let btc = c.markets["BTCUSDT"];
        assert_eq!(c.build(&place).unwrap(), calls::batch_place_post_only(user, &btc, &[q(1), q(2)]).unwrap());
        assert_eq!(c.build(&cancel).unwrap(), calls::batch_cancel_by_client_id(user, 20000, &[q(1).client_id, q(2).client_id]).unwrap());
        assert_eq!(c.build(&all).unwrap(), calls::cancel_all(user, 0));
        let exit_call = c.build(&exit).unwrap();
        assert_eq!(exit_call, calls::reduce_only_market(user, &btc, client_order_id("pm-7-x1").unwrap(), -1, 0.0008, EXIT_SLIPPAGE).unwrap());
        // every call passes the agent signer's allowlist, and sends in nonce order
        let rec = Recorder(Mutex::new(vec![]));
        for call in [c.build(&place).unwrap(), c.build(&all).unwrap(), exit_call, c.leverage("BTCUSDT", 3).unwrap()] {
            c.send(&call, 1_000, &rec).await.unwrap();
        }
        assert_eq!(rec.0.lock().unwrap().len(), 4);
        assert!(c.build(&Tx { market: Some("DOGEUSDT".into()), ..place }).is_err());
    }

    #[test]
    fn account_pushes_map_to_sessions_by_client_id() {
        let order = |status: &str, reason: Option<&str>| {
            AccountEvent::Order(OrderUpdate {
                wallet: USER.into(),
                order_id: "9".into(),
                client_oid: Some("pm-7-12".into()),
                symbol: "BTCUSDT".into(),
                status: status.into(),
                cancel_reason: reason.map(str::to_string),
                side: "Buy".into(),
                price: Some(61_000.0),
                qty: Some(0.0004),
                filled_qty: None,
                remaining_qty: None,
                updated_at: None,
            })
        };
        let none = |_: &str| None;
        assert_eq!(map_account(&order("New", None), none), vec![(7, VenueEvent::Accepted { oid: 12 })]);
        assert_eq!(
            map_account(&order("Cancelled", Some("PostOnlyWouldTrade")), none),
            vec![(7, VenueEvent::Rejected { oid: 12, reason: "PostOnlyWouldTrade".into() })]
        );
        assert_eq!(map_account(&order("Cancelled", None), none), vec![(7, VenueEvent::Cancelled { oid: 12 })]);
        assert!(map_account(&order("PendingNew", None), none).is_empty());
        let fill = AccountEvent::Fill(FillUpdate {
            wallet: USER.into(),
            exec_id: "131".into(),
            order_id: "9".into(),
            client_oid: None,
            symbol: "BTCUSDT".into(),
            side: "Sell".into(),
            price: 61_000.0,
            qty: 0.0004,
            maker: false,
            fee: 0.0078,
            updated_at: Some(5),
        });
        // a manual trade on a wallet with a running session still counts as its inventory
        let ev = map_account(&fill, |w| (w == USER.to_lowercase()).then_some(7));
        assert!(matches!(&ev[..], [(7, VenueEvent::Filled { oid: None, side: -1, .. })]), "{ev:?}");
        assert!(map_account(&fill, none).is_empty());
    }

    #[test]
    fn rest_check_reads_orders_and_signed_positions() {
        let orders = serde_json::json!([{"orderId": "1", "remainingQty": "0.0004"}, {"orderId": "2", "remainingQty": "0"}]);
        let positions = serde_json::json!([{"symbol": "BTCUSDT", "holdQty": "0.5", "positionSide": "Short"}]);
        let c = parse_check(&orders, &positions);
        assert_eq!((c.open_orders, c.positions), (1, vec![("BTCUSDT".to_string(), -0.5)]));
        assert_eq!(parse_check(&Value::Null, &Value::Null), VenueCheck::default());
    }
}
