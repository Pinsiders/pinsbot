//! Decoding Order precompile events from a receipt. A mined transaction can still be a
//! rejected order: check `succeeded` and `code`. `OrderCreate.status` is the *initial*
//! status (PendingNew); the final outcome arrives on the order WebSocket channel.

use alloy_primitives::{Address, B256, Bytes};
use alloy_sol_types::SolEvent;
use serde::Deserialize;

use crate::abi::IOrder;
use crate::error::Result;

#[derive(Debug, Clone, Deserialize)]
pub struct RawLog {
    pub address: Address,
    pub topics: Vec<B256>,
    pub data: Bytes,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OrderEvent {
    Created { account: Address, symbol: u16, order_id: u128, client_id: B256, status: u8, succeeded: bool, code: u32 },
    Cancelled { account: Address, order_id: u128, client_id: B256, succeeded: bool, code: u32 },
    BatchCreated { account: Address, symbol: u16, order_ids: Vec<u128>, client_ids: Vec<B256>, ok: u8, failed: u8, succeeded: bool, code: u32 },
    BatchCancelled { account: Address, symbol: u16, order_ids: Vec<u128>, client_ids: Vec<B256>, succeeded: bool, code: u32 },
    AllCancelled { account: Address, symbol: u16, succeeded: bool, code: u32 },
    Other { topic0: Option<B256> },
}

/// The Order precompile's events in a receipt (as `eth_getTransactionReceipt` returns it),
/// decoded in order; other logs are skipped.
pub fn order_events(receipt: &serde_json::Value) -> Vec<OrderEvent> {
    let logs: Vec<RawLog> = serde_json::from_value(receipt["logs"].clone()).unwrap_or_default();
    logs.iter()
        .filter(|l| l.address == crate::config::precompile::ORDER)
        .filter_map(|l| decode(l).ok())
        .filter(|e| !matches!(e, OrderEvent::Other { .. }))
        .collect()
}

/// What a leverage change's receipt says: the leverage set, whether PopDEX took it, its code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeverageOutcome {
    pub leverage: u8,
    pub succeeded: bool,
    pub code: u32,
}

/// The UserConfig precompile's `LeverageUpdated` in a receipt, if there is one.
pub fn leverage_outcome(receipt: &serde_json::Value) -> Option<LeverageOutcome> {
    let logs: Vec<RawLog> = serde_json::from_value(receipt["logs"].clone()).unwrap_or_default();
    logs.iter()
        .filter(|l| l.address == crate::config::precompile::USER_CONFIG)
        .filter(|l| l.topics.first() == Some(&crate::abi::IUserConfig::LeverageUpdated::SIGNATURE_HASH))
        .find_map(|l| crate::abi::IUserConfig::LeverageUpdated::decode_raw_log(l.topics.iter().copied(), &l.data).ok())
        .map(|e| LeverageOutcome { leverage: e.newLeverage, succeeded: e.succeeded, code: e.code })
}

pub fn decode(log: &RawLog) -> Result<OrderEvent> {
    let t0 = log.topics.first().copied();
    let ev = match t0 {
        Some(t) if t == IOrder::OrderCreate::SIGNATURE_HASH => {
            let e = IOrder::OrderCreate::decode_raw_log(log.topics.iter().copied(), &log.data)?;
            OrderEvent::Created {
                account: e.account,
                symbol: e.symbol,
                order_id: e.orderId,
                client_id: e.clientOid,
                status: e.status,
                succeeded: e.succeeded,
                code: e.code,
            }
        }
        Some(t) if t == IOrder::OrderCancel::SIGNATURE_HASH => {
            let e = IOrder::OrderCancel::decode_raw_log(log.topics.iter().copied(), &log.data)?;
            OrderEvent::Cancelled { account: e.account, order_id: e.orderId, client_id: e.clientOid, succeeded: e.succeeded, code: e.code }
        }
        Some(t) if t == IOrder::OrderBatchCreate::SIGNATURE_HASH => {
            let e = IOrder::OrderBatchCreate::decode_raw_log(log.topics.iter().copied(), &log.data)?;
            OrderEvent::BatchCreated {
                account: e.account,
                symbol: e.symbol,
                order_ids: e.orderIds,
                client_ids: e.clientOids,
                ok: e.succeededCount,
                failed: e.failedCount,
                succeeded: e.succeeded,
                code: e.code,
            }
        }
        Some(t) if t == IOrder::OrderBatchCancel::SIGNATURE_HASH => {
            let e = IOrder::OrderBatchCancel::decode_raw_log(log.topics.iter().copied(), &log.data)?;
            OrderEvent::BatchCancelled {
                account: e.account,
                symbol: e.symbol,
                order_ids: e.orderIds,
                client_ids: e.clientOids,
                succeeded: e.succeeded,
                code: e.code,
            }
        }
        Some(t) if t == IOrder::OrderAllCancel::SIGNATURE_HASH => {
            let e = IOrder::OrderAllCancel::decode_raw_log(log.topics.iter().copied(), &log.data)?;
            OrderEvent::AllCancelled { account: e.account, symbol: e.symbolId, succeeded: e.succeeded, code: e.code }
        }
        other => OrderEvent::Other { topic0: other },
    };
    Ok(ev)
}

