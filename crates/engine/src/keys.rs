//! Agent keys: generated here, sealed before they reach the store, opened only to sign.

use alloy_primitives::Address;
use alloy_signer_local::PrivateKeySigner;
use pinmaker_popdex::Network;
use pinmaker_popdex::signer::{AgentScope, AgentSigner};
use pinmaker_store::{AgentRecord, AgentRole, AgentStatus, MasterKey};
use zeroize::Zeroizing;

use crate::{Error, Result};

/// A fresh agent key for `wallet`, sealed under the master key, status Pending until
/// PopDEX shows the user's approval.
pub fn generate_agent(master: &MasterKey, wallet: &str, role: AgentRole, expires_at_ms: i64, now_ms: i64) -> Result<AgentRecord> {
    let key = PrivateKeySigner::random();
    let address = format!("{:#x}", key.address());
    let secret = Zeroizing::new(key.to_bytes().0);
    let aad = pinmaker_store::crypto::agent_aad(wallet, &address, role.as_str());
    let sealed = master.seal(secret.as_ref(), &aad)?;
    Ok(AgentRecord { address, wallet: wallet.to_string(), role, status: AgentStatus::Pending, sealed, expires_at_ms, created_ms: now_ms, updated_ms: now_ms })
}

/// Opens a sealed agent key into a signer bound to its own wallet. A safety agent's signer
/// can only cancel.
pub fn load_signer(master: &MasterKey, rec: &AgentRecord, network: Network) -> Result<AgentSigner> {
    let secret = master.open(&rec.sealed, &rec.aad())?;
    let key = PrivateKeySigner::from_slice(&secret).map_err(|e| Error::Invalid(format!("sealed key is not a secp256k1 key: {e}")))?;
    if format!("{:#x}", key.address()) != rec.address {
        return Err(Error::Invalid("sealed key does not match its agent address".into()));
    }
    let delegator: Address = rec.wallet.parse().map_err(|_| Error::Invalid(format!("bad wallet {}", rec.wallet)))?;
    let signer = AgentSigner::new(key, delegator, network);
    Ok(match rec.role {
        AgentRole::Trading => signer,
        AgentRole::Safety => signer.with_scope(AgentScope::CancelOnly),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_open_into_a_signer_for_their_own_wallet() {
        let mk = MasterKey::from_hex(&"42".repeat(32)).unwrap();
        let w = "0x70997970c51812dc3a010c7d01b50e0d17dc79c8";
        let rec = generate_agent(&mk, w, AgentRole::Trading, 10, 1).unwrap();
        let s = load_signer(&mk, &rec, Network::Testnet).unwrap();
        assert_eq!(format!("{:#x}", s.agent()), rec.address);
        assert_eq!(format!("{:#x}", s.delegator()), w);
        // the role is part of the sealed data: the same bytes do not open as a safety key
        let mut wrong = rec.clone();
        wrong.role = AgentRole::Safety;
        assert!(load_signer(&mk, &wrong, Network::Testnet).is_err());
        let safety = generate_agent(&mk, w, AgentRole::Safety, 10, 1).unwrap();
        assert_eq!(load_signer(&mk, &safety, Network::Testnet).unwrap().scope(), AgentScope::CancelOnly, "safety keys can only cancel");
        assert_eq!(s.scope(), AgentScope::Trading);
        let other = generate_agent(&mk, w, AgentRole::Trading, 10, 1).unwrap();
        assert_ne!(other.address, rec.address);
    }
}
