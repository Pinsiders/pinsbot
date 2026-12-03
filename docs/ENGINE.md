# Engine notes: PopDEX facts the engine must respect

Verified against PopDEX mainnet (docs, the web app's ABI, and live read-only probes,
2026-11-23 to 2026-11-24).

## Writes

- **Every write is an on-chain transaction** sent with `eth_sendRawTransaction`. There is no
  REST order entry and no amend: a quote move is a `batchCancelOrders` plus a
  `batchPlaceOrders` (one symbol per batch).
- **Agent transactions** are legacy (type 0), chain id 2184 (testnet 34952), with a
  timestamp nonce in ms. The nonce must be strictly increasing, inside (now - 1 h, now + 1 day),
  and never reused.
- **Gas.** The chain is gasless, but transactions still need gas fields: `eth_gasPrice` returns
  0, and `eth_estimateGas` returned 50,000,000 for `cancelAllOrders`. Estimating per
  transaction would cost 10 weight each, so the engine caches gas limits per call type.
- **Receipts.** `OrderCreate` reports the *initial* status (PendingNew). Whether a post-only
  order rested or was rejected arrives on the `order` channel
  (`cancelReason: PostOnlyWouldTrade`).
- **Same-block order.** Within a block PopDEX runs post-only orders, then cancels, then
  takers. A cancel that lands in the same block as a taker wins.
- **Sending is locked** unless `PINMAKER_ALLOW_SEND` equals the network name.

## Rate limits (the binding constraint)

- **Per IP:** 1,200 weight per 60 s, shared by all REST and RPC calls from one IP. A send costs
  10, so at most about 120 transactions per minute **for all users on one server**.
- **Per user (write quota):** 10,000 base plus 1 per $1 of lifetime volume, capped at 500k.
- **`X-RateLimit-Weight-Used`** is reliable on most endpoints, but **not on `/api/v1/config/*`**.
  Those reported 300 to 1,160 while every other endpoint showed this IP under 15, so the
  client ignores them.
- **WebSocket:** 10 connections and 1,000 subscriptions per IP, and **account channels for at
  most 10 wallets per IP**. Serving more users from one server needs REST polling for the
  rest, more IPs (only if PopDEX confirms that is allowed), or builder terms from PopDEX.

## Market data

- **No sequence numbers.** Book deltas are conflated, and `lastChangedBlockNumber` is not a
  sequence. The rebuilt book is cross-checked against every `books5` snapshot; a persistent
  mismatch, a crossed book or an out-of-order delta triggers a resubscribe (at most every
  5 s).
- **Latency.** From this Mac, block time to receive is about 140 ms at the median on the raw
  local clock (the local clock runs about 100 ms behind true time).

## Referral and fees

- **`PINSIDER`** is an Affiliate code with `rebateRate` 0.5 and, as of 2026-11-24,
  **`refereeShare` 0**: invitees currently get nothing back. The cashback Pinmaker advertises
  needs the referee share raised on PopDEX's referral page, and that applies to every
  PINSIDER invitee.
- **Fees** (VIP 0) are 1.0 bps maker and 3.2 bps taker, the same on all four markets.
