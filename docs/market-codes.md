# PINS market codes

The codes PINS reads in trade posts, checked against PopDEX mainnet on 2026-12-02 (`GET /api/v1/config/symbols` and every page of `GET /api/v1/config/futures-tier`): 100 USDT futures markets, 45 crypto and 55 RWA, all trading. Max leverage is PopDEX's first tier, for the smallest positions.

## How codes are used

- **Turbo** (one token, fixed order, no reordering): open `<l|s><leverage><code><amount>`, close `c<code>`. Leverage and amount are optional. The code slot takes a CTC code, a TTC code or a full symbol made only of letters. The action letter always comes first (see Read by position). Emoji and hashtags beside the token are ignored.
- **Long form** (flexible word order): `long btc 50$ 10x`, `close tsla`. Takes codes and full symbols, including symbols with digits (`us500`). `a`, `an` and `at` are read as English words here, so write `aave`, `amzn`, `ant`. Leverage is `25x` (or `x25`), a number after `lev`/`leverage` (`long btc 500 lev 25`), or the one bare whole number beside a size written as money or a percent (`long btc 500$ 25`, `long eth 50% 10`); two bare numbers (`long btc 500 25`) are two sizes and are refused.
- **Limit orders** (long form only): `long btc 500$ limit 60k`, `short eth 100$ limit 3200`, `close btc limit 62000` (a take-profit close), and `cancel btc` for every open order there. Write `limit`, never `@60000` (a mention on X). Turbo stays market orders.
- **Market making** (long form only, no turbo form): `make start` (the default market, BTC, at 1x), `make start btc 10x`, `make start 10x btc`, `make start btc`, and `make stop` (or `make stop btc`). The market takes the same codes and symbols as a trade; leverage is `10x` or `lev 10`. No amount: it quotes with the balance. Like an open with no amount, it runs only from a post of command words.
- **Amounts** in both forms: a number, with `k` for thousands and `m` for millions (`l10b200k` is $200,000; `long btc 1.5m`). `$`, `usd`, decimals and thousands commas are allowed. A space before `k` or `m` makes it a separate word, not part of the amount.
- **No amount** means the whole available balance, in both forms: `lb` is all of it at 1x, `l10b` all of it at 10x, `long btc 10x` the same. In the long form only when the post is nothing but command words: "gonna long btc tonight" or "should I long btc?" is talk, never a trade and never a strike. A close follows the same rule ("should I close btc?" closes nothing).
- **A share of the balance**: a number ending in `p` (`l10b50p` is half the balance at 10x); the long form also takes `%` (`long btc 50% 10x`).
- Examples: `l10b50` and `l10btc50` are the same trade; `s5na250` is short NVDA $250 at 5x; `cb` closes BTC.

## Every turbo form

On BTC (`b`, a CTC) and NVDA (`na`, a TTC):

| Form | Long | Short | Means |
| - | - | - | - |
| action, code | `lb` / `lna` | `sb` / `sna` | the whole available balance at 1x |
| action, leverage, code | `l10b` / `l5na` | `s10b` / `s5na` | the whole balance at that leverage |
| action, code, amount | `lb50` / `lna250` | `sb50` / `sna250` | $50 / $250; leverage from the balance (1x when it fits, else the largest whole multiple, cut to fit) |
| action, leverage, code, amount | `l10b50` / `l5na250` | `s10b50` / `s5na250` | that amount at that leverage |
| action, code, percent | `lb50p` / `lna25p` | `sb50p` / `sna25p` | that share of the balance at 1x |
| action, leverage, code, percent | `l10b50p` / `l5na25p` | `s10b50p` / `s5na25p` | that share at that leverage |
| close | `cb` / `cna` | | the whole position |

Every form also takes the full symbol (`l10btc50`, `snvda25p`) and amounts with `k` or `m` (`l10b1.5k`).

## Commands PINS cannot read

A post that is a single turbo try with a digit that does not read (an unknown or reserved code such as `lzzz50` or `lk50`, a leverage of 0 or over 999, an unreadable amount, a percent over 100, a close with an amount such as `cb50`) is not traded and gets no reply. Each counts as a strike; the second blocks the account: PINS ignores the user and drops them from the stream rules until `@pinsiderorg` unblocks them. Ordinary words (`lmao`, `cool`) never count.

