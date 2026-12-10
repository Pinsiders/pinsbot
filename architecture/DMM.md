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

## v2 on testnet (2026-12-09)

The owner's run, kept from v1 and given all five markets, ran 6.4 h on v2 before the owner had it
closed (20:00 UTC; the X account that started it was no longer reachable). After 6.0 h: 956
fills, $21,494 traded, **a cost of about $148 per $1M** (fees $126, price only $21), against v1's
$662 ($546 on the price). By market: ETH earned, the Nasdaq 100 $53, the S&P 500 $241, BTC $569,
gold $655 (gold was off the book about 40 minutes: its thin PopDEX book flickered and set off
the jump pause, fixed the same day by watching the outside price). About $3,600 traded an hour on
$25 quotes. Whole run (4 days, v1 and v2): 8,975 fills, $765,916 traded, -$495.79 after $92.16
in fees.

## v3: sizes that follow the fills

The same quoting, with each side sized on its own: its 5 s fill score (zer0cache's per-side
toxicity) grows it by one starting quote per `BOT_MAKER_SIZE_EDGE_BPS` (4) once it has 20 fills,
or shrinks it to the market's minimum; the market's one-second move sets a calm factor (half to
twice, MarketMakingMegaMachine's volatility regimes); never over `BOT_MAKER_MAX_QUOTE_USD` ($200)
or what the balance carries on the leg. With v2's scores it would have quoted about $150 a side
on ETH, about $30 on the Nasdaq and gold, and the $15 minimum on BTC: more of the trading where
fills earn, less where they lose. A leg still holds one quote's worth at most.

What keeps it safe (a line-by-line review on 2026-12-10, each with a test):

- **The calm factor waits for a measurement.** The one-second move counts as known only after
  30 samples (`VOL_WARM_SAMPLES`), and it starts over after a 30 s gap in the feed; until then
  the size stays as it is. A price that has not moved yet is never read as calm, so a side
  is never doubled before anything is measured.
- **Sizes have room.** A resting quote stays while its open size is within 25% of the size
  wanted (`SIZE_ROOM`), so a size that drifts with the market's calm does not cancel and place
  again every second (each move is PopDEX weight and a lost place in the queue). The way back
  to flat stays exact.
- **A part fill under the minimum gets flat in two small steps.** What a leg holds under the
  market's minimum cannot be closed in one order, so the way back is the minimum plus what it
  holds: past flat to the minimum, which the next way back closes exactly. Never a full grown
  quote (which could be many times what it holds), and never the minimum alone (from -0.0002
  BTC a 0.0003 buy leaves 0.0001, under the minimum again, back and forth for ever).
- **Sizes follow the whole run's balance, both ways.** On any refusal the leg reads the balance
  and counts back the margin of the whole run, every leg's quotes and holdings at their real
  size, not its own alone: one leg turned down while the others hold the margin is no spent
  balance (the review found that v2's one-leg count could end a $100 run as "spent" on an
  ordinary refusal once v3 had grown the other legs). Each leg's share of that, as at the
  start, sets its starting size and the most a side may grow to, down when the balance runs
  down and back up when it comes back. The run ends only when the balance cannot carry one
  quote of the market's smallest size.
- **A grown side gives its size back fast.** While a side's score is above 0, a worse fill
  moves it by 0.30, twice the 0.15 a better one does. Under 0, where the score sets how far a
  side stands back, every fill moves it by 0.15 as in v2, so v2's measured standing back is
  unchanged.
- **The start reply names the real ceiling**: the setting, or what the balance carries per
  market when that is less; just "$X a side" when a side has no room to grow.
- **Settings are checked**: `BOT_MAKER_MAX_QUOTE_USD` at least `BOT_MAKER_QUOTE_USD`,
  `BOT_MAKER_SIZE_EDGE_BPS` above 0, `BOT_MAKER_CALM_BPS` 0 or more (0 leaves the calm factor
  out); nothing that does not read as a number passes.
- **Beside the user's own trades.** A close of the user's own in the market takes the leg's
  part with it (a close closes the whole position), so the leg counts itself flat, also if
  `make stop` comes before it has read the position again. A trade of theirs that opens, either
  way, leaves the leg's part its own: on PopDEX it only nets, and the leg's way back makes the
  user's position what they asked for. With a position of the user's own the other way, a
  reduce-only order cannot close the leg's part; the hold close and the fast exit then leave
  the way back on the book instead of cancelling it on every check (a leg could stick there,
  never quoting again). A fast exit the user's open orders hold back asks again after 5 s, not
  on every check (each ask is a read of 5 weight). A limit of the user's own that fills later
  makes the leg read the position again (a close limit counts as a close only when it fills),
  and so does a close at the market that PopDEX turns down: the leg then keeps no more than the
  account holds on its side, and quotes again instead of trying the same close on every check.
- **A quote the book comes toward stays while fair says it is safe** (2026-12-10). Each move is
  two sends of 10 weight, and about 60% of a run's moves cancelled a quote only because the book
  had come toward it, so it was now the best price (how many of those were still on the safe side
  of fair is measured on the next run). Such
  a quote now stays while it is within the same safe-side line `wanted` prices against (fair
  less `edge_bps` and the side's stand-back for a buy, more for a sell; fair itself for the way
  back); one past that line moves at once, as before. Without a fair price the strict rule
  stays. Fewer sends, more quotes at the best price, the same protection.
- A leg started before v3 keeps its size: it may shrink, never grow.

## Not measured yet

The new engine has run only on stand-ins and against live prices without orders. Its cost per
$1M on testnet is the number that matters, and it needs the owner's go to run. Next steps that
need live orders: BBO pricing, placing without waiting for receipts (order ids from the account
push), and PopDEX's VIP maker terms.
