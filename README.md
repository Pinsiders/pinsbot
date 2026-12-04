
Users link their X account and their wallet once on the site. After that, a trade they post
on X runs on **their own account**, through a trading agent they approved for that account
names no exchange trades there; `p`, `pd`, `popdex` or `*` sends it to PopDEX.

Everything on X goes through the official X API v2 and nothing else: no third-party
readers or scrapers.

0. **Onboarding (the site, `apps/web`):** everything happens on the site; see Security.
   - Sign in with the wallet (Sign-In with Ethereum).
   - Connect X: X's own consent page (OAuth 2.0 with PKCE, read-only scopes), back to the
     site. redart reads the account's id and handle once and revokes the token at once. No
     post, and the bot plays no part.
   - Per venue, two approvals signed by the wallet, each venue on its own:
       builder fee (`approveBuilderFee`, exactly 0.1%). The wallet signs typed data and the
     - PopDEX: a trading agent (`approveAgent`, this account only, 30 days) and the Builder
       fee (`authorizeBuilder`, exactly 0.1% on futures, 0 on spot), sent by the page to
       PopDEX's RPC.
     - Either agent can trade and cancel; neither can withdraw or move funds.
   - Leave at any time, per venue: remove the agent and the fee from the same page.
1. **Mention monitoring:** X's Filtered Stream, in real time, reading trades only.
   - Rules that X applies before delivery: the post mentions the bot, contains an action
     word (`long`, `short`, `close`) **and** a market the parser reads, comes from a user who
     can trade (`from:<id>`), and is not a repost or a quote. Nothing else is ever
     delivered, so `@bot btc to the moon` or `@bot long day` costs nothing. With the local
     model on (`REDART_MODEL_URL`), an action word or a market is enough, so the model can
     fill the other.
   - The rules follow the users: someone who finishes onboarding is added within a second,
     someone who leaves is removed, without a restart.
   - Chatter, questions and strangers are never delivered, so they are never read or
     billed.
   - X pushes matches over `GET /2/tweets/search/stream`. After a drop, and at start, recent
     search (`GET /2/tweets/search/recent`) with the same rules covers the gap.
   - Alternatives (`REDART_MENTIONS`): the Activity API stream (`activity`), which delivers
     and bills every mention, or the mentions poll alone (`poll`).
2. **Trade or not:** only a trade gets a reply.
   - A trade is a complete command, or a try at one: at least two of action, market and
     size.
   - Anything else gets no reply, no second read and no model call; so does a post that
     names two exchanges, and a `long` or `short` with no size (`@bot long btc`): the size
     is never guessed, and a reply would cost $0.010 for nothing.
3. **Read the post:**
   - The command is read straight from the post X delivered.
   - `GET /2/tweets/:id` reads the post again only for a try at a trade that is not complete
     and may have been cut short (a long post delivered without its note text; the
     Filtered Stream and the searches always ask for the note text).
4. **Parse the command:** case-insensitive, any word order.
     `close btc *` (PopDEX).
   - Actions: `long`, `short`, `close`.
     exchanges is never executed and gets no reply (a reply costs $0.010), like chatter.
   - Markets: `btc`, `eth`, `us500`, `us100` (and their usual names), for now. Every market
     both exchanges list is already loaded (see Markets below); naming the others in a post
     is the next step.
   - Size in USD (`10`, `10$`, `$10`, `1.5k`, `1,500`); leverage optional (`10x`).
