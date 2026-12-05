//! Offline tests: signer allowlist, send gate, receipt decoding on a real PopDEX log,
//! the book feed on recorded PopDEX WebSocket data, account-channel parsing.

use std::str::FromStr;

use alloy_primitives::{Address, B256, Bytes, address};
use alloy_signer_local::PrivateKeySigner;
use alloy_sol_types::SolEvent;
use bot_popdex::abi::IOrder;
use bot_popdex::calls::{self, Call, MarketRef, NewQuote, client_order_id};
use bot_popdex::config::precompile;
use bot_popdex::feeds::{AccountEvent, MarketEvent, MarketState, parse_account};
use bot_popdex::receipts::{OrderEvent, RawLog, decode};
use bot_popdex::rest::shared_budget;
use bot_popdex::rpc::{RpcClient, SendGate};
use bot_popdex::signer::{AgentSigner, GasParams, NonceClock};
use bot_popdex::{Error, Network};
use serde_json::Value;

const KEY: &str = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80"; // public test key
const USER: Address = address!("0x70997970C51812dc3A010C7d01b50e0d17dc79C8");
const STRANGER: Address = address!("0x3C44CdDdB6a900fa2b585dd299e03d12FA4293BC");
const GAS: GasParams = GasParams { gas_price: 1, gas_limit: 3_000_000 };

fn signer() -> AgentSigner {
    AgentSigner::new(PrivateKeySigner::from_str(KEY).unwrap(), USER, Network::Testnet)
}

#[test]
fn signer_signs_only_trading_calls_for_its_own_user() {
    let s = signer();
    let btc = MarketRef { symbol_id: 20000, price_decimals: 0, qty_decimals: 4 };
    let q = [NewQuote { client_id: client_order_id("pm-1").unwrap(), side: 1, px: 61000.0, sz: 0.0004 }];
    assert!(s.sign(&calls::batch_place_post_only(USER, &btc, &q, None).unwrap(), 1, GAS).is_ok());
    // market making's quotes and cancels, one transaction each
    let quote = calls::post_only_order(USER, &btc, client_order_id("mm-1").unwrap(), 1, 0.0075, 61000.0, None).unwrap();
    assert!(s.sign(&quote, 5, GAS).is_ok());
    assert!(s.sign(&calls::cancel_order(USER, 42, alloy_primitives::B256::ZERO), 6, GAS).is_ok());
    assert!(s.sign(&calls::cancel_all(USER, 0), 2, GAS).is_ok());
    assert!(s.sign(&calls::update_leverage(USER, 20000, 3), 3, GAS).is_ok());

    // someone else's account
    let err = s.sign(&calls::cancel_all(STRANGER, 0), 4, GAS).unwrap_err();
    assert!(matches!(err, Error::SignerRefused(m) if m.contains("different account")));
    // wallet-only setup calls are never agent-signed
    let approve = calls::approve_agent(s.agent(), USER, "PINS", 0, 1).unwrap();
    assert!(matches!(s.sign(&approve, 5, GAS), Err(Error::SignerRefused(_))));
    // any other contract (Vault, Token transfers, the bridge) is refused
    for to in [precompile::VAULT, precompile::TOKEN, precompile::TOKEN_BRIDGE, precompile::BUILDER] {
        let mut data = vec![0u8; 36];
        data[16..36].copy_from_slice(USER.as_slice());
        assert!(matches!(s.sign(&Call { to, data: Bytes::from(data) }, 6, GAS), Err(Error::SignerRefused(_))), "{to}");
    }
    // an unknown function on the Order contract is refused even for the right account
    let mut data = vec![0xde, 0xad, 0xbe, 0xef];
    data.extend_from_slice(&[0u8; 12]);
    data.extend_from_slice(USER.as_slice());
    assert!(matches!(s.sign(&Call { to: precompile::ORDER, data: data.into() }, 7, GAS), Err(Error::SignerRefused(_))));
    // the key never appears in debug output
    assert!(!format!("{s:?}").contains("ac0974"));
}

