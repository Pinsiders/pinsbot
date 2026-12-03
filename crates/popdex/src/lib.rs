//! PopDEX client for Pinmaker.
//!
//! - Reads: REST under the shared per-IP weight budget, JSON-RPC (`eth_call`, receipts).
//! - Feeds: WebSocket market data (book with books5 cross-check resync, trades, ticker)
//!   and account channels (orders, fills, positions).
//! - Writes: calldata for the Order and UserConfig precompiles, signed by an agent key
//!   whose signer refuses anything but trading calls for its own account. Sending is
//!   locked unless `PINMAKER_ALLOW_SEND` names the network (see [`rpc::SendGate`]).

pub mod abi;
pub mod book;
pub mod calls;
pub mod config;
pub mod eip712;
pub mod error;
pub mod feeds;
pub mod fixed;
pub mod order_params;
pub mod receipts;
pub mod rest;
pub mod rpc;
pub mod signer;
pub mod ws;

pub use config::Network;
pub use error::Error;