5. **Smart resolution:**
   - **Leverage left out:** 1x when the size fits the available balance. Otherwise the
     implied leverage `ceil(size / available)` is used, if it is within the venue's maximum
     and `REDART_MAX_LEVERAGE`; above that the trade is refused with the number it would need.
   - **Action or market missing:** a small local structured model (`model/`, GLiNER2.5-Decide)
     may fill it, only above `REDART_MODEL_MIN_CONFIDENCE`. It never supplies a size or leverage
     and never settles a conflict (two markets, two sizes).
   default).
   - `paper`: fills at the live touch from that venue's public price feed, a paper balance
     per user and venue.
     market order), signed by the user's own API wallet, carrying redart's builder fee
     (`f: 100`, 0.1%). Leverage is set (cross) only when it changes. `close` reads the
     and ETH; US500 and US100 trade on PopDEX only.
   - `live` on PopDEX: a market order signed by the user's own agent, carrying redart's
     Builder fee; `close` is a reduce-only market order for the whole position (the fee
     applies there too).
   - The smallest trade is `REDART_MIN_TRADE_USD` ($15) of position size, checked after the
     0.1% fee, $15 pays for X's $0.015 per command. The refusal names the smallest amount
     that works at that price.
   - A user set up on one venue who names the other gets the reason and a hint (`add p to
     trade on PopDEX`, or `leave out p`).
7. **Reply:** to the original post through the X API (`POST /2/tweets`, OAuth 1.0a, the bot
   account's own keys).

Code:
- `crates/redart` (Axum, Tokio): the bot, the user store and the site's API.
  byte against the official Python SDK's test vectors, typed data for the user's wallet, warm
  HTTP with a send lock and the per-IP weight budget, the `bbo` price feed).
- `crates/popdex`: the PopDEX client (signing, calldata cross-checked against viem, RPC with
  a send lock, REST, book feed).
- `apps/web` (Next.js, Tailwind): the site, in @redartbot's look (X's black, the logo's red):
  what redart does, setup per exchange, how to write a trade (with "Post on X" links), and
  a FAQ. It proxies `/api` to the Rust server. The logo and its derived icons and social
  card are in `apps/web/public/brand` and `apps/web/app`.

## Markets

Each exchange's full market list comes from its own API, at start and then every hour, so
a new listing or a changed spec needs no release and no restart. A refresh that fails keeps
the last good list; until the first list arrives, trades on that exchange are refused with
a "not loaded yet" reply.

| Exchange | Read from | Markets (2026-11-28) |
|---|---|---|
| PopDEX | `GET /api/v1/config/symbols` (tick, lot, minimum size and value) and `GET /api/v1/config/futures-tier` (the first tier's leverage is the maximum) | 99 on mainnet, 101 on testnet |

- A market is a canonical ticker ("BTC", "TSLA"), the same on both lists; PopDEX's
  `TECH100` is redart's `US100`.
- The price feeds follow the markets a post can name today (BTC, ETH, US500, US100).
- The sizing checks each market's own minimum value and minimum size, raised to
  `REDART_MIN_TRADE_USD`, and its own leverage limit.

## Speed

Built for the lowest latency from a mention to the trade and the reply:

| Step | How |
|---|---|
| Mention arrives | Pushed by X over the Filtered Stream as it matches; no polling wait. X gives the Filtered Stream's P99 delay as about 4 to 5 s; the Activity API's delay is not published, so it stays available to compare live |
| Read | From the pushed post; no extra request unless the text is incomplete |
| The user's venue | Warm before the mention arrives: the agent key is opened from its seal once, when the user becomes ready (PopDEX's account channel is already connected too). A mention costs one map lookup to reach it |
| Fee and minimum | No extra work: the fee rides on the same order, the minimum is checked in memory |
| PopDEX order | Signed locally, sent, receipt checked every 50 ms. Leverage is set only when it changes |
| Reply | Sent as soon as the order is confirmed |
| Many mentions | Different authors run in parallel; one author's commands keep their order |

Measured in-process (release build, local stand-ins, `processing_time_per_mention`):

| Path | p50 per mention |
|---|---|
| Paper fill | about 3.0 ms (p95 about 4.0 ms) |

That covers the claim written and synced to disk, parse, resolve, signing, the order and a
signed reply. The rest is the network:
- how fast X pushes the post (each pushed post logs `pushed N ms after it was posted`,
  measured from the time in the post id, for either stream);
- the reply call.

Run it on a server near these services rather than a home connection, and always with
`--release`.

## Run

On a server, use Docker (see Deploy). To run on your own machine:

Requires Rust stable and Node 22 with pnpm. On macOS with an unaccepted Xcode licence,
export `DEVELOPER_DIR=/Library/Developer/CommandLineTools` first.

