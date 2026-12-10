# PINS: trade the tweet on PopDEX by posting on X

Users link their X account and their wallet once in the app (https://app.pinsider.bot);
https://pinsider.bot is the landing. After that, a trade they post on X, as a reply under any post or on its own, runs on **their
own PopDEX account**, through a trading agent they approved for that account only, with
PINS's Builder fee on each fill. The bot is `@pinsbot`.

PopDEX is the only venue.

Everything on X goes through the official X API v2 and nothing else: no third-party
readers or scrapers. PopDEX is reached over REST and RPC for trades; market making also reads
PopDEX's book and its wallets' fills over PopDEX's WebSocket (`signals.rs`).

0. **Onboarding (the app, `https://app.pinsider.bot`):** everything happens there; see Security.
   - Sign in with the wallet (Sign-In with Ethereum).
   - Connect X: X's own consent page (OAuth 2.0 with PKCE, read-only scopes), back to the
     site. PINS reads the account's id and handle once and revokes the token at once. No
     post, and the bot plays no part.
   - Two approvals signed by the wallet and sent by the page to PopDEX's RPC: a trading agent
     (`approveAgent`, this account only, 30 days) and the Builder fee (`authorizeBuilder`,
     exactly 0.005% on futures, 0 on spot). The agent can trade and cancel; it cannot withdraw
     or move funds.
   - Leave at any time: remove the agent and the fee from the same page.
1. **Mentions:** X's Filtered Stream, in real time. X filters by *who*, the bot by *what*.
   - The rule: the post mentions the bot, comes from a user who can trade (`from:<id>`), and
     is not a repost or a quote. No keywords, so turbo tokens, every market code and every
     new PopDEX market get through. Strangers are never delivered and cost nothing.
   - Rules hold up to 1,024 characters (about 34 users each; 1,000 rules allowed). The groups
     stay stable, so a sign-up or a leave changes one rule. Someone just added gets one search
     of their own a little later, for a post made while X applied the rule.
   - X pushes matches over `GET /2/tweets/search/stream`. After a drop, and at start, recent
     search (`GET /2/tweets/search/recent`, 512 characters a query, so each rule is split to
     fit) covers the gap.
   - Alternatives (`BOT_MENTIONS`): the Activity API stream (`activity`), which delivers and
     bills every mention from anyone, or the mentions poll alone (`poll`).
2. **Trade or not:** only a trade gets a reply.
   - A trade is a complete command, or a try at one: at least two of action, market and size.
   - Anything else gets no reply, no second read and no model call (a reply would cost $0.010
     for nothing).
   - **Two strikes:** a post that is a single turbo try with a digit the bot cannot read
     (`lzzz50`, `lk50`, `l0b50`, `cb50`, a percent over 100) gets no reply and counts as a
     strike, once per post. The second blocks the account: the bot ignores the user and drops
     them from the stream rules, so their posts are no longer delivered or billed. The app's
     set-up page shows the two posts and tells them to message `@pinsiderorg`; only the admin unblocks
     (`POST /admin/unblock`, see Run). Ordinary words never count.
   - Reposts, quote posts and **edited posts** are never traded (an edit has a new id, so
     trading it would trade the same command twice).
3. **Read the post:** straight from the post X delivered. `GET /2/tweets/:id` reads it again
   only for a try at a trade that may have been cut short (a long post without its note text).
4. **Parse the command** (`command.rs`, codes in `codes.rs` and `docs/market-codes.md`):
   - **Turbo**, one token in a fixed order, the whole post apart from mentions, links, emoji
     and hashtags: open `<l|s><leverage><code><amount>` (`l10b50`, `lb50`), close `c<code>`
     (`cb`). Leverage and amount are optional. The action letter always comes first, so every
     token has one reading (`sx500` is short XRP; short SpaceX is `ssx500`). A token inside a
     sentence is not read. `docs/market-codes.md` lists every form on BTC and NVDA.
   - **Long form**, words in any order and any case: `long btc 50$ 10x`, `close tsla`.
     Leverage is `25x` (or `x25`), a number after `lev`/`leverage` (`long btc 500 lev 25`), or
     the one bare whole number beside a size written as money or a percent
     (`long btc 500$ 25`, `long eth 50% 10`). Two bare numbers (`long btc 500 25`) are two
     sizes and are refused.
   - **Limit orders**, the long form only (turbo stays market orders, for speed): `limit` and
     its price (`long btc 500$ limit 44k`; `close btc limit 48k` takes profit with a
     reduce-only limit), and `cancel btc` cancels every open order in a market. Never `@44000`:
     on X that is a mention, so a post with one is refused. A limit through the price fills at
     once; otherwise the reply says it is on the book, and the limit watcher (`watch.rs`)
     follows it: it checks the order as soon as the price PINS already polls reaches the limit,
     and on a backup timer by the distance (10 min past 5%, 90 s past 1%, 20 s nearer), one
     account per 2 s with reads that give way to trades. The fill (or the end) gets a second
     reply under the same post. Orders are kept in `limits.json` beside the users store and
     followed for 7 days; after that they stay on PopDEX unfollowed.
   - **Market making (DMM)**: `make start` and `make stop`, nothing after them (the owner's
     call on 2026-12-09; `make start btc 10x` is refused with the reason). A run quotes five
     markets at 10x (`BOT_MAKER_MARKETS`, `BOT_MAKER_LEVERAGE`): BTC, ETH, gold, the S&P 500
     and the Nasdaq 100 (Vesper's four and gold), with small quotes, $25 each to start
     (`BOT_MAKER_QUOTE_USD`), or what the balance carries across the markets when that is
     less. **DMM v3 sizes each side on its own**: a side whose fills keep earning (scored 5 s
     after each fill) grows, after 20 fills, by one starting quote per 4 basis points of score,
     up to $200 (`BOT_MAKER_MAX_QUOTE_USD`); a losing side shrinks to the market's minimum;
     calm markets carry more and fast ones less (`BOT_MAKER_CALM_BPS`); with a small balance it takes as many markets as the balance carries. The whole
     balance may be spent over time on fees and small losses, never all at once. Its Builder
     fee is 0.002% of each fill (`BOT_MAKER_BUILDER_FEE`), not the trades' 0.005%. A service of
     its own (`maker.rs`), one leg per market, quotes post-only orders on the user's own
     account: flat, both sides; holding something, only the way back to flat, so a leg never
     holds more than one quote. **Priced from outside prices** (`signals.rs`): PopDEX's book
     follows Binance and OKX with a lag (about 1.4 s on BTC, measured 2026-12-09), and a quote
     left at the old price is what takers pick off. So a quote joins the touch only when the
     touch is on the safe side of a fair price (the outside price times a 30 s average of
     PopDEX's book over it), stands behind at fair otherwise, and is cancelled at once when it
     becomes too keen; the way back never sells under fair or buys over it; and when fair is
     more than 4 basis points through the touch on what a leg holds, it closes at once with a
     reduce-only market order. Each side's fills are scored 5 s later, and a side whose fills
     keep losing stands further back. Each leg looks every second at prices pushed over
     WebSockets, and at once when its fair price moves 1 basis point; its fills come pushed by
     PopDEX's account channel (up to 10 wallets per IP), else it reads its orders every 5 s
     (every 15 s besides, as a backstop). Without an outside price it quotes at the touch. For
     the least risk it pulls its quotes for 60 s when the price jumps more than 0.3% between
     two checks, and closes what it has held for 10 minutes at the market (never into the
     user's own open orders), then goes on. **It never stops on its own:** one run per user,
     until `make stop`, or until the balance can no longer carry one quote. A refusal is tried
     again, later each time. A trade of the user's own in one of its markets pulls that leg's
     quotes for 15 s, and the run goes on. When it ends, every quote is cancelled, what each
     leg holds is closed with a reduce-only market order, and one reply gives how long it ran,
     its fills, what it traded and its PnL after fees. Legs are kept in `makers.json` beside
     the users store. Off until `BOT_MAKER=on`; `make stop` always works. The research behind
     it is in `architecture/DMM.md`.
     A code or ticker that is also an everyday word or a single letter (`near`, `pump`, `u`)
     counts only when the post names no stronger market word; `a`, `an` and `at` are English
     words here.
   - **Markets:** CTC (Crypto Tag Codes, one letter: `b` BTC, `p` PEPE, `t` TRUMP), TTC
     (TradFi Tag Codes: `na` NVDA, `gd` gold, `sy` US500), long names (`bitcoin`, `nasdaq`)
     and every symbol PopDEX lists, from its live catalog.
   - **Amounts:** `50`, `50$`, `$50`, `1.5k`, `2m`, `1,500`; Persian and Arabic digits too.
     **No amount** is the whole available balance (`lb` at 1x, `l10b` at 10x, `long btc 10x`);
     in the long form only when every word is a command word, so "gonna long btc tonight" or
     "should I long btc?" is talk: no trade, no reply, no strike. A close follows the same
     rule, since it acts on the whole position ("should I close btc?" closes nothing).
     A number ending in `p` is a share of it (`l10b50p` is half at 10x; the long form also
     takes `50%`).
   - `pd`, `popdex` and `*` may be written and change nothing.
5. **Resolve:**
   - **No caps of PINS's own.** Any size, any leverage up to the market's own maximum.
   - **Leverage left out:** 1x when the size fits the available balance; above it, the
     largest whole multiple of the balance (`$1,900` on `$200` is 9x), capped by the market's
     maximum, and the size is cut to what that leverage opens with room for fees. The reply
     says when it was cut.
   - **The whole balance or a share of it:** that share of the available balance is the
     margin, at the written leverage or 1x, with room kept for fees. An open with no amount runs
     only on the whole post: if X delivered it cut short and the full text cannot be read, it
     is not executed (an amount may have been cut off).
   - **Action or market missing:** an optional local model (`model/`) may fill it, only above
     `BOT_MODEL_MIN_CONFIDENCE`. It never supplies a size or leverage.
6. **Execute** on the poster's own PopDEX account:
   - `paper`: fills at the touch from the tickers (pushed, else read), a paper balance per user.
   - `live`: a market order **sized in USD** (`marketUnit` = quote: PopDEX turns the dollars
     into a quantity at its own price), signed by the user's own agent, with the Builder fee,
     capped 10% past PopDEX's price (PopDEX's own band; the owner wants no tighter one). Leverage is read (weight 1) and set only when it changes;
     PopDEX does not lower leverage under an open position, so an add keeps the position's
     leverage and the reply says so. `close` reads the position (weight 5) and sends a
     reduce-only order for exactly that size, with the fee.
   - A mined transaction can still be a refused order: the Order precompile's event
     (`succeeded`, `code`) decides. The fill price and size come from PopDEX's order details
     (weight 5), so the reply shows the real fill.
   - The smallest trade is `BOT_MIN_TRADE_USD` ($15), checked after rounding to the market's
     lot at the polled price. The $15 was set as the break-even with X's $0.015 per command when the fee was 0.1%; at 0.005% it pays about $0.00075.
7. **Reply** to the original post through the X API (`POST /2/tweets`, the bot account's own
   keys). The text never mentions anyone: every `@` (and the full-width `＠`) is dropped, and
   anything that looks like a link is removed (a reply with a link is billed $0.20). The reply
   sends `exclude_reply_user_ids` for everyone else in the thread, so it reaches only the
   author.

Code:
- `crates/bot` (Axum, Tokio): the bot, the user store and the site's API.
- `crates/popdex`: the PopDEX client (signing, calldata cross-checked against viem, RPC with a
  send lock, REST with the shared per-IP weight budget). Its WebSocket feeds stay as library
  code; the bot does not use them.
- `apps/web` (Next.js, Tailwind): one site on two addresses. `https://pinsider.bot` (and
  `https://bot.pinsider.org`) is the landing: what PINS does, and the command shown in a
  demonstration that reads a reply as the bot does (nothing trades there). `https://app.pinsider.bot`
  is the app: set up (the wallet, X, two signatures) at `/`, and the guide at `/guide`
  (commands with the code tables, served by the server from the parser's own table, and a
  FAQ). Locally the app's pages are `/app` and `/app/guide`. It proxies `/api` to the Rust server.
- `docs/market-codes.md`: every market, its code and its maximum leverage.
- `architecture/`: `LIMITS.md` (every rate limit, cap and price PINS runs into) and
  `SCALE.md` (what 10 to 1,000,000 users need), with the X provider review.

## Markets

PopDEX's full market list comes from its API at start and then every hour, so a new listing
needs no release and no restart: it trades by its symbol at once. A refresh that fails keeps
the last good list; until the first list arrives, trades are refused with a "not loaded
yet" reply.

| Read from | What |
|---|---|
| `GET /api/v1/config/symbols` | tick, lot, minimum size and value, default leverage |
| `GET /api/v1/config/futures-tier`, every page | the first tier's leverage is the maximum (PopDEX sends 20 markets a page) |
| PopDEX's `ticker` WebSocket channel, every market | the touch, pushed on every trade and every change of the best bid or ask (no weight), for the size, the minimum, the limit band, paper fills and the reply's estimate |
| `GET /api/v1/market/tickers` | the same in one request (weight 2): every 2 s while the push is down, once a minute as its backstop, and for one market when a trade finds no current price for it |

On 2026-12-02 PopDEX listed 100 futures markets (45 crypto, 55 stocks, indices and
commodities); 59 have a code. See `docs/market-codes.md`.

## Speed

| Step | How |
|---|---|
| Mention arrives | Pushed by X over the Filtered Stream; X gives its P99 delay as about 4 to 5 s |
| Read | From the pushed post; no extra request unless the text may be cut short |
| The user's venue | Warm before the mention arrives: the agent key is opened from its seal once, when the user becomes ready. A mention costs one map lookup to reach it |
| Open | One leverage read (weight 1), an `updateLeverage` only when it changes, the order sized in USD (no price read), the receipt checked every 50 ms, the order's details (weight 5) |
| Close | One position read (weight 5), the order, the receipt, the details |
| Balance | Read (weight 1) only when the post wrote no leverage |
| Budget | PopDEX allows 1,200 weight a minute per IP, shared by REST and RPC: the ticker backstop uses about 2, and a trade about 22 (a transaction send weighs 10) |
| Many mentions | Different authors run in parallel; one author's commands keep their order |

Trades use no account WebSocket: PopDEX allows 10 connections and 10 account wallets per IP,
which would stop the bot at a handful of users. Prices take one connection (every market's
ticker, for everyone). Market making uses two more (PopDEX's book of its markets, and its
wallets' fills) plus Binance and OKX for the outside prices; a wallet past the tenth reads its
orders instead.

Run it on a server near these services, not a home connection, and always with `--release`.

## Run

On a server, use Docker (see Deploy). To run on your own machine:

Requires Rust stable and Node 22 with pnpm. On macOS with an unaccepted Xcode licence,
export `DEVELOPER_DIR=/Library/Developer/CommandLineTools` first.

Two processes: the Rust server (the bot and the site's API) and the site. Every setting is
listed, with comments, in `.env.example`. You need, from the X Developer Console, an app on
pay-per-use (ideally created by the bot account itself) with its permissions set to Read
and write.

```bash
cp .env.example .env                            # fill it in; it is never committed
set -a; source .env; set +a
cargo run --release -p bot                      # the bot and the API on 127.0.0.1:8080
```

```bash
pnpm install
pnpm --dir apps/web dev                         # the site on http://127.0.0.1:3100
```

That runs in paper mode with replies written to the log. Open the site at exactly
`http://127.0.0.1:3100`: the landing is `/`, the app's pages `/app` (set up) and `/app/guide`.
The wallet sign-in is bound to the site's address (`BOT_PUBLIC_URL`), and X accepts
`127.0.0.1`, not `localhost`, as a local callback.

- **The master key:** losing it loses every sealed agent (users approve again); leaking it
  together with the user store exposes the agents (they can trade, not withdraw). Keep it in
  a secret store, never in the repository.
- **The Builder account:** only its address is set here; its key never goes on this server.
  PopDEX needs at least $1,000 of equity in it; the owner claims the fees with
  `withdrawBuilderFee()`.
- **Account check:** at start `GET /2/users/me` reads the account the keys belong to. The
  program refuses to start if it is not `THE_BOT_HANDLE`.
- **Rules:** the program keeps the app's Filtered Stream rules in line with the users (tags
  starting `bot`), leaves other rules alone with a warning (what they match is delivered and
  billed too), and needs nothing switched off on exit.
- **Health:** `curl http://127.0.0.1:8080/health`.
- **Unblocking a user** (with `BOT_ADMIN_TOKEN` set; the endpoint is on the server's own port,
  never proxied): `docker compose exec server curl -s -X POST localhost:8080/admin/unblock
  -H "authorization: Bearer $BOT_ADMIN_TOKEN" -H 'content-type: application/json'
  -d '{"x":"theirhandle"}'`. Their strikes are cleared and the stream rules take them back.

Posting replies publicly and executing live each need their own lock, on purpose:

```bash
# public replies
export BOT_REPLY_MODE=post
export BOT_X_ALLOW_POST=pinsbot    # must equal THE_BOT_HANDLE

# live execution, on each user's own account
export BOT_EXEC_MODE=live
export BOT_ALLOW_SEND=testnet      # must equal POPDEX_NETWORK
```

### All settings

| Variable | Default | Meaning |
|---|---|---|
| `X_API_KEY`, `X_API_SECRET`, `X_ACCESS_TOKEN`, `X_ACCESS_SECRET` | required | the app's keys and the bot account's tokens (OAuth 1.0a) |
| `X_BEARER_TOKEN` | required with a stream | the app's Bearer token: both streams, the rules and the catch-up search |
| `X_CLIENT_ID`, `X_CLIENT_SECRET` | required | the app's OAuth 2.0 Client ID and Secret, for "Connect X". Register `https://<your domain>/api/x/callback` for each address the site answers on (and `http://127.0.0.1:3100/api/x/callback` for local tests) |
| `THE_BOT_HANDLE` | required | the bot handle (`pinsbot`); checked against the keys at start |
| `BOT_ALLOWED_AUTHORS` | required | X user ids who may use PINS (a closed beta), or `*` for anyone. Checked when linking and on every trade |
| `BOT_MASTER_KEY` | required | 64 hex characters; seals the agent keys (`openssl rand -hex 32`) |
| `BOT_BUILDER_ADDRESS` | required with a fee | the Builder account that receives the fee (its address only) |
| `BOT_BUILDER_FEE` | `0.00005` | the fee on each trade's fill (0.005%), 0 to 0.001 (PopDEX's futures maximum, 0.1%); `0` charges none |
| `BOT_MIN_TRADE_USD` | `15` | the smallest position, after rounding to the lot. There is no maximum of PINS's own |
| `BOT_PUBLIC_URL` | `http://127.0.0.1:3100` | the site as users open it (https, or plain http only on 127.0.0.1 or localhost); several, comma-separated, when it answers on more than one (the landing's and the app's), the main one first: each address serves the whole site, and each needs its `/api/x/callback` registered in the X app |
| `BOT_SESSION_SECRET` | random per start | signs the session cookies; set it so sign-ins survive a restart |
| `BOT_AGENT_EXPIRY_DAYS` | `30` | how long an approved agent lasts; the site offers a renewal in the last 7 days |
| `BOT_USERS_FILE` | `bot-users.redb` | the user store, an embedded database (owner-only permissions; one process at a time) |
| `BOT_AUDIT_FILE` | `bot-audit.log` | every sign-in, link and setup change, without secrets |
| `THE_BOT_USER_ID` | read from the keys | only needed if `GET /2/users/me` cannot be reached at start |
| `BOT_MENTIONS` | `filtered` | `filtered`, `activity` or `poll` (see Mentions) |
| `BOT_STREAM_REPLIES` | `on` | `activity` only: also subscribe to replies addressed to the bot |
| `BOT_POLL_MS` | `30000` with a stream, `3000` for `poll` | how often the catch-up search (while a gap is open) or the mentions poll runs |
| `BOT_MAX_AGE_SECS` | `600` | older mentions are never executed |
| `BOT_EXEC_MODE` | `paper` | `paper` or `live` |
| `POPDEX_NETWORK` | `testnet` | `testnet` or `mainnet` |
| `BOT_ALLOW_SEND` | unset (locked) | live only: must equal `POPDEX_NETWORK` |
| `BOT_PAPER_BALANCE` | `1000` | paper balance in USD, per user |
| `BOT_REPLY_MODE` | `log` | `log` or `post` |
| `BOT_X_ALLOW_POST` | unset (locked) | post only: must equal the bot handle |
| `BOT_MODEL_URL` | none (model off) | e.g. `http://127.0.0.1:8090` |
| `BOT_MODEL_MIN_CONFIDENCE` | `0.85` | below this a model answer is ignored |
| `BOT_STATE_FILE` | `bot-state.log` | ids of handled mentions; a restart never re-executes them |
| `BOT_ADMIN_TOKEN` | unset (off) | turns on `POST /admin/unblock` on the server's own port |
| `BOT_ADMIN_HANDLE` | `pinsiderorg` | the X account blocked users are told to message |
| `BOT_MAKER` | `off` | `on` lets users start market making (`make start`); `make stop` always works |
| `BOT_MAKER_MARKETS` | `BTC,ETH,XAU,US500,TECH100` | the markets a run quotes (PopDEX's names) |
| `BOT_MAKER_LEVERAGE` | `10` | every leg's leverage (a market's maximum when lower) |
| `BOT_MAKER_EDGE_BPS` | `0` | how far on the safe side of the fair price a quote must be to join the touch |
| `BOT_MAKER_WAKE_BPS` | `1` | a move of the fair price this large checks a leg at once |
| `BOT_MAKER_TAKER_EXIT_BPS` | `4` | holding, when the fair price is this far through the touch, close at once; `0` never |
| `BOT_MAKER_BUILDER_FEE` | `0.00002` (0.002%) | the Builder fee on market making orders, 0 to 0.001; `0` charges none |
| `BOT_MAKER_CHECK_MS` | `1000` | how often a leg looks at its quotes (at least 200) |
| `BOT_MAKER_REQUOTE_BPS` | `1` | how far behind where it should be a quote may fall before it moves, in basis points |
| `BOT_MAKER_QUOTE_USD` | `25` | each quote's size in USD, or what the balance carries when that is less (raised to the market's minimum) |
| `BOT_MAKER_PAUSE_BPS` | `30` | a price jump between two checks larger than this (basis points) pulls the quotes for 60 s; `0` never |
| `BOT_MAKER_MAX_HOLD_MIN` | `10` | what a run has held this long is closed at the market; `0` never |
| `POPDEX_WEIGHT_LIMIT` | `1200` | PopDEX's request weight a minute for this server's IP; background reads give way at 7/12 of it. Set it when PopDEX raises the limit |
| `BOT_BIND` | `127.0.0.1:8080` | the API and the health endpoint (keep it on localhost) |
| `BOT_API_URL` (the site) | `http://127.0.0.1:8080` | where the site proxies `/api` |

### Security

- **The user's wallet signs every setup step, and the site sends it.** The server prepares the
  exact call, gives the page typed data only for calls it prepared for that wallet, checks the
  signature is that wallet's, and reads PopDEX afterwards. It never signs or sends for a
  user's wallet.
- **Agents can trade, never withdraw:** approved for one account only (`isGlobal = false`),
  named `PINS`, with an expiry, rotated with `replaceAgent` rather than approved twice. The
  signer refuses any call for another account, and any call outside orders and leverage.
- **Agent keys are sealed:** a fresh key per approval, sealed with AES-256-GCM under a per-key
  data key, itself sealed with `BOT_MASTER_KEY`, bound to the wallet, the agent and its role.
- **The user store:** an embedded database with owner-only permissions that only one process
  can open; each change is written before it is visible, and only the users it changed.
- **Connect X proves the account on X's own page:** OAuth 2.0 with PKCE, scopes
  `tweet.read users.read` only, the token revoked right after reading the account. A flow
  works once and only in the browser that started it. One X account trades one wallet.
- **Sign-in:** Sign-In with Ethereum, bound to this site's domain **and URI**, a nonce used
  once, a stateless session token.
- **The site:** sessions in an HttpOnly, SameSite=Strict cookie (Secure on https); every write
  needs the `x-bot` header and the site's own Origin; a strict CSP (network calls only to the
  site and PopDEX's RPC), no framing, no referrer; 16 KB bodies; rate limits on sign-in, X
  connections, setup steps, signing and unlinking.
- **Replies:** never mention anyone and never carry a link (see step 7).
- **What a compromise could do:** someone with the master key and the user store could trade
  (not withdraw) users' accounts until the agents are revoked. Someone who takes over a user's
  X account could trade that user's account with no cap of PINS's own (each market's maximum
  applies); taking the user off `BOT_ALLOWED_AUTHORS` stops it at once, and users can revoke
  from the site or on PopDEX.

### Costs

X pay-per-use prices, from X's pricing page (checked 2026-12-02; X can change them):

| What | When | Price |
|---|---|---|
| A post the Filtered Stream delivers (default) | every mention of the bot from a user who can trade, trade or not; strangers, reposts and quotes are not delivered | $0.005 |
| A post the catch-up search returns | after a drop, at start, and once for a user just added | $0.005 |
| A post the Activity API stream delivers (`activity`) | every mention, from anyone | $0.005 |
| A mention from the mentions poll | every mention returned | $0.001 if the bot account owns the developer app (owned read) |
| A post read by id | only for a try at a trade that may be cut short | $0.005 |
| A reply | only for trades (executed or refused) | $0.010 (a reply to a post that mentioned the bot) |
| Connect X | once per user | $0.010 |

X bills a post once per UTC day, so a post seen by both a stream and a search is billed once.

PINS's income is the Builder fee: 0.005% of each trade's fill (the team's call on 2026-12-09;
it was 0.1%), so $0.00075 on a $15 trade and $0.05 on $1,000, at open and again at close, and
0.002% on market making.

### Needs a live test

Each needs the owner's go (no real order and no public post without it):
- **PopDEX (one testnet order):** a market order sized in USD (`marketUnit` = quote), the
  self-trade byte on `placeOrder` (one page of PopDEX's docs says bytes 8 to 31 must be zero,
  its table says byte 9 is used), the order event and the order details as read here, the
  Builder fee arriving.
- **PopDEX onboarding from a real wallet:** `approveAgent` and `authorizeBuilder` sent from the
  browser, the agent list's name reading back as `PINS`.
- **X (one real reply):** `exclude_reply_user_ids` keeping others out of "Replying to" (X's
  API spec passes it through, unlike `auto_populate_reply_metadata`, which it drops).
- **X rules:** `from:` with numeric ids, `@pinsbot` on a reply to one of the bot's posts, the
  push delay of each stream, a pushed long post carrying its note text.

### Optional model sidecar

```bash
pip install "gliner2[local]"
python model/decide_server.py           # serves POST /decide on 127.0.0.1:8090
export BOT_MODEL_URL=http://127.0.0.1:8090
```

## Deploy

Everything runs on one Linux server with Docker: three containers from `docker-compose.yml`.

| Container | What | Reachable from |
|---|---|---|
| `caddy` | HTTPS for the domain (Let's Encrypt); sends `/api` to `server` and the rest to `web` | the internet, ports 80 and 443 |
| `web` | the site (Next.js standalone) | `caddy` only |
| `server` | the bot and the site's API (`/health` stays internal) | `caddy` only |

1. Point the domain (`pinsider.bot`) at the server: an A record, and AAAA for IPv6.
2. Open ports 80 and 443. Caddy needs 80 for the certificate challenge.
3. Install Docker with its Compose plugin.
4. Get the code and the settings:

   ```bash
   git clone <this repository> pins && cd pins
   cp .env.example .env
   chmod 600 .env                                 # then fill it in
   ```

5. Start it:

   ```bash
   docker compose up -d --build
   ```

6. Check it:

   ```bash
   docker compose ps
   docker compose logs -f server
   docker compose exec server curl -s localhost:8080/health
   ```

To update, run `git pull`, then `docker compose up -d --build` again. The server stops
cleanly on SIGTERM; the catch-up search covers the restart, and the claim log keeps every
post from running twice.

- **Data:** the `bot-data` volume holds the user store (`users.redb`), the audit log and the
  claim log. Back it up regularly. Keep `BOT_MASTER_KEY` backed up separately, never with them.
- **One server at a time:** X's Filtered Stream allows one connection per app, PopDEX's budget
  is per IP, and the user store opens in one process only.
- **The locks:** `BOT_EXEC_MODE=live` with `BOT_ALLOW_SEND`, and `BOT_REPLY_MODE=post` with
  `BOT_X_ALLOW_POST`.

### On the Pinsider server (behind k3s)

`pinsider.bot` runs on the Pinsider server's k3s, behind its Traefik ingress like
pinsider.org, stage and kit (k3s owns ports 80 and 443 there, so the Caddy setup above is not
used). `deploy/k3s/pins.yaml` is the whole setup, a template `pins-deploy` fills in:

| Part | In k3s | Updates |
|---|---|---|
| `pins-web` | two replicas | rolling: a new pod must pass its health check before an old one leaves, and an old one drains 5 s first. No gap, and the bot is never touched |
| `pins-server` | one process (one X stream per app, one store file), on the `pins-data` volume | replaced only when the server itself changes: the new pod starts while the old one stops and takes the store over the moment it is free, a handover of a few seconds in which the API answers 503 and the site retries on its own; the catch-up search covers mentions meanwhile |

Settings come from the secret `pins-env` (the server's `.env`).

**Domains:** one site on three addresses. `https://pinsider.bot` and `https://bot.pinsider.org`
are the landing, with no redirect between them. `https://app.pinsider.bot` is the app (set up
at `/`, the guide at `/guide`). It is the same site: its pages live under `/app` in `apps/web`,
and that address serves them without the prefix. The manifest's `BOT_PUBLIC_URL` lists all
three, so the wallet sign-in and Connect X work on each (every `/api/x/callback` is registered
in the X app).
`www.pinsider.bot` (a CNAME to the apex) redirects to `https://pinsider.bot` permanently, path
kept. `www.app.pinsider.bot` is reserved for later (in the certificate, not routed).
Cloudflare proxies the zone in SSL mode **Full** and serves the public certificates; the
origin serves self-signed ones like the other Pinsider sites, valid ten years:

```bash
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/O=Pinsider/CN=pinsider.bot" \
  -addext "subjectAltName=DNS:pinsider.bot,DNS:www.pinsider.bot,DNS:app.pinsider.bot,DNS:www.app.pinsider.bot" \
  -keyout key.pem -out cert.pem
kubectl -n pinsider create secret tls pins-tls --cert cert.pem --key key.pem    # then delete the two files
```

Cloudflare's free certificate covers the apex and one level below it, so `www.app.pinsider.bot`
needs Cloudflare's Advanced Certificate Manager (or a public certificate on the origin with the
record set to DNS only) before it can answer over HTTPS.
After changing `.env` on the server:

```bash
kubectl -n pinsider create secret generic pins-env --from-env-file=/root/pins/.env --dry-run=client -o yaml | kubectl apply -f -
kubectl -n pinsider rollout restart deploy/pins-server
```

## CI/CD

`.github/workflows/ci-cd.yml` checks every push and pull request, and ships every push to
`main` that changes a part:

1. **Plan:** which parts changed since their last release, and their next versions.
2. **Checks**, only for what changed: Rust (fmt, clippy, tests) for the server, typecheck and
   build for the site. The site's and the server's images build in parallel (main only).
3. **Deploy**, only when every check passed, one at a time: the images go over SSH to
   `pins-deploy` on the server (`deploy/k3s/pins-deploy`, the only command the CI key may run),
   which imports them into k3s, applies the manifest with the new image for each part shipped
   and the live image for the rest, waits for the rollout, checks the live site and API through
   Traefik, and rolls every changed part back if anything fails.
4. **Tags** and a GitHub release, only once the release is live.

A change to the site ships only the site, and a change to `docs/` or `architecture/` ships
nothing. Run the workflow by hand from the Actions tab to ship
a part again (`parts: all`) or take a bigger version step. On the server, `pins-deploy status`
shows what is live and `/var/lib/pins/history.log` every release.

## Versioning

Each part has its own version and the whole app has one, all kept as git tags by
`scripts/release.mjs`:

| | Tags | Moves when | Floor |
|---|---|---|---|
| server | `server/vX.Y.Z` | `crates/`, `Cargo.toml`, `Cargo.lock` or its Dockerfile changed | `Cargo.toml` workspace version |
| web | `web/vX.Y.Z` | `apps/web/`, the pnpm workspace files or its Dockerfile changed | `apps/web/package.json` |
| app | `vX.Y.Z`, with a GitHub release | any part ships, or `deploy/k3s/` changed | root `package.json` |

A release moves a patch by default; a commit in its range that says `[minor]` or `[major]`
(or `BREAKING CHANGE`) moves it further, and the app moves as far as its biggest part. Raise a
floor to jump (to 1.0.0 for the launch, say). `pnpm release:plan` shows what the next release
would be. The site's footer shows what is live (app, web and server), `/api/config` and
`/health` carry the server's, and every image is labelled with its version and commit.

## Test

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
pnpm --dir apps/web typecheck
```

`crates/bot/tests/flow.rs` runs the whole flow against stand-ins for the X API, PopDEX's REST
and the model. Covered, among others: turbo and long-form trades end to end, the leverage
rule and refusals, the minimum after lot rounding,
replies that never mention anyone, quote and edited posts skipped, onboarding on the site end
to end, each user trading only their own account, the Filtered Stream rules (no keywords,
stable groups, catch-up queries within 512 characters), every page of PopDEX's leverage
tiers, and the Activity API stream.

`crates/popdex` checks calldata against viem (`tools/xcheck`) and decodes a refused order from
a receipt.

## Behaviour worth knowing

- **Only linked users on the allowlist trade, each on their own account.** Posts from anyone
  else are ignored without a reply (with the Filtered Stream they are never delivered).
- **Only trades are answered.** Everything else is left unanswered and not claimed.
- **At most once per post:** its id is written and synced to `BOT_STATE_FILE` before anything
  is executed; edits are never traded.
- **Missed posts:** after a drop the stream reconnects with X's recommended backoff and
  recent search covers the gap; the state file drops repeats.
- **Age from the post id:** a post's age comes from its id, so `BOT_MAX_AGE_SECS` never
  depends on a date field's format.
- **Replies are never retried,** so a reply can never be posted twice.
- **X's write limits apply to the bot account** whatever the code does.

## Removed or disabled

| Disabled or limited | How |
|---|---|
| PopDEX WebSocket feeds | Used by market making only (`signals.rs`): the book of its markets and its wallets' fills; trades read REST and RPC |
| Trade caps (`BOT_MAX_TRADE_USD`, `BOT_MAX_LEVERAGE`) | Removed on the owner's decision; each market's own maximum applies |

| Kept on purpose | Why |
|---|---|
| `BOT_ALLOW_SEND` and `BOT_X_ALLOW_POST` locks, paper and log defaults | The owner's rule: nothing trades or posts publicly without an explicit go |
| `BOT_ALLOWED_AUTHORS` | A closed beta by default |
| `tools/xcheck` | Checks PopDEX calldata byte for byte against viem |

The earlier product (volume quoting, the strategy engine, the full web app, the store) is on
the `m6-x` branch.