## Read by position

The action letter is always first, so these commands mean what their position says. They belong on the site's help page.

| Command | Means | For the other market, write |
| - | - | - |
| `cl` | close LINK | `ccl` closes CL (crude oil) |
| `cn` | close NEAR | `ccn` closes COIN |
| `cs` | close SOL | `ccs` closes CBRS |
| `sg500` | short GRAM $500 | `lsg500` / `ssg500` for SAMSUNG |
| `sl500` | short LINK $500 | `lsl500` / `ssl500` for SOXL |
| `sol500` | short ORCL $500 | `ss500` / `ssol500` for SOL |
| `sx500` | short XRP $500 | `lsx500` / `ssx500` for SPCX |
| `si500`, `sk500` | nothing (`i` and `k` are reserved) | `lsi500` / `ssi500` for SMCI, `lsk500` / `ssk500` for SNDK |

## How codes are made

- **CTC** (Crypto Tag Code): crypto only, one letter, the first letter of a well-known coin's symbol (`b` BTC).
- **TTC** (TradFi Tag Code): stocks, indices and commodities (RWA), the first and last letter of the symbol or of its well-known ticker (`na` NVDA, `sy` from SPY, `gd` from GLD).
- A new code must not equal an existing code, the full symbol of another market, or a two-letter crypto symbol, whether listed on PopDEX (`op`) or well known elsewhere (`ar`, `io`, `me`, `zk`, `cc`, `ns`).
- When the rule's code is taken, the market keeps trading by its full symbol until a code is chosen by hand (`skhx`, `crcl`).

## All markets (100)

PINS supports every PopDEX market: 100 in all. 59 have a short code (16 CTC and 43 TTC); the other 41 are typed by their full name. The full name also works for the 59 that have a code.

### Crypto (45)

| # | Market | Turbo code | Max leverage |
| - | - | - | - |
| 1 | AAVE | `a` | 50x |
| 2 | ADA | `ada` (full name) | 50x |
| 3 | APT | `apt` (full name) | 20x |
| 4 | ARB | `arb` (full name) | 20x |
| 5 | AVAX | `avax` (full name) | 50x |
| 6 | BGB | `bgb` (full name) | 20x |
| 7 | BNB | `bnb` (full name) | 50x |
| 8 | BTC | `b` | 100x |
| 9 | CASHCAT | `cashcat` (full name) | 20x |
| 10 | DOGE | `d` | 50x |
| 11 | ENA | `ena` (full name) | 50x |
| 12 | ETH | `e` | 100x |
| 13 | GRAM | `g` | 50x |
| 14 | HYPE | `h` | 50x |
| 15 | KAITO | `kaito` (full name) | 20x |
| 16 | kPEPE | `p` | 50x |
| 17 | LINK | `l` | 50x |
| 18 | LIT | `lit` (full name) | 20x |
| 19 | LTC | `ltc` (full name) | 50x |
| 20 | MARSCOIN | `marscoin` (full name) | 20x |
| 21 | MON | `mon` (full name) | 20x |
| 22 | NEAR | `n` | 50x |
| 23 | ONDO | `ondo` (full name) | 20x |
| 24 | OP | `op` (full name) | 20x |
| 25 | PENGU | `pengu` (full name) | 20x |
| 26 | POL | `pol` (full name) | 20x |
| 27 | PONS | `pons` (full name) | 20x |
| 28 | PUMP | `pump` (full name) | 20x |
| 29 | SOL | `s` | 100x |
| 30 | STRK | `strk` (full name) | 20x |
| 31 | SUI | `sui` (full name) | 50x |
| 32 | TAO | `tao` (full name) | 20x |
| 33 | TRUMP | `t` | 20x |
| 34 | TRX | `trx` (full name) | 50x |
| 35 | UNI | `u` | 20x |
| 36 | VVV | `vvv` (full name) | 20x |
| 37 | WIF | `wif` (full name) | 20x |
| 38 | WLD | `wld` (full name) | 20x |
| 39 | WLFI | `w` | 20x |
| 40 | XLM | `xlm` (full name) | 50x |
| 41 | XMR | `m` | 20x |
| 42 | XPL | `xpl` (full name) | 20x |
| 43 | XRP | `x` | 50x |
| 44 | ZEC | `z` | 50x |
| 45 | ZRO | `zro` (full name) | 20x |

