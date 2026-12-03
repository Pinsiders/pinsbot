//! Agent-key signing with a hard allowlist.
//!
//! PopDEX agents can call Order, UserConfig, Vault and Earn. Pinmaker's signer is
//! stricter: it signs only Order and UserConfig calls, only the functions the engine
//! uses, and only when the call's `account` argument is the user this key belongs to.
//! Anything else is refused before a signature exists.

use alloy_consensus::{SignableTransaction, TxEnvelope, TxLegacy};
use alloy_eips::eip2718::Encodable2718;
use alloy_primitives::{Address, B256, Bytes, TxKind, U256};
use alloy_signer::SignerSync;
use alloy_signer_local::PrivateKeySigner;
use alloy_sol_types::SolCall;

use crate::abi::{IOrder, IUserConfig};
use crate::calls::Call;
use crate::config::{Network, precompile};
use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GasParams {
    pub gas_price: u128,
    pub gas_limit: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedTx {
    pub raw: Bytes,
    pub hash: B256,
    pub nonce: u64,
}

/// What a signer may sign. PopDEX's `approveAgent` has no scope, so a safety agent is a full
/// trading agent on PopDEX's side; its cancel-only limit lives here, in the only place its key
/// is ever used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentScope {
    /// Orders and the account's leverage and position mode.
    Trading,
    /// Cancels only: cancelOrder, batchCancelOrders, cancelAllOrders.
    CancelOnly,
}

fn allowed(to: Address, selector: [u8; 4], scope: AgentScope) -> bool {
    if scope == AgentScope::CancelOnly {
        return to == precompile::ORDER
            && [IOrder::cancelOrderCall::SELECTOR, IOrder::batchCancelOrdersCall::SELECTOR, IOrder::cancelAllOrdersCall::SELECTOR].contains(&selector);
    }
    if to == precompile::ORDER {
        [
            IOrder::placeOrderCall::SELECTOR,
            IOrder::batchPlaceOrdersCall::SELECTOR,
            IOrder::cancelOrderCall::SELECTOR,
            IOrder::batchCancelOrdersCall::SELECTOR,
            IOrder::cancelAllOrdersCall::SELECTOR,
            IOrder::closeAllPositionsCall::SELECTOR,
        ]
        .contains(&selector)
    } else if to == precompile::USER_CONFIG {
        [IUserConfig::updateLeverageCall::SELECTOR, IUserConfig::updatePositionModeCall::SELECTOR].contains(&selector)
    } else {
        false
    }
}

pub struct AgentSigner {
    key: PrivateKeySigner,
    delegator: Address,
    chain_id: u64,
    scope: AgentScope,
}

impl std::fmt::Debug for AgentSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never print the key
        f.debug_struct("AgentSigner").field("agent", &self.key.address()).field("delegator", &self.delegator).field("scope", &self.scope).finish()
    }
}

impl AgentSigner {
    pub fn new(key: PrivateKeySigner, delegator: Address, network: Network) -> Self {
        Self { key, delegator, chain_id: network.chain_id(), scope: AgentScope::Trading }
    }

    /// The same signer limited to a narrower scope (a scope can only be narrowed).
    pub fn with_scope(mut self, scope: AgentScope) -> Self {
        if scope == AgentScope::CancelOnly {
            self.scope = AgentScope::CancelOnly;
        }
        self
    }

    pub fn scope(&self) -> AgentScope {
        self.scope
    }

    pub fn agent(&self) -> Address {
        self.key.address()
    }

    pub fn delegator(&self) -> Address {
        self.delegator
    }

    /// Checks the allowlist; public so callers can validate before queueing.
    pub fn check(&self, call: &Call) -> Result<()> {
        let d = &call.data;
        if d.len() < 36 {
            return Err(Error::SignerRefused("calldata too short".into()));
        }
        let selector: [u8; 4] = d[..4].try_into().expect("4 bytes");
        if !allowed(call.to, selector, self.scope) {
            let what = if self.scope == AgentScope::CancelOnly { "a cancel" } else { "a trading call" };
            return Err(Error::SignerRefused(format!("{} selector 0x{} is not {what}", call.to, alloy_primitives::hex::encode(selector))));
        }
        let mut account = [0u8; 32];
        account[12..].copy_from_slice(self.delegator.as_slice());
        if d[4..36] != account {
            return Err(Error::SignerRefused("call is for a different account".into()));
        }
        Ok(())
    }

    /// Legacy (type 0) transaction, as PopDEX's docs use for agent keys.
    pub fn sign(&self, call: &Call, nonce: u64, gas: GasParams) -> Result<SignedTx> {
        self.check(call)?;
        let tx = TxLegacy {
            chain_id: Some(self.chain_id),
            nonce,
            gas_price: gas.gas_price,
            gas_limit: gas.gas_limit,
            to: TxKind::Call(call.to),
            value: U256::ZERO,
            input: call.data.clone(),
        };
        let sig = self
            .key
            .sign_hash_sync(&tx.signature_hash())
            .map_err(|e| Error::SignerRefused(format!("signing failed: {e}")))?;
        let envelope: TxEnvelope = tx.into_signed(sig).into();
        let raw: Bytes = envelope.encoded_2718().into();
        Ok(SignedTx { hash: *envelope.tx_hash(), raw, nonce })
    }
}

/// Timestamp nonces for agent keys: current ms, bumped past the last one, and inside
/// PopDEX's window of (now - 1 h, now + 1 day).
#[derive(Debug, Default)]
pub struct NonceClock {
    last: u64,
}

impl NonceClock {
    pub fn next(&mut self, now_ms: u64) -> Result<u64> {
        let n = now_ms.max(self.last + 1);
        if n >= now_ms + 86_400_000 {
            return Err(Error::Invalid("nonce would leave PopDEX's +1 day window".into()));
        }
        self.last = n;
        Ok(n)
    }
}