#[test]
fn a_cancel_only_signer_signs_cancels_and_nothing_else() {
    let s = signer().with_scope(bot_popdex::signer::AgentScope::CancelOnly);
    let btc = MarketRef { symbol_id: 20000, price_decimals: 0, qty_decimals: 4 };
    let id = client_order_id("pm-1-1").unwrap();
    assert!(s.sign(&calls::cancel_all(USER, 0), 1, GAS).is_ok());
    assert!(s.sign(&calls::batch_cancel_by_client_id(USER, 20000, &[id]).unwrap(), 2, GAS).is_ok());
    let q = [NewQuote { client_id: id, side: 1, px: 61000.0, sz: 0.0004 }];
    for refused in [
        calls::batch_place_post_only(USER, &btc, &q, None).unwrap(),
        calls::reduce_only_market(USER, &btc, id, -1, 0.0004, "0.01", None, bot_popdex::order_params::stp::CANCEL_MAKER).unwrap(),
        calls::update_leverage(USER, 20000, 3),
    ] {
        let err = s.sign(&refused, 3, GAS).unwrap_err();
        assert!(matches!(&err, Error::SignerRefused(m) if m.contains("not a cancel")), "{err}");
    }
    // still bound to its own account, and a scope can only narrow
    assert!(matches!(s.sign(&calls::cancel_all(STRANGER, 0), 4, GAS), Err(Error::SignerRefused(_))));
    let back = s.with_scope(bot_popdex::signer::AgentScope::Trading);
    assert_eq!(back.scope(), bot_popdex::signer::AgentScope::CancelOnly);
}

#[test]
fn nonce_clock_is_strictly_increasing_timestamps() {
    let mut c = NonceClock::default();
    assert_eq!(c.next(1_000).unwrap(), 1_000);
    assert_eq!(c.next(1_000).unwrap(), 1_001); // same millisecond: bumped
    assert_eq!(c.next(999).unwrap(), 1_002); // clock stepped back: still increasing
    assert_eq!(c.next(5_000).unwrap(), 5_000);
}

#[tokio::test]
async fn sending_is_locked_by_default() {
    for (v, unlocked) in [(None, false), (Some(""), false), (Some("1"), false), (Some("true"), false), (Some("mainnet"), false), (Some("testnet"), true)] {
        assert_eq!(SendGate::from_value(Network::Testnet, v).is_unlocked(), unlocked, "{v:?}");
    }
    assert!(!SendGate::from_value(Network::Mainnet, Some("testnet")).is_unlocked());
    let gate = SendGate::locked(Network::Testnet);
    let rpc = RpcClient::new(Network::Testnet, shared_budget(700), gate).unwrap();
    let err = rpc.send_raw(&Bytes::from(vec![0x01])).await.unwrap_err();
    assert!(matches!(err, Error::SendLocked), "{err}");
    assert!(RpcClient::new(Network::Mainnet, shared_budget(700), SendGate::locked(Network::Testnet)).is_err());
}

#[test]
fn decodes_a_real_order_create_log() {
    // topic hashes observed on PopDEX mainnet in Phase 0
    assert_eq!(format!("{:#x}", IOrder::OrderCreate::SIGNATURE_HASH), "0xc46df48439e3f32aac44d42c8a73fa7bc06d9b598e1dbe7f11c264c6bf80eae1");
    assert_eq!(format!("{:#x}", IOrder::OrderCancel::SIGNATURE_HASH), "0x2ac4023c2d7359074e9f4928d52ef3ba6ed98202e7a8790ac648822d6c790332");
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/order_create_receipt.json");
    let r: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    let log: RawLog = serde_json::from_value(r["logs"][0].clone()).unwrap();
    match decode(&log).unwrap() {
        OrderEvent::Created { status, succeeded, code, order_id, .. } => {
            assert_eq!(status, 1, "initial status is PendingNew");
            assert!(succeeded && code == 0 && order_id > 0);
        }
        other => panic!("expected OrderCreate, got {other:?}"),
    }
    let other = RawLog { address: precompile::ORDER, topics: vec![B256::ZERO], data: Bytes::new() };
    assert!(matches!(decode(&other).unwrap(), OrderEvent::Other { .. }));
}

