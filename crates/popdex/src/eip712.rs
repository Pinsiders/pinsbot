//! EIP-712 "UserAction" transactions (type 0x7f), used when the user's own wallet signs a
//! setup call such as approving or revoking Pinmaker's agents. The wallet shows readable
//! fields and does not need the PopDEX network added.
//!
//! Encoding: 0x7f || rlp([chainId, signatureChainId, nonce, gasLimit, to, input, yParity, r, s]),
//! tx hash = keccak256 of the full raw bytes (PopDEX docs, Send Transaction).

use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use alloy_rlp::RlpEncodable;
use alloy_sol_types::{Eip712Domain, SolStruct, eip712_domain, sol};
use serde_json::{Value, json};

use crate::error::{Error, Result};

sol! {
    #[derive(Debug, PartialEq)]
    struct UserAction {
        uint64 targetChainId;
        address to;
        uint64 nonce;
        uint64 gasLimit;
        bytes data;
    }
}

/// Recommended by PopDEX for these transactions.
pub const DEFAULT_GAS_LIMIT: u64 = 21_000;

pub fn domain(signature_chain_id: u64) -> Eip712Domain {
    eip712_domain! {
        name: "PopDEX User Transaction",
        version: "1",
        chain_id: signature_chain_id,
        verifying_contract: Address::ZERO,
    }
}

pub fn signing_hash(action: &UserAction, signature_chain_id: u64) -> B256 {
    action.eip712_signing_hash(&domain(signature_chain_id))
}

/// Typed data for the browser's `eth_signTypedData_v4`.
pub fn typed_data_json(action: &UserAction, signature_chain_id: u64) -> Value {
    json!({
        "types": {
            "EIP712Domain": [
                {"name": "name", "type": "string"},
                {"name": "version", "type": "string"},
                {"name": "chainId", "type": "uint256"},
                {"name": "verifyingContract", "type": "address"}
            ],
            "UserAction": [
                {"name": "targetChainId", "type": "uint64"},
                {"name": "to", "type": "address"},
                {"name": "nonce", "type": "uint64"},
                {"name": "gasLimit", "type": "uint64"},
                {"name": "data", "type": "bytes"}
            ]
        },
        "primaryType": "UserAction",
        "domain": {
            "name": "PopDEX User Transaction",
            "version": "1",
            "chainId": signature_chain_id,
            "verifyingContract": Address::ZERO
        },
        "message": {
            "targetChainId": action.targetChainId,
            "to": action.to,
            "nonce": action.nonce,
            "gasLimit": action.gasLimit,
            "data": action.data
        }
    })
}

#[derive(RlpEncodable)]
struct Envelope7f {
    chain_id: u64,
    signature_chain_id: u64,
    nonce: u64,
    gas_limit: u64,
    to: Address,
    input: Bytes,
    y_parity: u8,
    r: U256,
    s: U256,
}

/// secp256k1 order / 2: signatures must use the low-s form.
const HALF_N: U256 = U256::from_limbs([0xdfe92f46681b20a0, 0x5d576e7357a4501d, 0xffffffffffffffff, 0x7fffffffffffffff]);

/// Encodes a wallet's 65-byte signature (r || s || v, v in {0, 1, 27, 28}) as a 0x7f transaction.
pub fn encode(action: &UserAction, signature_chain_id: u64, signature: &[u8]) -> Result<(Bytes, B256)> {
    if signature.len() != 65 {
        return Err(Error::Invalid(format!("signature must be 65 bytes, got {}", signature.len())));
    }
    let r = U256::from_be_slice(&signature[..32]);
    let s = U256::from_be_slice(&signature[32..64]);
    let v = signature[64];
    let y_parity = match v {
        0 | 1 => v,
        27 | 28 => v - 27,
        _ => return Err(Error::Invalid(format!("bad recovery id {v}"))),
    };
    if s > HALF_N {
        return Err(Error::Invalid("signature s is not in low-s form".into()));
    }
    let env = Envelope7f {
        chain_id: action.targetChainId,
        signature_chain_id,
        nonce: action.nonce,
        gas_limit: action.gasLimit,
        to: action.to,
        input: action.data.clone(),
        y_parity,
        r,
        s,
    };
    let mut raw = vec![0x7f];
    alloy_rlp::Encodable::encode(&env, &mut raw);
    let hash = keccak256(&raw);
    Ok((raw.into(), hash))
}
