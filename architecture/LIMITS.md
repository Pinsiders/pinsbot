# LIMITS

Every rate limit, cap and price PINS runs into today, and what PINS uses of each. Checked on
2026-12-05 against X's and PopDEX's docs, the X Developer Console and measurements on the
production server (pinsider.bot, PopDEX testnet); PopDEX's limits and market making measured
again on 2026-12-09.

**Keep SCALE.md in step:** SCALE.md works out what each number of users needs from the values
here. When a value in this file changes, update SCALE.md in the same commit.

Windows are sliding: "100 per 15 min" means at most 100 in any 15 minutes, not 100 per clock
quarter hour. None of the X endpoints PINS uses has a 1-second limit.

## X API: reading posts

PINS reads mentions through the Filtered Stream (`BOT_MENTIONS=filtered`), with a recent search
as a backup. Plan: Pay Per Use. Limits are per app (the PINS app) unless marked per user (the
X account whose token signs the request).

| Endpoint | What PINS does with it | Limit | PINS's use |
|---|---|---|---|
| `GET /2/tweets/search/stream` | the Filtered Stream connection | 1 connection at a time; 50 connects per 15 min; 250 posts per second | 1 connection; a reconnect only on a restart or a drop |
| Filtered Stream rules | who is followed: `@pinsbot` plus `from:<id>` per ready user | 1,000 rules of 1,024 characters: about 34 users a rule, about 34,000 users | 1 rule for 3 ready users |
| `GET /2/tweets/search/stream/rules` | read the rules | 450 per 15 min | at start and on a user change |
| `POST /2/tweets/search/stream/rules` | change the rules | 100 per 15 min | when a user becomes ready, is blocked or leaves |
| `GET /2/tweets/search/recent` | the backup search | 450 per 15 min per app, 300 per user; 512 characters a query | every 30 s: 30 per 15 min |
| `GET /2/tweets/:id` | read a post again when its text may be cut short | 450 per 15 min per app, 900 per user | rare |
| `GET /2/users/me` | who the bot's keys belong to; who signed in with X on the site | 75 per 15 min per user | once at start; once per site sign-in, with that user's own token |
| `POST /2/oauth2/token`, `POST /2/oauth2/revoke` | "Connect X" on the site | not in X's table | once per sign-in |
| Post reads, whole project | every post X delivers or returns | 3,000,000 per month (`project_cap`), Pay Per Use | 103 on 2026-12-04 |

In the code but off with today's settings: `GET /2/activity/stream` (450 per 15 min, 2
connections, 250 posts per second), `GET` and `POST /2/activity/subscriptions` (500 per 15 min)
for `BOT_MENTIONS=activity`, and `GET /2/users/:id/mentions` (450 per 15 min per app, 300 per
user) for `BOT_MENTIONS=poll`.

Delivery time: X gives the standard streams a P99 of about 4 to 5 s; measured 4.2 to 4.4 s from
the post to PINS (2026-12-04).

## X API: replies (writes)

| Endpoint | Limit | PINS's use |
|---|---|---|
| `POST /2/tweets` | **100 per 15 min per user** and 10,000 per 24 hours per app | one reply per trade post, every reply from @pinsbot |

- "Per user" is the X account whose token posts, and every PINS reply is posted by @pinsbot. So
  all replies, from every PINS user, share @pinsbot's 100 per 15 minutes: at most 400 an hour,
  and 10,000 a day for the whole app.
- Only trade posts get a reply (filled or "Not executed"); talk and unreadable turbo tries get
  none. A limit order that rests gets a second reply when it fills or ends, from the same
  allowance.
- @pinsbot's X Premium (blue check) does not change API limits: they come from the developer
  plan. Only an Enterprise plan has custom limits.
- A reply X refuses with 429 is lost today (`pipeline.rs`, `send_reply`). Pending: re-queue it
  and send it after X's reset. Trades are never held back by this limit.

