//! Byte-for-byte agreement with viem, the library PopDEX's docs use for their reference
//! code (vectors: tools/xcheck/vectors.mjs, including the docs' own 0x7f encoder).

use std::str::FromStr;

use alloy_primitives::{Address, Bytes, hex};
use alloy_signer_local::PrivateKeySigner;
use bot_popdex::Network;
use bot_popdex::calls::{self, MarketRef, NewQuote, client_order_id};
use bot_popdex::eip712::{self, UserAction};
use bot_popdex::signer::{AgentSigner, GasParams};
use serde_json::Value;

fn vectors() -> Value {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/viem_vectors.json");
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn bytes(v: &Value) -> Bytes {
    Bytes::from_str(v.as_str().unwrap()).unwrap()
}

#[test]
fn calldata_matches_viem() {
    let v = vectors();
    let delegator: Address = v["delegator"].as_str().unwrap().parse().unwrap();
    let agent: Address = v["agent"].as_str().unwrap().parse().unwrap();
    let btc = MarketRef { symbol_id: 20000, price_decimals: 0, qty_decimals: 4 };
    let eth = MarketRef { symbol_id: 20001, price_decimals: 1, qty_decimals: 3 };
    let c = &v["calldata"];

    let place = calls::batch_place_post_only(
        delegator,
        &btc,
        &[
            NewQuote { client_id: client_order_id("pm-1-1").unwrap(), side: 1, px: 61414.0, sz: 0.0004 },
            NewQuote { client_id: client_order_id("pm-1-2").unwrap(), side: -1, px: 61416.0, sz: 0.0004 },
        ],
        None,
    )
    .unwrap();
    assert_eq!(place.data, bytes(&c["batch_place"]), "batchPlaceOrders");

    let cancel = calls::batch_cancel_by_client_id(delegator, 20000, &[client_order_id("pm-1-1").unwrap(), client_order_id("pm-1-2").unwrap()]).unwrap();
    assert_eq!(cancel.data, bytes(&c["batch_cancel"]), "batchCancelOrders");
    assert_eq!(calls::cancel_all(delegator, 0).data, bytes(&c["cancel_all"]), "cancelAllOrders");

    let exit =
        calls::reduce_only_market(delegator, &eth, client_order_id("pm-1-exit").unwrap(), -1, 0.015, "0.01", None, bot_popdex::order_params::stp::CANCEL_MAKER)
            .unwrap();
    assert_eq!(exit.data, bytes(&c["reduce_only"]), "placeOrder reduce-only market");
    let open =
        calls::market_order(delegator, &eth, client_order_id("pm-7-m1").unwrap(), 1, 0.032, "0.01", None, bot_popdex::order_params::stp::CANCEL_MAKER).unwrap();
    assert_eq!(open.data, bytes(&c["market_buy"]), "placeOrder market (opening)");
    assert_eq!(calls::update_leverage(delegator, 20000, 3).data, bytes(&c["update_leverage"]), "updateLeverage");

    let approve = calls::approve_agent(agent, delegator, "PINMAKER", 1_798_000_000_000, 1_795_500_000_000).unwrap();
    assert_eq!(approve.data, bytes(&c["approve_agent"]), "approveAgent");
    assert_eq!(calls::revoke_agent(agent).data, bytes(&c["revoke_agent"]), "revokeAgent");
    assert_eq!(calls::bind_referral("PINSIDER").unwrap().data, bytes(&c["bind_referral"]), "bind");
    assert_eq!(calls::referral_code_string(calls::referral_code_bytes("PINSIDER").unwrap()).as_deref(), Some("PINSIDER"));
    assert!(calls::referral_code_bytes("pinsider").is_err() && calls::referral_code_bytes("TOOLONGCODE").is_err());
}

#[test]
fn signed_legacy_transaction_matches_viem() {
    let v = vectors();
    let key = PrivateKeySigner::from_str(v["key"].as_str().unwrap()).unwrap();
    let delegator: Address = v["delegator"].as_str().unwrap().parse().unwrap();
    let signer = AgentSigner::new(key, delegator, Network::Mainnet);
    let l = &v["legacy"];
    let call = calls::Call { to: l["to"].as_str().unwrap().parse().unwrap(), data: bytes(&l["data"]) };
    let gas = GasParams { gas_price: l["gasPrice"].as_str().unwrap().parse().unwrap(), gas_limit: l["gas"].as_str().unwrap().parse().unwrap() };
    let signed = signer.sign(&call, l["nonce"].as_u64().unwrap(), gas).unwrap();
    assert_eq!(signed.raw, bytes(&l["raw"]), "raw signed transaction");
    assert_eq!(signed.hash, alloy_primitives::keccak256(&signed.raw));
}

#[test]
fn eip712_user_action_matches_popdex_sample_code() {
    let v = vectors();
    let e = &v["eip712"];
    let action = UserAction {
        targetChainId: e["targetChainId"].as_u64().unwrap(),
        to: e["to"].as_str().unwrap().parse().unwrap(),
        nonce: e["nonce"].as_u64().unwrap(),
        gasLimit: e["gasLimit"].as_u64().unwrap(),
        data: bytes(&e["data"]),
    };
    let sig_chain = e["signatureChainId"].as_u64().unwrap();
    assert_eq!(format!("{:#x}", eip712::signing_hash(&action, sig_chain)), e["signing_hash"].as_str().unwrap().to_lowercase());
    let signature = hex::decode(e["signature"].as_str().unwrap()).unwrap();
    let (raw, hash) = eip712::encode(&action, sig_chain, &signature).unwrap();
    assert_eq!(raw, bytes(&e["raw"]), "0x7f raw transaction");
    assert_eq!(format!("{hash:#x}"), e["tx_hash"].as_str().unwrap().to_lowercase());
    // typed data JSON carries the same domain and message the wallet must sign
    let td = eip712::typed_data_json(&action, sig_chain);
    assert_eq!(td["domain"]["name"], "PopDEX User Transaction");
    assert_eq!(td["message"]["nonce"], e["nonce"]);
}