### Stocks, indices and commodities (55)

| # | Market | Turbo code | Max leverage |
| - | - | - | - |
| 1 | AAOI | `aaoi` (full name) | 5x |
| 2 | AAPL | `al` | 20x |
| 3 | AMAT | `amat` (full name) | 20x |
| 4 | AMD | `ad` | 20x |
| 5 | AMZN | `an` | 20x |
| 6 | ANT | `at` | 20x |
| 7 | AVGO | `ao` | 20x |
| 8 | BZ | `bl` | 20x |
| 9 | CBRS | `cs` | 5x |
| 10 | CL | `cl` | 20x |
| 11 | COIN | `cn` | 20x |
| 12 | CRCL | `crcl` | 20x |
| 13 | CXMT | `cxmt` (full name) | 5x |
| 14 | DRAM | `dram` (full name) | 20x |
| 15 | EWY | `ewy` (full name) | 20x |
| 16 | GME | `ge` | 5x |
| 17 | GOOGL | `gl` | 20x |
| 18 | HOOD | `hd` | 20x |
| 19 | INTC | `ic` | 20x |
| 20 | JP225 | `ej` | 20x |
| 21 | JPM | `jm` | 5x |
| 22 | KR200 | `kr` | 5x |
| 23 | LLY | `ly` | 20x |
| 24 | META | `ma` | 20x |
| 25 | MINIMAX | `minimax` (full name) | 5x |
| 26 | MRNA | `mrna` (full name) | 5x |
| 27 | MSFT | `mt` | 20x |
| 28 | MSTR | `mr` | 20x |
| 29 | MU | `mu` | 20x |
| 30 | NBIS | `nb` | 5x |
| 31 | NFLX | `nx` | 20x |
| 32 | NVDA | `na` | 20x |
| 33 | ORCL | `ol` | 20x |
| 34 | PFE | `pe` | 5x |
| 35 | QCOM | `qm` | 20x |
| 36 | QQQ | `qqq` (full name) | 20x |
| 37 | SAMSUNG | `sg` | 5x |
| 38 | SKHY | `skhy` (full name) | 20x |
| 39 | SKHYNIX | `skhx` | 20x |
| 40 | SMCI | `si` | 5x |
| 41 | SNDK | `sk` | 20x |
| 42 | SOFTBANK | `softbank` (full name) | 5x |
| 43 | SOXL | `sl` | 20x |
| 44 | SPCX | `sx` | 20x |
| 45 | TECH100 | `qq` | 20x |
| 46 | TSLA | `ta` | 20x |
| 47 | UNH | `uh` | 5x |
| 48 | UNITREE | `unitree` (full name) | 5x |
| 49 | US500 | `sy` | 20x |
| 50 | V | `va` | 5x |
| 51 | WMT | `wt` | 5x |
| 52 | XAG | `sr` | 20x |
| 53 | XAU | `gd` | 20x |
| 54 | XOM | `xm` | 5x |
| 55 | ZHIPU | `zhipu` (full name) | 5x |

## CTC: crypto, one letter (16)

| Code | Market | PopDEX symbol | Max leverage |
| - | - | - | - |
| `b` | BTC | BTCUSDT | 100x |
| `e` | ETH | ETHUSDT | 100x |
| `s` | SOL | SOLUSDT | 100x |
| `x` | XRP | XRPUSDT | 50x |
| `t` | TRUMP | TRUMPUSDT | 20x |
| `n` | NEAR | NEARUSDT | 50x |
| `g` | GRAM | GRAMUSDT | 50x |
| `h` | HYPE | HYPEUSDT | 50x |
| `u` | UNI | UNIUSDT | 20x |
| `d` | DOGE | DOGEUSDT | 50x |
| `p` | kPEPE | kPEPEUSDT | 50x |
| `m` | XMR | XMRUSDT | 20x |
| `z` | ZEC | ZECUSDT | 50x |
| `a` | AAVE | AAVEUSDT | 50x |
| `l` | LINK | LINKUSDT | 50x |
| `w` | WLFI | WLFIUSDT | 20x |

