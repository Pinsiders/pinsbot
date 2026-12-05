//! Calldata for the calls PINS makes. Agent-signed: batch place (post-only), batch
//! cancel, cancel all, market orders (with an optional Builder fee), leverage. Wallet-signed
//! setup calls (approve, revoke and rotate agents; authorize and revoke the Builder fee) are
//! built here too but never go through the agent signer.

use alloy_primitives::{Address, B64, B256, Bytes, U256};
use alloy_sol_types::SolCall;

use crate::abi::{
    BatchPlaceOrderItem, IAccount, IBuilder, IOrder, IReferral, IUserConfig, OptionalBool, OptionalCategory, OptionalOrderCategory, UpdateLeverageRequest,
};
use crate::config::precompile;
use crate::error::{Error, Result};
use crate::fixed::{dec_to_u256, f64_to_u256};
use crate::order_params::{Function, OrderParams, category, side};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub to: Address,
    pub data: Bytes,
}

/// A Builder fee on an order: the Builder's address and the rate it charges on each fill, as
/// an 18-decimal fraction (1e15 = 0.1%). The rate must be at or below the cap the user's
/// main wallet granted with `authorizeBuilder`; PopDEX refuses the order otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuilderFee {
    pub builder: Address,
    pub rate: U256,
}

fn builder_args(fee: Option<BuilderFee>) -> (Address, U256) {
    fee.map_or((Address::ZERO, U256::ZERO), |f| (f.builder, f.rate))
}

/// What the client needs to know about a market to encode orders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarketRef {
    pub symbol_id: u16,
    pub price_decimals: usize,
    pub qty_decimals: usize,
}

/// One resting quote to place.
#[derive(Debug, Clone, PartialEq)]
pub struct NewQuote {
    pub client_id: B256,
    /// +1 bid, -1 ask
    pub side: i8,
    pub px: f64,
    pub sz: f64,
}

/// `clientOrderId`: raw ASCII right-padded with zeros, at most 32 of `0-9 a-z A-Z - + , _ #`.
pub fn client_order_id(s: &str) -> Result<B256> {
    if s.is_empty() || s.len() > 32 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-+,_#".contains(&b)) {
        return Err(Error::Invalid(format!("invalid clientOrderId {s:?}")));
    }
    let mut out = [0u8; 32];
    out[..s.len()].copy_from_slice(s.as_bytes());
    Ok(B256::from(out))
}

fn bytes32_ascii(s: &str) -> Result<B256> {
    if s.len() > 32 || !s.is_ascii() {
        return Err(Error::Invalid(format!("name must be ASCII, at most 32 bytes: {s:?}")));
    }
    let mut out = [0u8; 32];
    out[..s.len()].copy_from_slice(s.as_bytes());
    Ok(B256::from(out))
}

fn side_byte(s: i8) -> Result<u8> {
    match s {
        1 => Ok(side::BUY),
        -1 => Ok(side::SELL),
        _ => Err(Error::Invalid(format!("side must be +1 or -1, got {s}"))),
    }
}

