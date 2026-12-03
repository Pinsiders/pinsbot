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
