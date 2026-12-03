//! Networks and fixed system-contract addresses (PopDEX docs, verified 2026-11-23).

use alloy_primitives::{Address, address};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Network {
    Mainnet,
    Testnet,
}

impl Network {
    pub fn chain_id(self) -> u64 {
        match self {
            Self::Mainnet => 2184,
            Self::Testnet => 34952,
        }
    }
    pub fn rest_url(self) -> &'static str {
        match self {
            Self::Mainnet => "https://api.popdex.xyz",
            Self::Testnet => "https://testnet-api.popdex.xyz",
        }
    }
    pub fn ws_url(self) -> &'static str {
        match self {
            Self::Mainnet => "wss://ws.popdex.xyz/v1/ws/public",
            Self::Testnet => "wss://testnet-ws.popdex.xyz/v1/ws/public",
        }
    }
    pub fn rpc_url(self) -> &'static str {
        match self {
            Self::Mainnet => "https://api.popdex.xyz/api/v1/web3/rpc",
            Self::Testnet => "https://testnet-api.popdex.xyz/api/v1/web3/rpc",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Mainnet => "mainnet",
            Self::Testnet => "testnet",
        }
    }
}

/// System contracts at fixed addresses (precompiles). These never change.
pub mod precompile {
    use super::*;
    pub const ORDER: Address = address!("0x0000000000000000000000000000000000001000");
    pub const TOKEN: Address = address!("0x0000000000000000000000000000000000001003");
    pub const ACCOUNT: Address = address!("0x0000000000000000000000000000000000001008");
    pub const USER_CONFIG: Address = address!("0x0000000000000000000000000000000000001009");
    pub const VAULT: Address = address!("0x000000000000000000000000000000000000100e");
    pub const TOKEN_BRIDGE: Address = address!("0x000000000000000000000000000000000000100f");
    pub const REFERRAL: Address = address!("0x0000000000000000000000000000000000001011");
    pub const BUILDER: Address = address!("0x0000000000000000000000000000000000001012");
    pub const MEGAPOP: Address = address!("0x0000000000000000000000000000000000001013");
}