#[cfg(test)]
mod tests {
    use alloy_primitives::{B256, I256, address};
    use serde_json::json;

    use super::*;

    fn receipt_with(succeeded: bool, code: u32) -> serde_json::Value {
        let ev = IOrder::OrderCreate {
            account: address!("0x00000000000000000000000000000000000000aa"),
            symbol: 20000,
            orderId: 42,
            clientOid: B256::ZERO,
            price: I256::ZERO,
            qty: I256::ZERO,
            borrowAmount: I256::ZERO,
            status: 0,
            succeeded,
            code,
        };
        let data = ev.encode_log_data();
        let topics: Vec<String> = data.topics().iter().map(|t| format!("{t}")).collect();
        json!({"status": "0x1", "logs": [
            {"address": "0x0000000000000000000000000000000000000001", "topics": [format!("{}", B256::ZERO)], "data": "0x"},
            {"address": format!("{}", crate::config::precompile::ORDER), "topics": topics, "data": format!("0x{}", hex_of(&data.data))}
        ]})
    }

    fn hex_of(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    fn leverage_receipt(leverage: u8, succeeded: bool, code: u32) -> serde_json::Value {
        let ev = crate::abi::IUserConfig::LeverageUpdated {
            account: address!("0x00000000000000000000000000000000000000aa"),
            category: 2,
            symbolId: 20002,
            tokenAddress: Address::ZERO,
            newLeverage: leverage,
            succeeded,
            code,
        };
        let data = ev.encode_log_data();
        let topics: Vec<String> = data.topics().iter().map(|t| format!("{t}")).collect();
        json!({"status": "0x1", "logs": [
            {"address": format!("{}", crate::config::precompile::USER_CONFIG), "topics": topics, "data": format!("0x{}", hex_of(&data.data))}
        ]})
    }

    #[test]
    fn a_receipt_says_whether_the_leverage_changed() {
        assert_eq!(leverage_outcome(&leverage_receipt(10, true, 0)), Some(LeverageOutcome { leverage: 10, succeeded: true, code: 0 }));
        assert_eq!(
            leverage_outcome(&leverage_receipt(1, false, 4001)),
            Some(LeverageOutcome { leverage: 1, succeeded: false, code: 4001 }),
            "a mined transaction can still be a refused change"
        );
        assert_eq!(leverage_outcome(&receipt_with(true, 0)), None, "an order's receipt has no leverage event");
    }

    #[test]
    fn a_receipt_says_whether_the_order_was_taken() {
        let ok = order_events(&receipt_with(true, 0));
        assert!(matches!(ok[..], [OrderEvent::Created { order_id: 42, succeeded: true, .. }]), "{ok:?}");
        let refused = order_events(&receipt_with(false, 3010));
        assert!(
            matches!(refused[..], [OrderEvent::Created { succeeded: false, code: 3010, .. }]),
            "a mined transaction can still be a refused order: {refused:?}"
        );
        assert!(order_events(&json!({"status": "0x1"})).is_empty());
    }
}