Changed on 2026-12-02 by PopDEX activity: `t` moved from TRX to TRUMP (about 10 times the volume; TRX had $190 of open interest), and `w` went to WLFI (the most volume of WIF, WLD and WLFI). Every other letter already belongs to the biggest PopDEX coin with that first letter.

## Reserved letters (6)

Kept for crypto that PopDEX does not list. In turbo they do nothing; in the long form the reply says the market is not traded on PopDEX.

| Letter | Kept for |
| - | - |
| `k` | KAS |
| `c` | CC |
| `i` | SHIB or ICP |
| `q` | QNT |
| `o` | OKB |
| `j` | JST |

## TTC: stocks, indices and commodities (43)

### Indices (4)

| Code | Market | PopDEX symbol | Max leverage |
| - | - | - | - |
| `sy` | US500 | US500USDT | 20x |
| `qq` | TECH100 | TECH100USDT | 20x |
| `ej` | JP225 | JP225USDT | 20x |
| `kr` | KR200 | KR200USDT | 5x |

### Commodities (4)

| Code | Market | PopDEX symbol | Max leverage |
| - | - | - | - |
| `gd` | XAU (gold) | XAUUSDT | 20x |
| `sr` | XAG (silver) | XAGUSDT | 20x |
| `cl` | CL (WTI crude oil) | CLUSDT | 20x |
| `bl` | BZ (Brent crude oil) | BZUSDT | 20x |

### Stocks, ETFs and pre-IPO (35)

| Code | Market | PopDEX symbol | Max leverage |
| - | - | - | - |
| `na` | NVDA | NVDAUSDT | 20x |
| `ta` | TSLA | TSLAUSDT | 20x |
| `al` | AAPL | AAPLUSDT | 20x |
| `mt` | MSFT | MSFTUSDT | 20x |
| `gl` | GOOGL | GOOGLUSDT | 20x |
| `an` | AMZN | AMZNUSDT | 20x |
| `ma` | META | METAUSDT | 20x |
| `sl` | SOXL | SOXLUSDT | 20x |
| `skhx` | SKHYNIX | SKHYNIXUSDT | 20x |
| `sk` | SNDK | SNDKUSDT | 20x |
| `mu` | MU | MUUSDT | 20x |
| `ic` | INTC | INTCUSDT | 20x |
| `ad` | AMD | AMDUSDT | 20x |
| `ao` | AVGO | AVGOUSDT | 20x |
| `ol` | ORCL | ORCLUSDT | 20x |
| `crcl` | CRCL | CRCLUSDT | 20x |
| `mr` | MSTR | MSTRUSDT | 20x |
| `cn` | COIN | COINUSDT | 20x |
| `hd` | HOOD | HOODUSDT | 20x |
| `nx` | NFLX | NFLXUSDT | 20x |
| `ge` | GME | GMEUSDT | 5x |
| `va` | V | VUSDT | 5x |
| `sx` | SPCX | SPCXUSDT | 20x |
| `at` | ANT | ANTUSDT | 20x |
| `cs` | CBRS | CBRSUSDT | 5x |
| `nb` | NBIS | NBISUSDT | 5x |
| `qm` | QCOM | QCOMUSDT | 20x |
| `ly` | LLY | LLYUSDT | 20x |
| `sg` | SAMSUNG | SAMSUNGUSDT | 5x |
| `xm` | XOM | XOMUSDT | 5x |
| `wt` | WMT | WMTUSDT | 5x |
| `jm` | JPM | JPMUSDT | 5x |
| `pe` | PFE | PFEUSDT | 5x |
| `uh` | UNH | UNHUSDT | 5x |
| `si` | SMCI | SMCIUSDT | 5x |

## Crypto without a CTC (29)

These trade by their full symbol, in turbo too (`lsui50`, `cavax`). Each has no one-letter code because its first letter is already a CTC code or reserved, except where noted.

