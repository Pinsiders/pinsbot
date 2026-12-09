# DMM: market making on PopDEX

What the research of 2026-12-09 found, and how `maker.rs` and `signals.rs` use it. The goal
(the owner's): fast fills, the least risk, and a cost per $1M traded near Vesper's.

## Where the cost came from

The first engine (2026-12-05) quoted BTC at the touch every 5 s. After 88 h on testnet: 7,751
fills, $724,569 traded, a cost of **$666 per $1M**: $120 in fees and **$546 on the price**.
The price part is adverse selection: a quote left at a price the market has already left is
the one a taker fills.

## What moves first (measured 2026-12-09, PopDEX testnet)

Correlation of 0.5 s moves, at the lag that fits best:

| PopDEX market | Leads PopDEX's book | Lag | One-second move |
|---|---|---|---|
| BTC | Binance spot `BTCUSDT` | **about 1.4 s** (its index about 0.9 s) | about 3 bps |
| ETH | Binance spot `ETHUSDT` | none: PopDEX's book already follows it | about 2.7 bps |
| Gold | OKX `XAU-USDT-SWAP` | 0.1 to 0.2 s | about 0.4 bps |
| S&P 500 | OKX `US500-USDT-SWAP` | weak | about 0.3 bps |
| Nasdaq 100 | OKX `US100-USDT-SWAP` | weak | about 1.1 bps |

PopDEX's index updates about every 1.5 s. Its oracle is almost certainly Pyth (Pyth's 24/7
equity index feeds match PopDEX's market list name for name), but Pyth's price stream now needs
an API key, so PINS uses Binance and OKX. The TradFi markets move so little that they cost little
to make; BTC needs the outside price to be safe.

## What PopDEX gives a maker

- **Block order favours makers**: post-only orders execute first in a block, then cancels,
  then limit and market orders; oracle updates come before all. A cancel in the same block as
  a taker always wins.
- **WebSockets**: book, trades and tickers per market; account channels push a wallet's orders
  and fills (10 wallets per IP). Writes are 1 weight; each wallet's write quota grows by 1 per
  USD traded.
- **BBO pricing** on `placeOrder` (byte 5 of the order params): `Queue1` prices a post-only
  order at the same-side best when it executes. Not used yet: it needs a testnet order to see
  how PopDEX takes the price field with it.
- **No amend**, and batched orders are still refused (`-32007`): a move is a cancel and a place.
- **Fees by VIP level**: maker 0.01% at VIP 0, 0 at VIP 3, a rebate from VIP 6. At VIP 3 a run's
  fees fall from $120 to $20 per $1M (only PINS's 0.002%): worth asking PopDEX for.

## The five codebases studied

- **Supurr** (Rust): a fixed spread around mid, inventory skew on price and size, quotes moved
  only toward the market.
- **Cartea-Jaimungal** (Rust, 469 h of Hyperliquid data): the full model still lost money; the
  edge it measured is positive at a 200 ms markout and gone at 5 s, so **inventory must be shed
  fast**. Its guard studies: earlier withdrawal is not safer with inventory (a gate that only
  stops quoting freezes the position); a gate must keep the reducing side or flatten.
- **Roboquant** (Avellaneda-Stoikov): a reservation price that leans against inventory, quotes
  moved only past a tolerance (queue priority), a trend gate: wide quoting earns in chop and
  bleeds in trends.
- **MarketMakingMegaMachine**: spread multipliers by volatility regime, book imbalance, stale
  quotes cancelled by age or drift.
- **zer0cache** (Go): microprice and VWAP fair value, per-side toxicity from markouts (500 ms
  to 5 s), exit-preserving skew, position-age exit tightening, dynamic refresh.

## What PINS does with it

- **A fair price** per market: the outside price times a 30 s average of PopDEX's book over it,
  so a move outside shows at once.
- **Quotes on the safe side of fair**: at the touch when the touch is safe, else behind at fair;
  a quote that becomes too keen is cancelled at once (PopDEX runs that cancel before the taker).
- **Out fast**: the way back never sells under fair or buys over it; when fair is 4 bps through
  the touch on what a leg holds, a reduce-only market order closes it.
- **Per-side toxicity**: each fill scored 5 s later; a side that keeps losing stands back.
- **Fast**: 1 s checks on pushed prices, an immediate check on a 1 bps move of fair, fills
  pushed for the first 10 wallets; reads only as a backstop.
- **Five markets at 10x, $25 quotes**: Vesper's BTC, ETH, S&P 500 and Nasdaq 100, and gold.

## Not measured yet

The new engine has run only on stand-ins and against live prices without orders. Its cost per
$1M on testnet is the number that matters, and it needs the owner's go to run. Next steps that
need live orders: BBO pricing, placing without waiting for receipts (order ids from the account
push), and PopDEX's VIP maker terms.
