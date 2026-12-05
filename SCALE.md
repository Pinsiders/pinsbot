# SCALE

What PINS needs at 10, 100, 1,000, 10,000, 100,000 and 1,000,000 users, worked out from the
limits in [LIMITS.md](LIMITS.md) as they stand on 2026-12-05.

**Keep in step with LIMITS.md:** every number here comes from a value there. When LIMITS.md
changes (a new plan with X, a higher PopDEX budget, more workers), redo the tables below in the
same commit, so this file always says how far PINS scales today.

## Assumptions

A mixed day, the same for every user count, so each table scales in a straight line:

| Assumption | Value |
|---|---|
| Trade posts per user per day (opens and closes, filled or refused) | 5 |
| Other mentions per user per day (talk: read, no reply) | 1 |
| Replies | one per trade post |
| A burst | a big post makes 10% of users trade within the same minute |
| PopDEX weight per trade | 11 (22 if a transaction send weighs 10; [LIMITS.md](LIMITS.md#popdex-request-budget)) |
| A trade's time from start to fill | about 1.5 s |
| X prices | $0.005 a post read, $0.010 a reply ([LIMITS.md](LIMITS.md#x-api-prices-pay-per-use)) |

Different habits move the numbers, not the method: bursts of 1% instead of 10% divide the burst
columns by 10; twice the trades a day doubles the rest.

## Load at each size

| Users | Trades a day | Replies per 15 min, average | Trades in a burst minute | PopDEX weight in that minute | Post reads a month | X cost a month | Stream rules |
|---|---|---|---|---|---|---|---|
| 10 | 50 | 0.5 | 1 | 11 | 1,800 | $24 | 1 |
| 100 | 500 | 5 | 10 | 110 | 18,000 | $240 | 3 |
| 1,000 | 5,000 | 52 | 100 | 1,100 | 180,000 | $2,400 | 30 |
| 10,000 | 50,000 | 521 | 1,000 | 11,000 | 1,800,000 | $24,000 | 295 |
| 100,000 | 500,000 | 5,208 | 10,000 | 110,000 | 18,000,000 | $240,000 | 2,942 |
| 1,000,000 | 5,000,000 | 52,083 | 100,000 | 1,100,000 | 180,000,000 | $2,400,000 | 29,412 |

How each column is worked out: trades a day = 5 x users; replies per 15 min = trades a day / 96;
burst = 10% of users; weight = burst x 11; post reads a month = 6 x users x 30; X cost =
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
| [PopDEX: 1,140 weight a minute for trades](LIMITS.md#popdex-request-budget), a burst | 1% | 10% | **96%** (1.9x over at weight 22) | 9.6x over | 96x over | 965x over |
| [PINS: 32 workers](LIMITS.md#pins-itself), a burst | 0.08% | 0.8% | 8% | 78% | 7.8x over | 78x over |
| [PopDEX: 10,000 writes per account](LIMITS.md#popdex-orders-and-accounts) | 5 a day each: about 2,000 days to use the base quota, at any size | | | | | |

The first wall is the reply limit, at about 1,000 users in a burst; the trades themselves run
until PopDEX's budget, at the same size. Reading posts lasts the longest.

## What each size needs

**10 and 100 users: nothing new.** Every limit stays at or under 10%. X costs about $24 and $240 a month.

**1,000 users:**
- Replies: a burst minute uses @pinsbot's whole 15-minute allowance. Re-queue replies X refuses
  with 429 and send them after the reset (pending; LIMITS.md), or they are lost. They then arrive
  up to 15 minutes late; the trades are not delayed.
- PopDEX: a burst reaches 96% of the IP's budget (over it if a send weighs 10). Ask PopDEX for a
  higher limit, or send from a second IP.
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