| Type | Market | PopDEX symbol | Max leverage | First letter |
| - | - | - | - | - |
| `ada` | ADA | ADAUSDT | 50x | `a` is AAVE |
| `apt` | APT | APTUSDT | 20x | `a` is AAVE |
| `arb` | ARB | ARBUSDT | 20x | `a` is AAVE |
| `avax` | AVAX | AVAXUSDT | 50x | `a` is AAVE |
| `bgb` | BGB | BGBUSDT | 20x | `b` is BTC |
| `bnb` | BNB | BNBUSDT | 50x | `b` is BTC |
| `cashcat` | CASHCAT | CASHCATUSDT | 20x | `c` is reserved |
| `ena` | ENA | ENAUSDT | 50x | `e` is ETH |
| `kaito` | KAITO | KAITOUSDT | 20x | `k` is reserved |
| `lit` | LIT | LITUSDT | 20x | `l` is LINK |
| `ltc` | LTC | LTCUSDT | 50x | `l` is LINK |
| `marscoin` | MARSCOIN | MARSCOINUSDT | 20x | `m` is XMR |
| `mon` | MON | MONUSDT | 20x | `m` is XMR |
| `ondo` | ONDO | ONDOUSDT | 20x | `o` is reserved |
| `op` | OP | OPUSDT | 20x | `o` is reserved |
| `pengu` | PENGU | PENGUUSDT | 20x | `p` is kPEPE |
| `pol` | POL | POLUSDT | 20x | `p` is kPEPE |
| `pons` | PONS | PONSUSDT | 20x | `p` is kPEPE |
| `pump` | PUMP | PUMPUSDT | 20x | `p` is kPEPE |
| `strk` | STRK | STRKUSDT | 20x | `s` is SOL |
| `sui` | SUI | SUIUSDT | 50x | `s` is SOL |
| `tao` | TAO | TAOUSDT | 20x | `t` is TRUMP |
| `trx` | TRX | TRXUSDT | 50x | `t` is TRUMP |
| `vvv` | VVV | VVVUSDT | 20x | `v` is the V (Visa) symbol |
| `wif` | WIF | WIFUSDT | 20x | `w` is WLFI |
| `wld` | WLD | WLDUSDT | 20x | `w` is WLFI |
| `xlm` | XLM | XLMUSDT | 50x | `x` is XRP |
| `xpl` | XPL | XPLUSDT | 20x | `x` is XRP |
| `zro` | ZRO | ZROUSDT | 20x | `z` is ZEC |

## RWA without a TTC (12)

These trade by their full symbol. A symbol with digits works only in the long form.

| Type | Market | PopDEX symbol | Max leverage |
| - | - | - | - |
| `aaoi` | AAOI | AAOIUSDT | 5x |
| `amat` | AMAT | AMATUSDT | 20x |
| `cxmt` | CXMT | CXMTUSDT | 5x |
| `dram` | DRAM | DRAMUSDT | 20x |
| `ewy` | EWY | EWYUSDT | 20x |
| `minimax` | MINIMAX | MINIMAXUSDT | 5x |
| `mrna` | MRNA | MRNAUSDT | 5x |
| `qqq` | QQQ (separate from TECH100, `qq`) | QQQUSDT | 20x |
| `skhy` | SKHY (separate from SKHYNIX, `skhx`) | SKHYUSDT | 20x |
| `softbank` | SOFTBANK | SOFTBANKUSDT | 5x |
| `unitree` | UNITREE | UNITREEUSDT | 5x |
| `zhipu` | ZHIPU | ZHIPUUSDT | 5x |

## Free letters

Not used yet: `f`, `r`, `y` (`v` is taken by the V symbol). No PopDEX coin starts with these letters today.

## Keeping the list right

- PINS reloads PopDEX's catalog every hour. A code whose market leaves PopDEX is refused, and a new market works at once by its full symbol.
- Before adding a code, check that it is not already a code or a full symbol of another market.
- As far as known on 2026-12-02, three TTC codes match crypto tickers outside PopDEX: `sx` (SX Network), `ao` (AO) and `at` (APRO). None is listed on PopDEX; if one is, its code needs a decision.