/// Post-only quotes for one market in one transaction (`batchPlaceOrders`, V1: one symbol),
/// each with the Builder fee `fee`. A post-only order never takes: PopDEX cancels one that
/// would trade at once (`PostOnlyWouldTrade`), so it can never match another order of ours.
pub fn batch_place_post_only(account: Address, m: &MarketRef, quotes: &[NewQuote], fee: Option<BuilderFee>) -> Result<Call> {
    if quotes.is_empty() {
        return Err(Error::Invalid("no quotes to place".into()));
    }
    let (builder, builder_fee_rate) = builder_args(fee);
    let items = quotes
        .iter()
        .map(|q| {
            Ok(BatchPlaceOrderItem {
                clientOrderId: q.client_id,
                orderParams: OrderParams::post_only(side_byte(q.side)?).pack(Function::BatchPlaceOrders)?.into(),
                price: f64_to_u256(q.px, m.price_decimals)?,
                qty: f64_to_u256(q.sz, m.qty_decimals)?,
                slippage: U256::ZERO,
                builder,
                builderFeeRate: builder_fee_rate,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let data = IOrder::batchPlaceOrdersCall { account, category: category::FUTURES, symbolId: m.symbol_id, items }.abi_encode();
    Ok(Call { to: precompile::ORDER, data: data.into() })
}

/// A post-only order at `price` for `qty` (`placeOrder`), with the Builder fee `fee`: it rests
/// on the book and never takes; PopDEX cancels one that would trade at once
/// (`PostOnlyWouldTrade`). One transaction a quote: PopDEX's RPC refuses `batchPlaceOrders`
/// ("-32007 Method temporarily disabled", testnet, 2026-12-05).
pub fn post_only_order(account: Address, m: &MarketRef, client_id: B256, side_: i8, qty: f64, price: f64, fee: Option<BuilderFee>) -> Result<Call> {
    let (builder, builder_fee_rate) = builder_args(fee);
    let data = IOrder::placeOrderCall {
        account,
        clientOrderId: client_id,
        symbolId: m.symbol_id,
        orderParams: OrderParams::post_only(side_byte(side_)?).pack(Function::PlaceOrder)?.into(),
        price: f64_to_u256(price, m.price_decimals)?,
        qty: f64_to_u256(qty, m.qty_decimals)?,
        slippage: U256::ZERO,
        builder,
        builderFeeRate: builder_fee_rate,
    }
    .abi_encode();
    Ok(Call { to: precompile::ORDER, data: data.into() })
}

/// Cancel one order (`cancelOrder`): by PopDEX's order id, or with an id of 0 by the client id
/// we gave it.
pub fn cancel_order(account: Address, order_id: u128, client_id: B256) -> Call {
    let data = IOrder::cancelOrderCall { account, orderId: order_id, clientOrderId: client_id }.abi_encode();
    Call { to: precompile::ORDER, data: data.into() }
}

/// Cancel orders in one market by PopDEX's order ids (`batchCancelOrders`).
pub fn batch_cancel_by_order_id(account: Address, symbol_id: u16, order_ids: &[u128]) -> Result<Call> {
    if order_ids.is_empty() {
        return Err(Error::Invalid("no orders to cancel".into()));
    }
    let data = IOrder::batchCancelOrdersCall { account, symbolId: symbol_id, orderIds: order_ids.to_vec(), clientOrderIds: vec![] }.abi_encode();
    Ok(Call { to: precompile::ORDER, data: data.into() })
}

/// Cancel our quotes in one market by the client ids we gave them (`batchCancelOrders`).
pub fn batch_cancel_by_client_id(account: Address, symbol_id: u16, client_ids: &[B256]) -> Result<Call> {
    if client_ids.is_empty() {
        return Err(Error::Invalid("no orders to cancel".into()));
    }
    let data = IOrder::batchCancelOrdersCall { account, symbolId: symbol_id, orderIds: vec![], clientOrderIds: client_ids.to_vec() }.abi_encode();
    Ok(Call { to: precompile::ORDER, data: data.into() })
}

/// Cancel every active futures order; `symbol_id = 0` means every market (one tx).
pub fn cancel_all(account: Address, symbol_id: u16) -> Call {
    let data = IOrder::cancelAllOrdersCall {
        account,
        symbolId: symbol_id,
        category: OptionalCategory { isSome: true, value: category::FUTURES },
        orderCategory: OptionalOrderCategory { isSome: false, value: 0 },
        isFullPositionTpsl: OptionalBool { isSome: false, value: false },
    }
    .abi_encode();
    Call { to: precompile::ORDER, data: data.into() }
}

/// A market order that may open a position (a trade the user asked for), with a slippage cap
/// (e.g. "0.01" = 1%) and the self-trade mode `stp` (byte 9; `stp::CANCEL_MAKER` cancels the
/// account's own resting order instead of trading with it, `stp::NONE` leaves the byte 0).
#[allow(clippy::too_many_arguments)]
pub fn market_order(account: Address, m: &MarketRef, client_id: B256, side_: i8, qty: f64, slippage: &str, fee: Option<BuilderFee>, stp: u8) -> Result<Call> {
    let (builder, builder_fee_rate) = builder_args(fee);
    let data = IOrder::placeOrderCall {
        account,
        clientOrderId: client_id,
        symbolId: m.symbol_id,
        orderParams: OrderParams { stp_mode: stp, ..OrderParams::market(side_byte(side_)?) }.pack(Function::PlaceOrder)?.into(),
        price: U256::ZERO,
        qty: f64_to_u256(qty, m.qty_decimals)?,
        slippage: dec_to_u256(slippage)?,
        builder,
        builderFeeRate: builder_fee_rate,
    }
    .abi_encode();
    Ok(Call { to: precompile::ORDER, data: data.into() })
}

/// A market order sized in USD (`marketUnit` = quote): PopDEX turns `usd` into a quantity at
/// its own price, so the order needs no price from here. `usd` is rounded to the cent.
pub fn market_order_usd(account: Address, m: &MarketRef, client_id: B256, side_: i8, usd: f64, slippage: &str, fee: Option<BuilderFee>) -> Result<Call> {
    let (builder, builder_fee_rate) = builder_args(fee);
    let params = OrderParams { market_unit: crate::order_params::market_unit::QUOTE, ..OrderParams::market(side_byte(side_)?) };
    let data = IOrder::placeOrderCall {
        account,
        clientOrderId: client_id,
        symbolId: m.symbol_id,
        orderParams: params.pack(Function::PlaceOrder)?.into(),
        price: U256::ZERO,
        qty: f64_to_u256((usd * 100.0).floor() / 100.0, 2)?,
        slippage: dec_to_u256(slippage)?,
        builder,
        builderFeeRate: builder_fee_rate,
    }
    .abi_encode();
    Ok(Call { to: precompile::ORDER, data: data.into() })
}

/// A limit order at `price` for `qty`, resting until it fills (GTC); `reduce_only` makes it a
/// take-profit close that can only shrink the position. The self-trade mode `stp` as for
/// [`market_order`]. No slippage: the price is the limit.
#[allow(clippy::too_many_arguments)]
pub fn limit_order(
    account: Address,
    m: &MarketRef,
    client_id: B256,
    side_: i8,
    qty: f64,
    price: f64,
    reduce_only: bool,
    fee: Option<BuilderFee>,
    stp: u8,
) -> Result<Call> {
    let (builder, builder_fee_rate) = builder_args(fee);
    let data = IOrder::placeOrderCall {
        account,
        clientOrderId: client_id,
        symbolId: m.symbol_id,
        orderParams: OrderParams { stp_mode: stp, ..OrderParams::limit(side_byte(side_)?, reduce_only) }.pack(Function::PlaceOrder)?.into(),
        price: f64_to_u256(price, m.price_decimals)?,
        qty: f64_to_u256(qty, m.qty_decimals)?,
        slippage: U256::ZERO,
        builder,
        builderFeeRate: builder_fee_rate,
    }
    .abi_encode();
    Ok(Call { to: precompile::ORDER, data: data.into() })
}

/// Emergency exit: reduce-only market order with a slippage cap (e.g. "0.01" = 1%) and the
/// self-trade mode `stp`, as for [`market_order`].
#[allow(clippy::too_many_arguments)]
pub fn reduce_only_market(
    account: Address,
    m: &MarketRef,
    client_id: B256,
    side_: i8,
    qty: f64,
    slippage: &str,
    fee: Option<BuilderFee>,
    stp: u8,
) -> Result<Call> {
    let (builder, builder_fee_rate) = builder_args(fee);
    let data = IOrder::placeOrderCall {
        account,
        clientOrderId: client_id,
        symbolId: m.symbol_id,
        orderParams: OrderParams { stp_mode: stp, ..OrderParams::reduce_only_market(side_byte(side_)?) }.pack(Function::PlaceOrder)?.into(),
        price: U256::ZERO,
        qty: f64_to_u256(qty, m.qty_decimals)?,
        slippage: dec_to_u256(slippage)?,
        builder,
        builderFeeRate: builder_fee_rate,
    }
    .abi_encode();
    Ok(Call { to: precompile::ORDER, data: data.into() })
}

pub fn update_leverage(account: Address, symbol_id: u16, leverage: u8) -> Call {
    let data = IUserConfig::updateLeverageCall {
        account,
        request: UpdateLeverageRequest { newLeverage: leverage, symbolId: symbol_id, tokenAddress: Address::ZERO, category: category::FUTURES },
    }
    .abi_encode();
    Call { to: precompile::USER_CONFIG, data: data.into() }
}

/// Wallet-signed: authorize a trade-only agent for `delegator` (single account, not global).
pub fn approve_agent(agent: Address, delegator: Address, name: &str, expires_at_ms: u64, initial_nonce: u64) -> Result<Call> {
    let data =
        IAccount::approveAgentCall { agent, delegator, name: bytes32_ascii(name)?, expiresAt: expires_at_ms, initialNonce: initial_nonce, isGlobal: false }
            .abi_encode();
    Ok(Call { to: precompile::ACCOUNT, data: data.into() })
}

pub fn revoke_agent(agent: Address) -> Call {
    Call { to: precompile::ACCOUNT, data: IAccount::revokeAgentCall { agent }.abi_encode().into() }
}

pub fn replace_agent(old_agent: Address, new_agent: Address, expires_at_ms: u64, initial_nonce: u64) -> Call {
    let data = IAccount::replaceAgentCall { oldAgent: old_agent, newAgent: new_agent, expiresAt: expires_at_ms, initialNonce: initial_nonce }.abi_encode();
    Call { to: precompile::ACCOUNT, data: data.into() }
}

/// Wallet-signed: set this account's agent to expire at `new_expires_at_ms` (renewal).
pub fn update_agent_expiration(agent: Address, new_expires_at_ms: u64) -> Call {
    Call { to: precompile::ACCOUNT, data: IAccount::updateAgentExpirationCall { agent, newExpiresAt: new_expires_at_ms }.abi_encode().into() }
}

/// The smallest spot cap PopDEX accepts: it refuses 0 ("spotMaxFeeRate must be in
/// [0.000000000000000001, 0.01]"), so 1e-18, effectively nothing. PINS places no spot orders.
pub const MIN_SPOT_FEE_RATE: U256 = U256::from_limbs([1, 0, 0, 0]);

/// Wallet-signed: let `builder` charge at most `futures_max_fee_rate` (18-decimal fraction)
/// on this account's futures orders, and PopDEX's minimum on spot.
pub fn authorize_builder(builder: Address, futures_max_fee_rate: U256) -> Call {
    let data = IBuilder::authorizeBuilderCall { builder, spotMaxFeeRate: MIN_SPOT_FEE_RATE, futuresMaxFeeRate: futures_max_fee_rate }.abi_encode();
    Call { to: precompile::BUILDER, data: data.into() }
}

/// Wallet-signed: stop `builder` from charging fees on new orders.
pub fn revoke_builder(builder: Address) -> Call {
    Call { to: precompile::BUILDER, data: IBuilder::revokeBuilderCall { builder }.abi_encode().into() }
}

/// Referral code as PopDEX stores it: `^[0-9A-Z]{1,8}$`, ASCII, right-padded to 8 bytes.
pub fn referral_code_bytes(code: &str) -> Result<B64> {
    if code.is_empty() || code.len() > 8 || !code.bytes().all(|b| b.is_ascii_digit() || b.is_ascii_uppercase()) {
        return Err(Error::Invalid(format!("referral code must match ^[0-9A-Z]{{1,8}}$: {code:?}")));
    }
    let mut out = [0u8; 8];
    out[..code.len()].copy_from_slice(code.as_bytes());
    Ok(B64::from(out))
}

/// The plain code from its `bytes8` form; `None` for bytes8(0) (not bound).
pub fn referral_code_string(b: B64) -> Option<String> {
    let s: String = b.iter().take_while(|&&c| c != 0).map(|&c| c as char).collect();
    (!s.is_empty()).then_some(s)
}

/// Wallet-signed: bind the caller's account to a referral code (once, permanent).
pub fn bind_referral(code: &str) -> Result<Call> {
    let data = IReferral::bindCall { code: referral_code_bytes(code)? }.abi_encode();
    Ok(Call { to: precompile::REFERRAL, data: data.into() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fee_authorization_caps_spot_at_popdex_minimum() {
        let builder: Address = "0x00000000000000000000000000000000000000b1".parse().unwrap();
        let call = authorize_builder(builder, U256::from(1_000_000_000_000_000u64));
        assert_eq!(call.to, precompile::BUILDER);
        let d = &call.data[..];
        assert_eq!(d.len(), 4 + 3 * 32);
        let word = |i: usize| U256::from_be_slice(&d[4 + 32 * i..4 + 32 * (i + 1)]);
        assert_eq!(word(0), U256::from_be_slice(builder.as_slice()));
        assert_eq!(word(1), U256::from(1u8), "PopDEX refuses a spot cap of 0; 1e-18 is its minimum");
        assert_eq!(word(2), U256::from(1_000_000_000_000_000u64), "0.1% on futures");
    }

    #[test]
    fn the_self_trade_byte_follows_the_setting() {
        use crate::order_params::stp;
        let m = MarketRef { symbol_id: 20000, price_decimals: 1, qty_decimals: 4 };
        let params = |c: Call| c.data[4 + 3 * 32..4 + 4 * 32].to_vec();
        let with = params(market_order(Address::ZERO, &m, B256::ZERO, 1, 0.001, "0.01", None, stp::CANCEL_MAKER).unwrap());
        let without = params(market_order(Address::ZERO, &m, B256::ZERO, 1, 0.001, "0.01", None, stp::NONE).unwrap());
        assert_eq!((with[9], without[9]), (stp::CANCEL_MAKER, 0));
        assert_eq!(with[..9], without[..9], "nothing else changes");
        let close = params(reduce_only_market(Address::ZERO, &m, B256::ZERO, -1, 0.001, "0.01", None, stp::NONE).unwrap());
        assert_eq!((close[6], close[9]), (1, 0), "reduce-only, and no self-trade byte");
    }

    #[test]
    fn a_limit_order_carries_its_price_and_size() {
        use alloy_sol_types::SolCall;
        let m = MarketRef { symbol_id: 20000, price_decimals: 1, qty_decimals: 4 };
        let fee = BuilderFee { builder: Address::repeat_byte(7), rate: U256::from(1_000_000_000_000_000u64) };
        let c = limit_order(Address::ZERO, &m, B256::ZERO, 1, 0.0083, 60_000.5, false, Some(fee), crate::order_params::stp::NONE).unwrap();
        let call = IOrder::placeOrderCall::abi_decode(&c.data).unwrap();
        let e18 = U256::from(10u64).pow(U256::from(18));
        assert_eq!(call.price, U256::from(600_005u64) * e18 / U256::from(10u64), "60,000.5 in 18 places");
        assert_eq!(call.qty, U256::from(83u64) * e18 / U256::from(10_000u64), "0.0083 in 18 places");
        assert_eq!((call.slippage, call.builder, call.symbolId), (U256::ZERO, Address::repeat_byte(7), 20000));
        assert_eq!(call.orderParams[..7], [2, 0, 0, 1, 0, 0, 0], "futures, limit, buy, GTC, opening");
        let tp = IOrder::placeOrderCall::abi_decode(&limit_order(Address::ZERO, &m, B256::ZERO, -1, 0.0083, 62_000.0, true, None, 0).unwrap().data).unwrap();
        assert_eq!((tp.orderParams[2], tp.orderParams[6]), (1, 1), "a sell, reduce-only");
    }
}