Two processes: the Rust server (the bot and the site's API) and the site. Every setting is
listed, with comments, in `.env.example`. You need, from the X Developer Console, an app on
pay-per-use (ideally created by the bot account itself; see Costs) with its permissions
set to Read and write.

```bash
cp .env.example .env                            # fill it in; it is never committed
set -a; source .env; set +a
cargo run --release -p redart                   # the bot and the API on 127.0.0.1:8080
```

```bash
pnpm install
pnpm --dir apps/web dev                         # the site on http://127.0.0.1:3100
```

That runs in paper mode with replies written to the log, with real-time mentions on. Open
the site at exactly `http://127.0.0.1:3100`: the wallet sign-in is bound to the site's
address (`REDART_PUBLIC_URL`), and X accepts `127.0.0.1`, not `localhost`, as a local
callback.

- **The master key:** losing it loses every sealed agent (users approve again); leaking it
  together with the users file exposes the agents (they can trade, not withdraw). Keep it
  in a secret store, never in the repository.
- **The Builder account:** one address for both venues by default (or
  key never goes on this server.
    (the server logs a warning at start when it has less). Fees arrive in its account.
  - PopDEX: it needs at least $1,000 of equity; the owner claims the fees with
    `withdrawBuilderFee()`.
- **The site's address:** on your machine the site proxies `/api` to the Rust server
  (`REDART_API_URL` on the site's side, default `http://127.0.0.1:8080`). On a server, Caddy
  sends `/api` to it directly (see Deploy).
- **Account check:** at start `GET /2/users/me` reads the account the keys belong to. The
  program refuses to start if it is not `REDART_BOT_HANDLE`.
- **Rules:** the program keeps the app's Filtered Stream rules in line with the users (tags
  starting `redart`). It adds what is missing, deletes its own stale rules, and leaves
  other rules alone with a warning, since what they match is delivered and billed too.
  Nothing has to be switched off on exit: the stream bills what it delivers, and with no
  stream open nothing is delivered.
- **Activity API (`REDART_MENTIONS=activity`):** the program subscribes the app to mentions
  and replies for the bot (tag `redart`), or finds the subscriptions from an earlier
  run. To retire them, list them with `GET /2/activity/subscriptions` and delete each with
  `DELETE /2/activity/subscriptions/:id`.
- **Health:** `curl http://127.0.0.1:8080/health` shows whether the stream is connected,
  how many users there are and how many can trade, and the last handling time in ms.

Posting replies publicly and executing live each need their own lock, on purpose:

```bash
# public replies
export REDART_REPLY_MODE=post
export REDART_X_ALLOW_POST=yourbot    # must equal REDART_BOT_HANDLE

# live execution, on each user's own accounts; each venue has its own lock
export REDART_EXEC_MODE=live
export REDART_ALLOW_SEND=testnet      # PopDEX: must equal POPDEX_NETWORK
```

### All settings

| Variable | Default | Meaning |
|---|---|---|
| `X_API_KEY`, `X_API_SECRET`, `X_ACCESS_TOKEN`, `X_ACCESS_SECRET` | required | the app's keys and the bot account's tokens (OAuth 1.0a): the account check, post reads, mentions poll, subscriptions, replies |
| `X_BEARER_TOKEN` | required with a stream | the app's Bearer token: both streams, the rules and the catch-up search |
| `X_CLIENT_ID`, `X_CLIENT_SECRET` | required | the app's OAuth 2.0 Client ID and Secret, for "Connect X" on the site. Register `https://<your domain>/api/x/callback` (and `http://127.0.0.1:3100/api/x/callback` for local tests) as callback URLs in the app's User authentication settings |
| `REDART_BOT_HANDLE` | required | bot handle; checked against the keys at start |
| `REDART_ALLOWED_AUTHORS` | required | X user ids who may link an account (a closed beta), or `*` for anyone. Each linked account trades only its own wallet |
| `REDART_MASTER_KEY` | required | 64 hex characters; seals the agent keys (`openssl rand -hex 32`) |
| `REDART_BUILDER_FEE` | `0.001` | PopDEX's fee on each fill as a fraction, 0 to 0.001 (PopDEX's futures maximum, 0.1%); `0` charges none |
| `REDART_MIN_TRADE_USD` | `15` | the smallest position, after rounding to the lot |
| `REDART_PUBLIC_URL` | `http://127.0.0.1:3100` | the site as users open it: the wallet sign-in names it, requests must come from it, and Connect X returns to `<it>/api/x/callback`. https, or plain http only on 127.0.0.1 or localhost |
| `REDART_SESSION_SECRET` | random per start | signs the session cookies (64+ hex characters); set it so sign-ins survive a restart |
| `REDART_USERS_FILE` | `redart-users.json` | the user store (owner-only file permissions) |
| `REDART_AUDIT_FILE` | `redart-audit.log` | every sign-in, link and setup change, without secrets |
| `REDART_BOT_USER_ID` | read from the keys | the bot's own id; only needed if `GET /2/users/me` cannot be reached at start |
| `REDART_MENTIONS` | `filtered` | `filtered`: the Filtered Stream, only trades from users who can trade are read. `activity`: the Activity API stream plus the mentions poll, every mention is read and billed. `poll`: the mentions poll alone |
| `REDART_STREAM_REPLIES` | `on` | `activity` only: also subscribe to replies addressed to the bot (`post.reply.create`) |
| `REDART_POLL_MS` | `30000` with a stream, `3000` for `poll` | at least 3000 (X allows 300 mentions reads per 15 minutes per user). With `filtered`: how often the catch-up search runs while a gap is open, at least 2 s per rule (X allows 450 searches per 15 minutes); with the stream up and no gap it does not run. An empty read costs nothing |
| `REDART_MAX_AGE_SECS` | `600` | older mentions are never executed |
| `REDART_EXEC_MODE` | `paper` | `paper` or `live` |
| `POPDEX_NETWORK` | `testnet` | `testnet` or `mainnet` |
| `REDART_ALLOW_SEND` | unset (locked) | PopDEX, live only: must equal `POPDEX_NETWORK` |
| `REDART_PAPER_BALANCE` | `1000` | paper balance in USD, per user and venue |
| `REDART_MAX_TRADE_USD` | `100` | largest size per command |
| `REDART_MAX_LEVERAGE` | `20` | leverage cap, never above the venue's maximum |
| `REDART_REPLY_MODE` | `log` | `log` or `post` |
| `REDART_X_ALLOW_POST` | unset (locked) | post only: must equal the bot handle |
| `REDART_MODEL_URL` | none (model off) | e.g. `http://127.0.0.1:8090` |
| `REDART_MODEL_MIN_CONFIDENCE` | `0.85` | below this a model answer is ignored |
| `REDART_STATE_FILE` | `redart-state.log` | ids of handled mentions; a restart never re-executes them |
| `REDART_BIND` | `127.0.0.1:8080` | the API and the health endpoint (keep it on localhost) |
| `X_API_BASE` | `https://api.x.com` | for tests |
| `RUST_LOG` | `info` | log level |
| `REDART_API_URL` (the site) | `http://127.0.0.1:8080` | where the site proxies `/api` |

### Security

- **The user's wallet signs every setup step, and the site sends it.** The server never
  signs or sends for a user's wallet.
    (`extraAgents`, `maxBuilderFee`) to see what took effect.
  - PopDEX: the server prepares the exact call, gives the page typed data only for calls it
    prepared for that wallet, checks the signature is that wallet's, and reads PopDEX
    afterwards.
- **Agents can trade, never withdraw.**
    (`valid_until`). A named one, so the user's own unnamed API wallet is left alone. A
    renewal approves a new agent under the same name, which replaces the old one; the old
    withdrawals and transfers need the user's own signature.
  - PopDEX: approved for one account only (`isGlobal = false`), named `REDART` (one of the
    account's 10 agent slots), with an expiry, and rotated with `replaceAgent` rather than
    approved twice. The signer refuses any call for another account, and any call outside
    orders and leverage.
- **Agent keys are sealed:** a fresh key per approval, sealed at once with AES-256-GCM under
  a per-key data key, itself sealed with `REDART_MASTER_KEY`, bound to the wallet, the
  key is opened once, when the user becomes ready, and dropped from the store when the agent
  is revoked or expires.
- **Connect X proves the account on X's own page:** OAuth 2.0 with PKCE, scopes
  `tweet.read users.read` only (nothing that can post, follow or read DMs), the token revoked
  right after reading the account's id and handle. The return is matched to the flow the
  signed-in wallet started and to the same browser (a short-lived cookie); a flow works once.
  One X account trades one wallet.
- **The site:** sessions in an HttpOnly, SameSite=Strict cookie (Secure on https); every
  write needs the `x-redart` header and the site's own Origin; a strict CSP (network calls
  bodies; rate limits on sign-in, X connections and setup steps.
- **What a compromise could do:** someone with the master key and the users file could trade
  (not withdraw) users' accounts until the agents are revoked; someone who takes over a
  user's X account could trade that user's account within the caps
  (`REDART_MAX_TRADE_USD`, `REDART_MAX_LEVERAGE`). Users can revoke from the site, or on

### Costs

X pay-per-use prices, from X's pricing page (checked 2026-11-26; X can change them):

| What | When | Price |
|---|---|---|
| A post the Filtered Stream delivers (default) | only posts with an action word and a market, from users who can trade; chatter, strangers, reposts and quotes are not delivered and cost nothing | $0.005 |
| Connect X | once per user: one `GET /2/users/me` with the user's token | $0.010 (User: Read) |
| A post the catch-up search returns | only after a drop or at start, with the same rules | $0.005 |
| A post the Activity API stream delivers (`activity`) | every mention and reply, from anyone, whatever it says | $0.005 |
| A mention from the mentions poll (`activity`, `poll`) | every mention returned | $0.001 if the bot account owns the developer app (owned read), else $0.005 |
| A post read by id | only for a try at a trade that may be cut short | $0.005 |
| A reply | only for trades (executed or refused); nothing else is answered | $0.010 (a reply to a post that mentioned the bot) |
| The account check | once per start | $0.010 |

X bills a post once per 24-hour UTC window, so a post seen by both a stream and a search
or poll on the same day is billed once. Pay-per-use reads are capped at 3 million posts a
month.

redart's income is the Builder fee on either venue: 0.1% of each fill, so $0.015 on a $15
trade (the cost of its command) and $0.10 on a $100 trade, at open and again at close.
from which the owner claims it.

### Needs a live test

These follow X's documentation but have not been run against the real API yet:
- the rules as X matches them: `from:` with numeric user ids, `@bot` on a reply to one of
  the bot's posts, `long` and `btc` as keywords and `$btc` as a cashtag, `"s&p"` as a
  phrase;
- the real push delay of each stream (see the log line above), to choose between
  `filtered` and `activity`;
- Connect X against the real consent page (the callback URL registered exactly);
- creating the Activity API subscriptions with OAuth 1.0a user keys;
- whether a pushed long post carries its note text (if not, the read by id covers it).

the SDK's test vectors), not yet run against the real API:
- the two approvals from a real wallet (MetaMask or Rabby signing the typed data on the
- an agent approved as `redart valid_until <ms>` replacing the previous `redart` one (the
  `extraAgents` name reading back without the suffix), and `0%` withdrawing the fee
  approval;
- a live IOC order with the builder fee, and the fee arriving at the builder's account;
- on testnet, the faucet needs a mainnet deposit first.

And on PopDEX, from its Builder guide but not yet run end to end:
- the onboarding transactions from a real wallet: `approveAgent` (or `replaceAgent`) and
  `authorizeBuilder` as EIP-712 transactions with the default gas limit, sent from the
  browser to PopDEX's RPC;
- the agent list's `name` field reading back as `REDART`, and the authorized Builders list
  format;
- a live order carrying the Builder fee, and the fee arriving at the Builder account.

### Optional model sidecar

```bash
pip install "gliner2[local]"
python model/decide_server.py           # serves POST /decide on 127.0.0.1:8090
export REDART_MODEL_URL=http://127.0.0.1:8090
```

Needs a live test: the model card shows labels but not confidence scores. If no confidence comes
back, every model answer counts as unsure and incomplete posts are refused.

## Deploy

Everything runs on one Linux server with Docker: three containers from `docker-compose.yml`.

| Container | What | Reachable from |
|---|---|---|
| `caddy` | HTTPS for the domain (Let's Encrypt, renewed on its own); sends `/api` to `server` and the rest to `web` | the internet, ports 80 and 443 |
| `web` | the site (Next.js standalone) | `caddy` only |
| `server` | the bot and the site's API (`/health` stays internal) | `caddy` only |

1. Point the domain (for example `redart.bot`) at the server: an A record, and AAAA for
   IPv6.
2. Open ports 80 and 443. Caddy needs 80 for the certificate challenge.
3. Install Docker with its Compose plugin.
4. Get the code and the settings:

   ```bash
   git clone <this repository> redart && cd redart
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

   Then open `https://<your domain>`.

To update, run `git pull`, then `docker compose up -d --build` again. The server stops
cleanly on SIGTERM. Its streams reconnect on start, the catch-up search covers the
restart, and the claim log keeps every post from running twice.

- **Data:** the `redart-data` volume holds the users file, the audit log and the claim log.
  Back it up regularly. Keep `REDART_MASTER_KEY` backed up separately: the key opens the
  sealed agents, so never keep the two together.
- **One server at a time:** X's Filtered Stream allows one connection per app. A second
  copy would push the first one off.
  `pushed N ms after it was posted` log lines. Docker adds no measurable time to the
  trade path.
- **The locks:** in `.env`, as everywhere: `REDART_EXEC_MODE=live` with
  `REDART_X_ALLOW_POST`.
- **The images:** both run as a non-root user and include a health check. The server image
  builds from Rust stable (`rust:1-bookworm`), and the site image from Node 22.

## Test

```bash
cargo test --workspace
```

Python SDK's test vectors (orders with and without a client id, a vault, L1 actions on
mainnet and testnet, user-signed transfers).

`crates/redart/tests/flow.rs` runs the whole flow against a stand-in for the X API,
streams events in chunks, and matches recent search roughly the way X's rules do; the
  1% cap, leverage set once, a reduce-only close for the whole position, a renewal that
  keeps trading until the new agent takes over, leaving, and the key dropped from the store;
- an X account nobody linked;
- onboarding on the site end to end: sign-in, the header and Origin checks, a nonce used
  once, Connect X (read-only scopes, PKCE, nothing linked without this browser's flow
  cookie, the token revoked, a flow used once, a declined consent), only prepared calls
  signable and only by the wallet, the agent and the fee confirmed from PopDEX, the user's
  trade on their own account, leaving, and the key dropped from the store;
- one X account trading one wallet, and an X account not on the list refused;
- each user trading only their own account;
- the smallest trade counted after rounding to the lot;
- implied leverage and refusals;
- model gating;
- the poll cursor (a start time first, then `since_id`) and waiting out a 429;
- a post read by id only when it may be cut short, and the fallback when X cannot find it;
- old posts, reposts and the bot's own posts;
- no double execution after a restart or a repeated push;
- parallel authors keeping each author's order;
- chatter getting no reply, no second read, no model call and no claim;
- the Filtered Stream rules: within the search limit, every author in exactly one rule,
  kept in sync without touching other rules;
- the Filtered Stream: a post split across chunks, another rule's match ignored, no
  backfill asked for, and a catch-up search that returns only trades from users who can trade;
- when a catch-up search is needed and when the gap is closed;
- Activity API subscriptions created once, with the user keys;
- the Activity API stream: keep-alives, an event split across chunks, mention and reply
  events, reconnecting with backfill, and stopping on a refused token;
- the per-mention timings above.

## Behaviour worth knowing

- **Only linked users trade, each on their own account.** Posts from X accounts nobody
  linked are ignored without a reply (with the Filtered Stream they are never even
  delivered). A linked user whose setup is not complete gets the reason when they try to
  trade.
- **No links in replies:** a reply with a URL costs X's $0.200 instead of $0.010, so replies
  name "the redart site" instead.
- **Only trades are answered.** Everything else is left unanswered (for now), and is not
  claimed, so a full-text copy of the same post from another source can still be handled.
- **At most once per post:** its id is written and synced to `REDART_STATE_FILE` before anything
  is executed.
- **Missed posts:** after a drop the stream reconnects with X's recommended backoff.
  - The Filtered Stream has no backfill on pay-per-use (Enterprise only). Recent search
    with the same rules covers the gap, from a little before the last byte the stream sent,
    until the stream has been up since before what the search could see.
  - The Activity API asks for the minutes it missed (up to 5), and the mentions poll covers
    anything longer.
  - The state file drops repeats.
- **Silent stream:** X sends a keep-alive at least every 20 s; after 30 s of silence the
  connection is treated as dead and reopened.
- **Age from the post id:** a post's age comes from its id (X ids carry their creation time),
  so the `REDART_MAX_AGE_SECS` rule never depends on a date field's format.
- **A refused token stops the stream** (401 or 403), and the catch-up search (or the
  mentions poll) keeps running.
- **Authors must match:** if a post read by id names a different author than the delivered
  mention, nothing is executed.
- **Rate limits:** a 429 on the mentions poll pauses it until X's reset time.
- **Stale prices:** an order is refused if the venue's price for the market is more than
- **Replies are never retried,** so a reply can never be posted twice.
- **X's write limits apply to the bot account** whatever the code does: X's limits page gives
  unverified accounts 200 replies a day.

## Removed or disabled for this MVP

Everything below exists in full on the `m6-x` branch.

| Removed | Why |
|---|---|
| The earlier `apps/web` (landing, fees, safety, cabinet, animations) | Replaced by a minimal onboarding site (`apps/web`, Next.js and Tailwind): connect X and the wallet, approve, authorize the fee, leave, per venue |
| `crates/core` (maker strategy, quoting, risk model, Python parity tests) | Volume quoting is out of scope |
| `crates/engine` (session actor, scheduler, paper queue model, kill switch, watchdog, estimates, stats) | Replaced by direct PopDEX execution, which is a shorter path for single trades |
| `crates/store` (Postgres and in-memory store, audit chain, X tables) | No database in scope: a JSON user store and an audit log cover this MVP. Its key sealing lives on in `crates/redart/src/crypto.rs` |
| `crates/api` (sessions, account, engine routes, simulator, CLI) | Only onboarding is in scope. Its wallet sign-in and setup-call flow live on in `crates/redart/src/siwe.rs`, `onboarding.rs` and `web.rs` |
| `crates/x` (volume and stats commands, image cards, DM reports, linking, spend cap, dry run) | Out of scope. Its OAuth signer and mentions polling live on in `crates/redart/src/oauth1.rs` and `crates/redart/src/xapi.rs` |
| twitterapi.io (mention stream and poll) and FxTwitter (post reads), used by the first MVP build | Replaced by the official X API only: X's own licensed route, with real-time push |
| `services/tv-feed` (TradingView reference sidecar) | Only the engine used it |
| `config/fees.toml`, `config/estimate.toml`, `config/risk.toml` | Engine-only settings |
| `tools/gen_vectors.py` | Generated parity vectors for the removed strategy core |
| `docs/DESIGN.md`, `docs/ENGINE.md`, `docs/X.md`, `docs/SECURITY.md` | Described removed components |

| Disabled or limited | How |
|---|---|
| PopDEX client modules not on this path (referral, MegaPop reads) | Kept as library code in `crates/popdex`, not called by the MVP. There is no referral step: users are bound to nothing but the agent and the fee |

| Kept on purpose | Why |
|---|---|
| `REDART_ALLOWED_AUTHORS`, `REDART_MAX_TRADE_USD`, `REDART_MAX_LEVERAGE` | A closed beta by default, and caps on every command |
| `tools/xcheck` | Checks PopDEX calldata byte for byte against viem (`crates/popdex/tests/xcheck.rs`) |