#[test]
fn market_feed_rebuilds_the_recorded_book_without_desyncs() {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/popdex_ws_btc_sample.jsonl");
    let mut st = MarketState::new("BTCUSDT");
    st.on_connect();
    let (mut books, mut trades, mut tickers) = (0, 0, 0);
    for line in std::fs::read_to_string(p).unwrap().lines() {
        let rec: Value = serde_json::from_str(line).unwrap();
        let raw = rec["raw"].as_str().unwrap();
        let (events, resync) = st.on_text(raw, rec["recv_ms"].as_i64().unwrap());
        assert!(resync.is_none(), "unexpected resync: {resync:?}");
        for e in events {
            match e {
                MarketEvent::Book { best_bid, best_ask, .. } => {
                    assert!(best_bid < best_ask);
                    books += 1;
                }
                MarketEvent::Trade { .. } => trades += 1,
                MarketEvent::Ticker { mark, .. } => {
                    assert!(mark.is_some());
                    tickers += 1;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }
    assert_eq!((st.desyncs, st.transients, st.crossed, st.resyncs), (0, 0, 0, 0));
    assert!(books > 5 && trades >= 1 && tickers > 50, "books {books} trades {trades} tickers {tickers}");
}

#[test]
fn market_feed_resyncs_on_a_crossed_book_at_most_every_5s() {
    let mut st = MarketState::new("X");
    let snap = r#"{"action":"snapshot","arg":{"topic":"books"},"data":{"b":[["100","1"]],"a":[["101","1"]]},"blockNumber":"10"}"#;
    let cross = r#"{"action":"update","arg":{"topic":"books"},"data":{"b":[["102","1"]],"a":[]},"blockNumber":"11"}"#;
    st.on_text(snap, 0);
    let (_, r) = st.on_text(cross, 10_000);
    assert_eq!(r.as_deref(), Some("crossed book after delta"));
    assert!(!st.book.valid);
    st.on_text(snap, 10_100);
    let (_, r) = st.on_text(cross, 10_200);
    assert!(r.is_none(), "rate limited");
    let (_, r) = st.on_text(cross, 15_300);
    assert!(r.is_some());
}

#[test]
fn parses_account_channel_pushes() {
    let fill = r#"{"data":[{"execId":"131","orderId":"9","clientOid":"pm-1-1","category":"Futures","symbol":"BTCUSDT","side":"Sell","execPrice":"106950.1","execQty":"0.01","tradeScope":"Maker","feeDetail":[{"feeToken":"USDT","fee":"0.0106950"}],"updatedAt":"1750141421728"}],"arg":{"walletId":"0xabc","topic":"fill"}}"#;
    match parse_account(fill).as_slice() {
        [AccountEvent::Fill(f)] => {
            assert!(f.maker && f.client_oid.as_deref() == Some("pm-1-1") && f.price == 106950.1 && (f.fee - 0.010695).abs() < 1e-12);
        }
        other => panic!("{other:?}"),
    }
    let order = r#"{"data":[{"orderId":"9","clientOid":"pm-1-2","symbol":"BTCUSDT","status":"Cancelled","cancelReason":"PostOnlyWouldTrade","side":"Buy","price":"61000","qty":"0.0004","filledQty":"0","remainingQty":"0"}],"arg":{"walletId":"0xabc","topic":"order"}}"#;
    match parse_account(order).as_slice() {
        [AccountEvent::Order(o)] => assert_eq!(o.cancel_reason.as_deref(), Some("PostOnlyWouldTrade")),
        other => panic!("{other:?}"),
    }
    let acct = r#"{"data":{"accountEquity":"360000.00","availableMargin":"359000.00","balances":[]},"arg":{"walletId":"0xabc","topic":"account"}}"#;
    assert!(matches!(parse_account(acct).as_slice(), [AccountEvent::Balance { equity: Some(e), .. }] if *e == 360000.0));
    assert!(parse_account("not json").is_empty());
}

#[test]
fn client_order_ids_follow_popdex_rules() {
    assert!(client_order_id("pm-1-1").is_ok());
    assert!(client_order_id("a+b,c_d#e").is_ok());
    assert!(client_order_id("").is_err());
    assert!(client_order_id("has space").is_err());
    assert!(client_order_id(&"x".repeat(33)).is_err());
}
