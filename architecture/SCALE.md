# SCALE

What PINS needs at 10, 100, 1,000, 10,000, 100,000 and 1,000,000 users, worked out from the
limits in [LIMITS.md](LIMITS.md) as they stand on 2026-12-05, and market making from what was
measured on 2026-12-09.

**Keep in step with LIMITS.md:** every number here comes from a value there. When LIMITS.md
changes (a new plan with X, a higher PopDEX budget, more workers), redo the tables below in the
same commit, so this file always says how far PINS scales today.

## Assumptions

A mixed day, the same for every user count, so each table scales in a straight line:

| Assumption | Value |
|---|---|
| Trade posts per user per day (an open and a close count alike, so a round trip is 2; filled or refused) | 5 |
| Other mentions per user per day (talk: read, no reply) | 1 |
| Replies | one per trade post (a resting limit order adds one more when it fills or ends) |
| A burst | a big post makes 10% of users trade within the same minute |
| PopDEX weight per trade | 12 on average: an open about 11, a close about 13 (about 22 if a transaction send weighs 10; [LIMITS.md](LIMITS.md#popdex-request-budget)) |
| A trade's time from start to fill | about 1.5 s |
| X prices | $0.005 a post read, $0.010 a reply ([LIMITS.md](LIMITS.md#x-api-prices-pay-per-use)) |

Different habits move the numbers, not the method: bursts of 1% instead of 10% divide the burst
columns by 10; twice the trades a day doubles the rest.

## Load at each size

| Users | Trades a day | Replies per 15 min, average | Trades in a burst minute | PopDEX weight in that minute | Post reads a month | X cost a month | Stream rules |
|---|---|---|---|---|---|---|---|
| 10 | 50 | 0.5 | 1 | 12 | 1,800 | $24 | 1 |
| 100 | 500 | 5 | 10 | 120 | 18,000 | $240 | 3 |
| 1,000 | 5,000 | 52 | 100 | 1,200 | 180,000 | $2,400 | 30 |
| 10,000 | 50,000 | 521 | 1,000 | 12,000 | 1,800,000 | $24,000 | 295 |
| 100,000 | 500,000 | 5,208 | 10,000 | 120,000 | 18,000,000 | $240,000 | 2,942 |
| 1,000,000 | 5,000,000 | 52,083 | 100,000 | 1,200,000 | 180,000,000 | $2,400,000 | 29,412 |

How each column is worked out: trades a day = 5 x users; replies per 15 min = trades a day / 96;
burst = 10% of users; weight = burst x 12; post reads a month = 6 x users x 30; X cost =
post reads x $0.005 + 150 replies a user a month x $0.010 (so $2.40 a user a month); stream rules
= users / 34, rounded up.

## Against the limits

Each cell is the share of the limit used, or how many times over it. Limits from LIMITS.md.

| Limit (LIMITS.md) | 10 | 100 | 1,000 | 10,000 | 100,000 | 1,000,000 |
|---|---|---|---|---|---|---|
| [Replies: 100 per 15 min](LIMITS.md#x-api-replies-writes), average | 0.5% | 5% | 52% | 5x over | 52x over | 521x over |
| [Replies: 100 per 15 min](LIMITS.md#x-api-replies-writes), a burst minute | 1% | 10% | **all of it** | 10x over | 100x over | 1,000x over |
| [Replies: 10,000 a day](LIMITS.md#x-api-replies-writes) | 0.5% | 5% | 50% | 5x over | 50x over | 500x over |
| [Post reads: 3,000,000 a month](LIMITS.md#x-api-reading-posts) | 0.06% | 0.6% | 6% | 60% | 6x over | 60x over |
| [Stream rules: 1,000 (about 34,000 users)](LIMITS.md#x-api-reading-posts) | 0.1% | 0.3% | 3% | 30% | 2.9x over | 29x over |
| [Stream: 250 posts a second](LIMITS.md#x-api-reading-posts), a burst | 0.007% | 0.07% | 0.7% | 7% | 67% | 6.7x over |
| [PopDEX: 1,198 weight a minute for trades](LIMITS.md#popdex-request-budget), a burst | 1% | 10% | **100%**, at the limit (1.8x at weight 22) | 10x over | 100x over | 1,000x over |
| [PINS: 32 workers](LIMITS.md#pins-itself), a burst | 0.08% | 0.8% | 8% | 78% | 7.8x over | 78x over |
| [PopDEX: 10,000 writes per account](LIMITS.md#popdex-orders-and-accounts) | 5 a day each: about 2,000 days to use the base quota, at any size | | | | | |

The first walls are the reply limit and PopDEX's budget, both at about 1,000 users in a burst.
Reading posts lasts the longest.

## The most PINS handles today

The same limits, read the other way: how many trades the current setup carries, spread evenly
over the day. A trade is an open or a close; a round trip (open, then close) is two.

| Limit (LIMITS.md) | Trades a day | A week | A month (30 days) |
|---|---|---|---|
| [X replies: 100 per 15 min](LIMITS.md#x-api-replies-writes), one per trade | **9,600** | 67,200 | 288,000 |
| [X post reads: 3,000,000 a month](LIMITS.md#x-api-reading-posts), 5 of every 6 posts a trade | 83,300 | 583,000 | 2,500,000 |
| [PopDEX: 1,198 weight a minute](LIMITS.md#popdex-request-budget), 12 a trade | 143,800 | 1,006,000 | 4,313,000 |
| The same, 22 a trade | 78,400 | 549,000 | 2,353,000 |
| [PINS: 32 workers](LIMITS.md#pins-itself), 1.5 s a trade | about 1,840,000 | | |

| Case | Trades a day / a week / a month | Round trips a day | Users active a day, 5 trades each |
|---|---|---|---|
| **Today: every trade gets a reply** | **9,600 / 67,200 / 288,000** | 4,800 | **about 1,900** |
| Without the reply limit (X Enterprise) | 74,600 to 83,300 / 522,000 to 583,000 / 2.2 to 2.5 million | 37,300 to 41,700 | about 15,000 to 16,700 |

- The stream follows at most about 34,000 registered users (1,000 rules), whatever they trade.
- These are even days. In a burst the ceilings are about 95 trades a minute (PopDEX) and 100
  replies in any 15 minutes, so a news-heavy day carries less.
- Daily capacity does not add up over a week for the same people. If each person trades on 2
  days a week, the 1,900 a day serves about 6,700 different people a week.

## Limit orders

A resting limit adds a second reply and the watcher's reads. Neither changes the tables
above while limits are a small share of trades, but both grow with them:

- **Replies:** each limit that rests costs 2 replies in all. If a share `L` of trades are
  resting limits, every reply column above grows by `L`: at 25%, today's 9,600 replies a day
  carry about 7,700 trades.
- **The watcher:** one account per 2 s, about 30 a minute. With `A` accounts holding resting
  orders that are all due, each is checked about every `A x 2` seconds: 100 such accounts,
  about every 3 minutes; 1,000, about every 33 minutes. The fill itself is never late (PopDEX
  fills it); only its reply waits. A faster watcher needs PopDEX budget: about 5 weight per
  account check.

## Market making

A run is five legs. Prices come over WebSockets at no weight. **Measured on 2026-12-09: one
run, with its fills pushed and no trades, keeps the IP at about 700 weight a minute (541 to
806).** Its reads are about 20 of that; the rest is its quote moves (sends, and each new quote's
receipt checks). A run whose fills are read instead (past PopDEX's 10 pushed wallets) costs
about 50 to 100 more. Quotes give way to trades at the soft share (7/12 of the limit), so runs
fit in that share, beside the trades.

| PopDEX limit for the IP (`POPDEX_WEIGHT_LIMIT`) | Soft share (7/12) | Runs at about 700 each | Also needed |
|---|---|---|---|
| 1,200 (today) | 700 | **1** (a second slows quotes and trades) | |
| 6,000 | 3,500 | about 5 | |
| 30,000 | 17,500 | about 25 | PopDEX's pushed wallets raised from 10 |
| 120,000 | 70,000 | about 100 | the same, and more than one sending IP or a partnership |

- **Tens of people at once** need about 30,000 weight a minute for the IP and pushed wallets
  for each of them. Batched orders, when PopDEX turns them back on, halve a move's sends.
- **The soft share** can rise for market making once the limit is high enough that trades
  keep plenty (`budget` in `crates/popdex`, 7/12 today).

- **The push:** PopDEX lets one IP follow 10 wallets on account channels. Past that, runs read
  their orders: more weight, and fills known up to 5 s later, which costs on the price.
- **Checks at once:** 32 legs are checked at the same time at most (`maker.rs`,
  `MAX_PARALLEL`); a check that moves a quote takes about 0.3 to 1 s (the send and its
  receipt), one that does not takes microseconds. More runs need a higher `MAX_PARALLEL`.
- **Writes:** each move of a quote costs 2 of the account's PopDEX writes (a cancel and a
  place), and each $25 fill earns 25 back. A leg's quotes move more often now (1 basis point,
  and whenever the fair price says so), so a run whose quotes move more than about 12 times a
  fill spends from the account's base 10,000. When the quota is out, PopDEX refuses the
  quotes and the run waits, retrying; a larger `BOT_MAKER_REQUOTE_BPS` moves them less.
- **X:** two replies a run (start and end), whatever it trades.
- **Raising the limit:** set `POPDEX_WEIGHT_LIMIT` to what PopDEX grants; nothing else changes.

## What each size needs

**10 and 100 users: nothing new for trading.** Every limit stays at or under 10%. X costs about
$24 and $240 a month. **Market making is the exception**: each run takes about 700 weight a
minute, so today's IP carries one; 10 runs need about 12,000 a minute and 10 pushed wallets
(PopDEX's cap today), and more runs need both raised (see "Market making").

**What to ask PopDEX for, in order (2026-12-09):**
1. Pushed wallets on account channels for the IP: 10 now, about 100 for tens of runs.
2. The IP's weight limit: 1,200 now, about 30,000 a minute for tens of runs.
3. Batched orders (`batchPlaceOrders`) turned back on: one transaction a move, not two.
4. VIP 3 maker terms for PINS's users: maker fees from 0.01% to 0, the cost per $1M from about
   $120 in fees to $20.

**1,000 users:**
- Replies: a burst minute uses @pinsbot's whole 15-minute allowance. Re-queue replies X refuses
  with 429 and send them after the reset (pending; LIMITS.md), or they are lost. They then arrive
  up to 15 minutes late; the trades are not delayed.
- PopDEX: a burst goes just over the IP's budget (105%; 1.9 times if a send weighs 10): trades
  wait up to 5 s for it, and some may be refused. Ask PopDEX for a higher limit, or send from a
  second IP.
- Alerts on 429s from X and PopDEX.
- X: about $2,400 a month.

**10,000 users:**
- X replies: 5 times over both the 15-minute and the daily limit. Needs X Enterprise (custom
  limits), or fewer replies (a product decision: for example, no reply to refusals).
- X reads: 60% of the monthly cap; X costs about $24,000 a month at Pay Per Use, so compare an
  Enterprise quote.
- PopDEX: about 10 times the IP's budget in a burst: higher limits from PopDEX, or about 10
  sending IPs.
- PINS: 32 workers are at 78% in a burst; raise `WORKERS` (cheap: they wait on the network).

**100,000 users:**
- X Enterprise is required: post reads 6 times the Pay Per Use cap, stream rules 2.9 times the
  1,000 allowed (or rules on `@pinsbot` alone, paying to read strangers' mentions too), replies
  52 times over.
- PopDEX: about 100 times the IP's budget: a partnership with set limits.
- PINS: about 250 trades in flight in a burst. One stream reader feeding several execution
  processes through a shared queue, more workers, and the user store moved from the redb file to
  a server database.
- The stream itself is at 67% in a burst.

**1,000,000 users:**
- Everything at 100,000, and the stream's 250 posts a second is 6.7 times over in a burst:
  X's faster enterprise feeds (Powerstream class) with higher throughput.
- PopDEX about 1,000 times the IP budget; execution sharded by user and run close to PopDEX's
  servers (each call is about 0.3 s from Frankfurt today).
- X at Pay Per Use would cost about $2.4 million a month: only on a contract.