## X API: prices (Pay Per Use)

Not a limit, but it sets the cost of every number above. From third-party guides dated
August to December 2026; X's own pricing page was not reachable to check.

| Item | Price |
|---|---|
| Post read (a post X delivers or returns; the same post counts once per UTC day) | $0.005 |
| User read | $0.010 |
| Owned read (the app's own account data) | $0.001 |
| Reply when summoned (a reply to a post that mentions the bot) | $0.010 |
| Post create | $0.015 |
| Post create with a link | $0.200 |

Measured on 2026-12-04, the only day billed so far: 103 post reads ($0.52), 30 replies ($0.30)
and a few account reads (about $0.05), $0.87 in all. Credit left: $4.13 free (expires
2027-03-04) and $5.00 prepaid.

## PopDEX: request budget

| Limit | Value |
|---|---|
| REST and RPC reads, per IP | 1,200 weight per 60 s, sliding; the server's one IP (`POPDEX_WEIGHT_LIMIT`; background reads give way at 7/12 of it, 700 today) |
| Burst | an upstream per-second limit may also apply (PopDEX does not give it) |
| On 429 | stop, wait `Retry-After` (or back off), then retry |
| WebSocket, per IP | 10 connections, 30 new a minute, 1,000 subscriptions, **10 wallets on account channels**, 2,000 messages sent a minute; **market making uses two** (one for the book of its markets, one for its wallets' orders and fills, at most 10 wallets); **every market's ticker uses one** (about 100 subscriptions, pushed on every trade and every change of the best bid or ask; the prices trades are sized on, since 2026-12-10). Outside prices take three more connections, to Binance and OKX, not PopDEX's |
| Write quota per account | see "PopDEX: orders and accounts"; counted on the account traded, not the agent or the IP |

Weights of the calls PINS makes:

| Call | Weight | When |
|---|---|---|
| Tickers, all markets | 2 | once a minute (2 a minute) while the ticker push is up, as a backstop; every 2 s (60 a minute) only while it is down; optional: skipped first when the budget runs hot |
| Ticker, one market | 2 | only when a trade finds no current price for its market (pushed or read); a trade's read, never skipped |
| Futures leverage | 1 | each open |
| Token balance | 1 | an open whose size needs the balance |
| Position | 5 | each close |
| Order details | 5 | after each fill, and once after a limit order is placed (PopDEX keeps it searchable for 30 s only) |
| Open orders | 5 | the limit watcher: one read covers all of one account's orders; a background read |
| Order history | 20 | the limit watcher: once per order that left the open list, to see how it ended; a background read |
| `eth_getTransactionReceipt` | 2 (measured) | one or two a transaction |
| `eth_sendRawTransaction` | **10** (measured 2026-12-10: a market making run's sends a minute against the server's weight log; PopDEX's text says 1, its table 10, and the table is right) | each order, each cancel and each leverage change |
| Symbols and futures tiers | 1 each | once an hour |
| Open orders, order history | 5, 20 | market making: one open orders read for all of an account's legs, every 15 s with its fills pushed, every 5 s without; the history (per market) only for quotes that left the open list; background reads |
| A post-only quote, a cancel | 10 each (measured), plus the new quote's receipt checks (2 each) | market making: when a quote moves, one transaction each, back to back (PopDEX's RPC refuses batched orders: `-32007 Method temporarily disabled`, testnet, 2026-12-05 and still on 2026-12-09); a move's cancel receipts are not awaited |

Market making, per run (five legs): prices come over WebSockets and cost no weight. Its legs
read the account's open orders together, one read for all five (weight 5) on a shared grid:
every 15 s as a backstop with its fills pushed (the first 10 wallets), about 20 weight a
minute; every 5 s without, about 60, plus history reads (20, per market) for quotes that left.
Each move of a quote costs its sends (1 each) and the new quote's receipt checks (2 each, one
to three of them); a move's cancel receipts are not awaited. In a fast market the moves are
most of a run's weight. The server logs, once a minute, the most weight PopDEX reported in
that minute (`PopDEX weight: at most ...`): the measure to size runs by. Today's budget carries
only a few runs beside the trades; SCALE.md has the arithmetic.

Outside prices (`signals.rs`, market making): Binance spot (`btcusdt`, `ethusdt`
`@bookTicker`), Binance futures (`xauusdt`, `spyusdt`, `qqqusdt`) and OKX (`bbo-tbt` on
`XAU-USDT-SWAP`, `US500-USDT-SWAP`, `US100-USDT-SWAP`, `BTC-USDT`, `ETH-USDT`): public
WebSockets, one connection each, no key.

A trade costs about 20 to 30 weight, as a send weighs 10: an open about 21 (the leverage read
1, the order 10, its receipt 2 to 6, its details 5; 10 more when the leverage changes), a close
about 22 (the position 5, the order 10, its receipt, its details 5). With prices pushed (the
ticker read is 2 a minute), that is about **50 trades a minute per IP**. PINS
keeps optional reads under 700 a minute, and a trade's calls wait out a throttle for up to 5 s
before they fail.

## PopDEX: orders and accounts

| Limit | Value |
|---|---|
| Write quota per account (place, amend, cancel) | 10,000 base, plus 1 per USD of lifetime volume, up to 500,000; never expires. Market making spends 2 a move of a quote (a cancel and a place), and each $25 fill adds 25 |
| Cancel quota per account | 10,000 base, same growth; used after the write quota runs out |
| Quota exhausted | JSON-RPC error -32001 (writes) or -32002 (cancels), `Retry-After: 10` |
| Price band | 10% from PopDEX's price on every market (`buyLimitPriceRatio` and `sellLimitPriceRatio` 0.1); PINS sends the full 10% on market orders, and refuses a buy limit more than 10% above the price or a sell limit more than 10% below it |
| Cancel all in a market | 1 write quota, whatever the number of orders |
| Smallest order | $10 notional on PopDEX's markets; PINS's own minimum is $15 (`BOT_MIN_TRADE_USD`) |
| Leverage | each market's first tier (100x on BTC, ETH and SOL); no cap of PINS's own |
| Builder fee | futures at most 0.15% (testnet config), PINS charges 0.005% on trades (0.1% until 2026-12-09) and 0.002% on market making (`BOT_MAKER_BUILDER_FEE`); spot at most 1% |
| Builder account | at least $1,000 of equity to collect fees; fees are withdrawn at $1 or more, by the Builder's own key (not on the server) |
| Trading fees (VIP tiers, `GET /api/v1/config/fee-rate`) | maker 0.01% and taker 0.032% at VIP 0; maker 0 from VIP 3; a maker rebate from VIP 6. Market making pays the maker fee on every fill, so VIP 3 takes its fees from $120 to $20 per $1M (PINS's 0.002% alone) |
| Order types that matter to a maker | post-only (PINS's quotes); BBO pricing on `placeOrder` (`Queue1`: the same-side best when it executes; not used yet); no amend; no batch (refused) |
| Block order | oracle updates first, then post-only orders, then cancels, then limit and market orders: a cancel in the same block as a taker always runs first |
| Call time from the server | about 0.3 s a call on a warm connection (PopDEX's servers are far from Frankfurt) |

## PINS itself

| Limit | Value |
|---|---|
| Trade workers | 32, shared with replies (`pipeline.rs`, `WORKERS`) |
| Reply workers | 1 that only replies, helped by the trade workers when no trade waits |
| One account | one command at a time, in posting order |
| A post's age | executed only within 600 s of being posted (`BOT_MAX_AGE_SECS`) |
| Waiting for a receipt | up to 100 checks, 50 ms apart plus each check's call |
| Stopping (a deploy) | finishes queued trades and replies for up to 20 s; Kubernetes allows 27 s |
| Process | one pod; the X stream allows one connection, so one reader |
| Pod resources | 768 MiB memory limit; the host has 8 cores and 15 GB |
| User store | one redb file on the pod's volume |
| Allowlist | `BOT_ALLOWED_AUTHORS`, read at start (a change restarts the bot) |
| Limit watcher | looks at the prices every 2 s; checks one account per tick at most (30 a minute: about 150 weight a minute, plus 20 per order that ends); background reads only |
| Limit watcher's backup timer | 10 min when the price is more than 5% from the limit, 90 s past 1%, 20 s nearer; at once when the price reaches it, then every 10 s while it stays there |
| A limit order followed | 7 days at most; kept in `limits.json` beside the users store |
| Market making | off until `BOT_MAKER=on`; one run per user, five legs at 10x (`BOT_MAKER_MARKETS`, `BOT_MAKER_LEVERAGE`); quotes of $25 to start, or what the balance carries if less, shrinking as it runs down (`BOT_MAKER_QUOTE_USD`), each side then sized by v3 from its fills and the market's calm, $15 to $200 (`BOT_MAKER_MAX_QUOTE_USD`); each leg looks every 1 s (`BOT_MAKER_CHECK_MS`) and at once on a 1 basis point move of its fair price (`BOT_MAKER_WAKE_BPS`), 32 legs at once at most; a quote moves when 1 basis point behind (`BOT_MAKER_REQUOTE_BPS`) and at once when too keen; closes what it holds when fair is 4 basis points through the touch (`BOT_MAKER_TAKER_EXIT_BPS`); quotes pulled for 60 s after a jump over 30 basis points (`BOT_MAKER_PAUSE_BPS`); what it held 10 min is closed (`BOT_MAKER_MAX_HOLD_MIN`); never stops on its own: only `make stop` or a balance that cannot carry a quote; refusals retried up to 16 checks apart; kept in `makers.json` |

## Measured (2026-12-09, testnet): market making

| What | Value |
|---|---|
| PopDEX weight with one five-market run and no trades | **541 to 806 a minute** (the server's minute log), about 700 on a typical minute, against 1,200 |
| What the weight goes to | quote moves above all: each move is a cancel and a place, 10 weight each, plus the new quote's receipt checks; the shared open orders read is about 20 a minute. Measured 2026-12-10 from the run's order history: 50 to 65 sends a minute against 750 to 850 weight; about 60% of the moves cancelled a quote the book had come toward (how many of those were still on the safe side of fair the order history cannot tell; the next run measures it). Since then such a quote stays while the outside price says a fill there earns (`maker.rs`, keen limits), and only one past that line moves |
| Effect at 1,200 | a second run would push the IP past the soft share and slow quote moves, and trades would wait on PopDEX's throttle. Until 2026-12-10 the ticker poll (optional) was skipped while a run kept the IP above the soft share, and a trade could be refused for a stale price (once, during a demo); prices are pushed since, and a trade that still finds none reads its market's ticker at once |
| Lead of outside prices over PopDEX's book | BTC: Binance about 1.4 s (PopDEX's index about 0.9 s); gold: OKX 0.1 to 0.2 s; ETH: none; S&P 500, Nasdaq 100: weak (`architecture/DMM.md`) |
| One-second moves | BTC about 3 bps, ETH 2.7, Nasdaq 1.1, gold 0.4, S&P 500 0.3 |

## Measured (2026-12-04, testnet)

| Step | Time |
|---|---|
| Post to PINS (X's delivery) | 4.2 to 4.4 s |
| PINS's own work to the fill | 0.5 s (close) to 0.7 s (open with a leverage change) |
| Post to fill (PopDEX's clock) | 4.7 to 5.0 s |
| Fill to reply on X | about 0.9 to 1.0 s (the fill read plus the reply) |
