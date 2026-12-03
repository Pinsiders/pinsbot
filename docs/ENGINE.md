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

## Engine design (milestone 4)

- **One actor.** A single task owns every session, the paper venues and both schedulers, and
  ticks every 50 ms. A decision takes about 2 µs, so one task serves hundreds of sessions.
  Store writes go through a separate task so the database never delays a decision.
- **Shared market data.** One PopDEX feed per market (4 connections) fans out to every
  session. References: Binance futures book tickers (BTC, ETH) and the TradingView sidecar
  (US500, US100). US500 and US100 pause while the TradingView feed is down and outside their
  session (5 min buffer).
- **Transaction scheduler** (`crates/engine/src/scheduler.rs`):
  - Budget: 100 tx/min per IP for all live users, leaving room for reads inside the 1,200
    weight per minute.
  - Order: risk transactions first (cancel all, exits), then cancels, then quotes;
    round robin across users within each class.
  - Per user: at most 60 tx/min; a user whose write quota runs low may only cancel.
  - Waste: a cancel for a quote still in the queue removes both; a quote queued for more
    than 1.5 s is dropped.
  - Paper sessions use their own scheduler with the same limits, so they show what the same
    users would get live on one IP.
- **Paper venue** (`crates/engine/src/paper.rs`): the Phase 2 queue model on live data.
  - Post-only rejection.
  - Back of the queue, capped by displayed size; only trades advance it, and a trade
    through the price fills.
  - 150 ms order and event latency.
  - PopDEX block order: places, then cancels, then takers.
  - Exits: reduce-only, at the touch plus slippage.
- **Live venue** (`crates/engine/src/live.rs`):
  - One sender per session, so timestamp nonces arrive in order.
  - Client order ids `pm-{session}-{oid}` map account-channel pushes back to orders.
  - Gas limit cached (50,000,000, gas price 0).
- **Trades sessions** (`SessionKind::Trades`, from posts on X):
  - They quote nothing; market status `manual`.
  - `Trade` and `Close` commands place market orders (`OrderParams::market`, cloid
    `pm-{session}-m{n}`) or reduce-only closes on the risk lane, the same lane as exits.
  - Leverage is set per market with the first live trade at a new leverage.
  - The paper venue fills market orders at the touch, plus slippage beyond the displayed
    size, at the taker fee.
  - A first trade is checked on a throwaway session core before anything is stored.
  - New sessions are seeded with the feed's latest message time, so a quiet top of book does
    not read as a dead feed.
- **Capacity.** Live sessions are capped at 10 per server (PopDEX's account-channel limit
  per IP). More needs builder terms or more IPs, and the latter only if PopDEX allows it.

## Mainnet paper dry runs (2026-11-24, home connection)

Three paper sessions on live PopDEX mainnet data (BTC, ETH, US500; $25 quotes; read-only,
nothing signed). The home connection was unstable, so each run ended early, always through
the kill switch, always verified flat, with an intact audit chain:

| Run | Ended after | Cause | Fills | Volume |
|---|---|---|---|---|
| 1 | 0.3 min | ETH socket dropped, no reconnect within 10 s (feed-loss policy was then one-stage) | 0 | $0 |
| 2 | 1.3 min | BTC socket dead ("no pong"), 10 s dark while holding BTC | 7 | $193 |
| 3 | 0.8 min | whole connection down ("connection reset by peer" on reconnect) | 9 | $288 |

Changes from these runs:
- Feed loss is now two-stage: 3 s quiet pauses the market, and only 10 s dark while exposed
  trips the kill switch.
- BTC and ETH sockets count as dead after 6 s without data (was 30 s).

The Binance reference socket was also reset every few seconds from this connection; the
Phase 2 recorder logs show the same (279 disconnects). Cost figures from runs this short
(9 fills, half of them exits) mean nothing yet; the measurement needs a stable server.
