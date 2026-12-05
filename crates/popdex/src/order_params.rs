//! The `orderParams` bytes32: one option per byte (PopDEX Order precompile docs).
//! Byte 0 is the leftmost byte of the hex string. Unused bytes must be zero, and each
//! function accepts only some bytes, so packing refuses anything else.

use crate::error::{Error, Result};

pub mod category {
    pub const SPOT: u8 = 0;
    pub const MARGIN: u8 = 1;
    pub const FUTURES: u8 = 2;
}
pub mod order_type {
    pub const LIMIT: u8 = 0;
    pub const MARKET: u8 = 1;
    pub const PLAN: u8 = 2;
    pub const TPSL: u8 = 3;
}
pub mod side {
    pub const BUY: u8 = 0;
    pub const SELL: u8 = 1;
}
pub mod tif {
    pub const DEFAULT: u8 = 0;
    pub const GTC: u8 = 1;
    pub const IOC: u8 = 2;
    pub const FOK: u8 = 3;
    pub const POST_ONLY: u8 = 4;
}
pub mod stp {
    pub const NONE: u8 = 0;
    pub const CANCEL_TAKER: u8 = 1;
    pub const CANCEL_MAKER: u8 = 2;
    pub const CANCEL_BOTH: u8 = 3;
    pub const DECREMENT: u8 = 4;
}
/// What `qty` counts (byte 4): base units, or the quote token (USDT) for an order sized in USD.
pub mod market_unit {
    pub const BASE: u8 = 0;
    pub const QUOTE: u8 = 1;
}
pub mod trigger_price {
    pub const LAST: u8 = 0;
    pub const MARK: u8 = 1;
    pub const INDEX: u8 = 2;
}
pub mod exec_type {
    pub const LIMIT: u8 = 0;
    pub const MARKET: u8 = 1;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Function {
    PlaceOrder,
    PlaceOrderWithTpsl,
    PlaceTriggerOrder,
    PlaceTriggerOrderWithTpsl,
    PlaceTpslOrder,
    /// Same bytes as `placeOrder` (the docs list `batchPlaceOrders` with byte 8).
    BatchPlaceOrders,
}

impl Function {
    fn allowed(self, byte: usize) -> bool {
        match self {
            Self::PlaceOrder | Self::BatchPlaceOrders => byte <= 9,
            Self::PlaceOrderWithTpsl => byte <= 9 || (18..=22).contains(&byte),
            Self::PlaceTriggerOrder => [0, 1, 2, 4, 6, 7, 8, 9, 16, 17].contains(&byte),
            Self::PlaceTriggerOrderWithTpsl => [0, 1, 2, 4, 7, 8, 9].contains(&byte) || (16..=22).contains(&byte),
            Self::PlaceTpslOrder => [0, 1, 2, 4, 7, 8, 9].contains(&byte) || (18..=22).contains(&byte),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OrderParams {
    pub category: u8,
    pub order_type: u8,
    pub side: u8,
    pub time_in_force: u8,
    pub market_unit: u8,
    pub bbo: u8,
    pub reduce_only: bool,
    pub position_side: u8,
    pub margin_mode: u8,
    pub stp_mode: u8,
    pub plan_trigger_price_type: u8,
    pub plan_execute_order_type: u8,
    pub tp_trigger_price_type: u8,
    pub tp_execute_order_type: u8,
    pub sl_trigger_price_type: u8,
    pub sl_execute_order_type: u8,
    pub full_position_tpsl: bool,
}

impl OrderParams {
    /// Futures, limit, post-only, cross margin, one-way, STP none.
    pub fn post_only(side_: u8) -> Self {
        Self { category: category::FUTURES, order_type: order_type::LIMIT, side: side_, time_in_force: tif::POST_ONLY, ..Default::default() }
    }

    /// Futures limit order that rests until it fills (GTC: right for a limit, where a market
    /// order takes Default), optionally reduce-only (a take-profit close).
    pub fn limit(side_: u8, reduce_only: bool) -> Self {
        Self { category: category::FUTURES, order_type: order_type::LIMIT, side: side_, time_in_force: tif::GTC, reduce_only, ..Default::default() }
    }

    /// Futures market order that may open or add to a position, cancelling our own resting
    /// orders it would hit.
    pub fn market(side_: u8) -> Self {
        Self { reduce_only: false, ..Self::reduce_only_market(side_) }
    }

    /// Futures market order, reduce-only, cancelling our own resting orders it would hit.
    pub fn reduce_only_market(side_: u8) -> Self {
        Self {
            category: category::FUTURES,
            order_type: order_type::MARKET,
            side: side_,
            // Default (0), as PopDEX's own app sends market orders: GTC on a market order is
            // refused by the matching engine ("[10402] Operation not supported", testnet 2026-12-04)
            time_in_force: tif::DEFAULT,
            reduce_only: true,
            stp_mode: stp::CANCEL_MAKER,
            ..Default::default()
        }
    }

    pub fn pack(&self, f: Function) -> Result<[u8; 32]> {
        let fields: [(usize, u8); 17] = [
            (0, self.category),
            (1, self.order_type),
            (2, self.side),
            (3, self.time_in_force),
            (4, self.market_unit),
            (5, self.bbo),
            (6, u8::from(self.reduce_only)),
            (7, self.position_side),
            (8, self.margin_mode),
            (9, self.stp_mode),
            (16, self.plan_trigger_price_type),
            (17, self.plan_execute_order_type),
            (18, self.tp_trigger_price_type),
            (19, self.tp_execute_order_type),
            (20, self.sl_trigger_price_type),
            (21, self.sl_execute_order_type),
            (22, u8::from(self.full_position_tpsl)),
        ];
        let mut out = [0u8; 32];
        for (byte, value) in fields {
            if value != 0 && !f.allowed(byte) {
                return Err(Error::Invalid(format!("orderParams byte {byte} must be zero for {f:?}")));
            }
            out[byte] = value;
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(b: [u8; 32]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn docs_test_vectors() {
        // Futures / Limit / Buy / GTC / BaseToken for placeOrder
        let v1 = OrderParams { category: 2, order_type: 0, side: 0, time_in_force: 1, ..Default::default() };
        assert_eq!(hex(v1.pack(Function::PlaceOrder).unwrap()), format!("02000001{}", "0".repeat(56)));
        // Futures / Market / Buy / GTC with TP and SL on mark price, market execution
        let v2 = OrderParams {
            category: 2,
            order_type: 1,
            side: 0,
            time_in_force: 1,
            tp_trigger_price_type: 1,
            tp_execute_order_type: 1,
            sl_trigger_price_type: 1,
            sl_execute_order_type: 1,
            ..Default::default()
        };
        assert_eq!(hex(v2.pack(Function::PlaceOrderWithTpsl).unwrap()), format!("0201000100000000{}01010101{}", "0".repeat(20), "0".repeat(20)));
    }

    #[test]
    fn refuses_bytes_a_function_does_not_accept() {
        let tpsl = OrderParams { tp_trigger_price_type: 1, ..OrderParams::post_only(side::BUY) };
        assert!(tpsl.pack(Function::PlaceOrder).is_err());
        assert!(OrderParams::reduce_only_market(side::SELL).pack(Function::PlaceTpslOrder).is_err());
        assert_eq!(OrderParams::post_only(side::SELL).pack(Function::BatchPlaceOrders).unwrap()[..4], [2, 0, 1, 4]);
        assert_eq!(
            OrderParams::reduce_only_market(side::BUY).pack(Function::PlaceOrder).unwrap()[..10],
            [2, 1, 0, 0, 0, 0, 1, 0, 0, 2],
            "market orders: time in force Default"
        );
        // a limit rests until it fills (GTC), and a take-profit close is reduce-only
        assert_eq!(OrderParams::limit(side::BUY, false).pack(Function::PlaceOrder).unwrap()[..10], [2, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(OrderParams::limit(side::SELL, true).pack(Function::PlaceOrder).unwrap()[..10], [2, 0, 1, 1, 0, 0, 1, 0, 0, 0]);
        // the opening market order differs from the exit only in the reduce-only byte
        assert_eq!(OrderParams::market(side::SELL).pack(Function::PlaceOrder).unwrap()[..10], [2, 1, 1, 0, 0, 0, 0, 0, 0, 2]);
    }
}
