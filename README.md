# Pinmaker MVP: trade by mention

One flow, nothing else:

1. **Mention monitoring:** twitterapi.io (`GET /twitter/user/mentions`) finds posts that
   mention the bot.
2. **Read the post:** FxTwitter v2 (`GET https://api.fxtwitter.com/2/status/{id}`). If
   FxTwitter cannot be reached, the text the mention feed returned is used.
3. **Parse the command:** case-insensitive, any word order.
   - Actions: `long`, `short`, `close`.
     when none is named.
   - Markets: `btc`, `eth`, `us500`, `us100` (and their usual names).
   - Size in USD (`10`, `10$`, `$10`, `1.5k`, `1,500`); leverage optional (`10x`).
4. **Smart resolution:**
   - **Leverage left out:** 1x when the size fits the available balance. Otherwise the
     implied leverage `ceil(size / available)` is used, if it is within the venue's maximum
     and `MVP_MAX_LEVERAGE`; above that the trade is refused with the number it would need.
   - **Action or market missing:** a small local structured model (`model/`, GLiNER2.5-Decide)
     may fill it, only above `MVP_MODEL_MIN_CONFIDENCE`. It never supplies a size or leverage
     and never settles a conflict (two markets, two sizes).
5. **Execute:** on PopDEX only.
   - `paper`: fills at the live touch from PopDEX's public book feed.
   - `live`: a signed market order from the trading agent; `close` is a reduce-only market
     order for the whole position.
6. **Reply:** to the original post through the official X API (`POST /2/tweets`, OAuth 1.0a,
   the bot account's own keys).

Code: `crates/mvp` (Axum, Tokio), on top of `crates/popdex` (PopDEX client: signing,
calldata cross-checked against viem, RPC with a send lock, REST, book feed).

## Run

Requires Rust stable. On macOS with an unaccepted Xcode licence, export
`DEVELOPER_DIR=/Library/Developer/CommandLineTools` first.

```bash
export TWITTERAPI_IO_KEY=...            # twitterapi.io API key
export MVP_BOT_HANDLE=yourbot           # the bot's X handle, without @
export MVP_ALLOWED_AUTHORS=1234567890   # numeric X user ids allowed to trade, comma separated
cargo run --release -p pinmaker-mvp
```

That runs in paper mode with replies written to the log. Health:
`curl http://127.0.0.1:8080/health`.

Posting replies publicly and executing live each need their own lock, on purpose:

```bash
# public replies (official X API, the bot account's keys)
export MVP_REPLY_MODE=post X_API_KEY=... X_API_SECRET=... X_ACCESS_TOKEN=... X_ACCESS_SECRET=...
export PINMAKER_X_ALLOW_POST=yourbot    # must equal MVP_BOT_HANDLE

# live execution on PopDEX
export MVP_EXEC_MODE=live POPDEX_NETWORK=testnet
export POPDEX_ACCOUNT=0x...             # the PopDEX account
export POPDEX_AGENT_KEY=0x...           # its approved trading agent's private key
export PINMAKER_ALLOW_SEND=testnet      # must equal POPDEX_NETWORK
```

The agent must already be approved for the account on PopDEX. The approval step itself is not
part of this MVP: the web wizard that did it was removed. Agent keys cannot withdraw on PopDEX.

### All settings

| Variable | Default | Meaning |
|---|---|---|
| `TWITTERAPI_IO_KEY` | required | twitterapi.io key |
| `MVP_BOT_HANDLE` | required | bot handle (mentions are looked up by name) |
| `MVP_ALLOWED_AUTHORS` | required | X user ids that may trade; everyone else is ignored |
| `MVP_BOT_USER_ID` | none | the bot's own id (its posts are skipped) |
| `MVP_POLL_MS` | `5000` | poll interval, at least 1000. Each twitterapi.io call costs at least $0.00015, so 5 s is about $2.60 a day when idle |
| `MVP_MAX_AGE_SECS` | `600` | older mentions are never executed |
| `MVP_EXEC_MODE` | `paper` | `paper` or `live` |
| `POPDEX_NETWORK` | `testnet` | `testnet` or `mainnet` |
| `POPDEX_ACCOUNT`, `POPDEX_AGENT_KEY` | none | live only |
| `PINMAKER_ALLOW_SEND` | unset (locked) | live only: must equal the network name |
| `MVP_PAPER_BALANCE` | `1000` | paper balance in USD |
| `MVP_MAX_TRADE_USD` | `100` | largest size per command |
| `MVP_MAX_LEVERAGE` | `20` | leverage cap, never above the venue's maximum |
| `MVP_REPLY_MODE` | `log` | `log` or `post` |
| `X_API_KEY`, `X_API_SECRET`, `X_ACCESS_TOKEN`, `X_ACCESS_SECRET` | none | post only |
| `PINMAKER_X_ALLOW_POST` | unset (locked) | post only: must equal the bot handle |
| `MVP_MODEL_URL` | none (model off) | e.g. `http://127.0.0.1:8090` |
| `MVP_MODEL_MIN_CONFIDENCE` | `0.85` | below this a model answer is ignored |
| `MVP_STATE_FILE` | `mvp-state.log` | ids of handled mentions; a restart never re-executes them |
| `MVP_MARKETS_FILE` | `config/markets.toml` | PopDEX market specs |
| `MVP_BIND` | `127.0.0.1:8080` | health endpoint |
| `TWITTERAPI_IO_BASE`, `FXTWITTER_BASE`, `X_API_BASE` | the public hosts | for tests |
| `RUST_LOG` | `info` | log level |

### Optional model sidecar

```bash
pip install "gliner2[local]"
python model/decide_server.py           # serves POST /decide on 127.0.0.1:8090
export MVP_MODEL_URL=http://127.0.0.1:8090
```

Needs a live test: the model card shows labels but not confidence scores. If no confidence comes
back, every model answer counts as unsure and incomplete posts are refused.

## Test

```bash
cargo test --workspace
```

`crates/mvp/tests/flow.rs` runs the whole flow against stand-ins for twitterapi.io, FxTwitter,
the X API (re-checking every OAuth signature) and the model:
- the three examples above;
- an author not on the list;
- implied leverage and refusals;
- model gating;
- the FxTwitter fallback;
- old posts;
- no double execution after a restart.

## Behaviour worth knowing

- **Only listed authors trade.** Without the list, anyone who mentions the bot could trade
  the configured account; other authors are ignored without a reply.
- **At most once per post:** its id is written and synced to `MVP_STATE_FILE` before anything
  is executed.
- **Missed mentions:** each poll re-reads the last 60 seconds; the state file drops repeats.
- **Authors must match:** if FxTwitter and twitterapi.io name different authors for one post,
  nothing is executed.
- **Stale prices:** an order is refused if the PopDEX price for the market is more than 15 s
  old.
- **Replies are never retried,** so a reply can never be posted twice.
- **X's write limits apply to the bot account** whatever the code does: X's limits page gives
  unverified accounts 200 replies a day.

## Removed or disabled for this MVP

Everything below exists in full on the `m6-x` branch.

| Removed | Why |
|---|---|
| `apps/web` (Next.js site: landing, fees, safety, start wizard, cabinet, X linking UI, animations) | No frontend in scope |
| `crates/core` (maker strategy, quoting, risk model, Python parity tests) | Volume quoting is out of scope |
| `crates/engine` (session actor, scheduler, paper queue model, kill switch, watchdog, estimates, stats) | Replaced by direct PopDEX execution, which is a shorter path for single trades |
| `crates/store` (Postgres and in-memory store, encrypted agent keys, audit chain, X tables) | No database in scope; the state file covers at-most-once |
| `crates/api` (HTTP API: sign-in, sessions, account, agents, X routes, simulator, CLI) | Extra endpoints out of scope; the MVP serves `GET /health` only |
| `crates/x` (official X API mention polling, volume and stats commands, image cards, DM reports, linking, spend cap, dry run) | Mentions now come from twitterapi.io; only the OAuth signer was kept, in `crates/mvp/src/oauth1.rs` |
| `services/tv-feed` (TradingView reference sidecar) | Only the engine used it |
| `config/fees.toml`, `config/estimate.toml`, `config/risk.toml` | Engine-only settings |
| `tools/gen_vectors.py` | Generated parity vectors for the removed strategy core |
| `docs/DESIGN.md`, `docs/ENGINE.md`, `docs/X.md`, `docs/SECURITY.md` | Described removed components |

| Disabled or limited | How |
|---|---|
| PopDEX client modules not on this path (wallet setup typed data, referral, MegaPop reads, the account WebSocket) | Kept as library code in `crates/popdex`, not called by the MVP |

| Kept on purpose | Why |
|---|---|
| `PINMAKER_ALLOW_SEND` and `PINMAKER_X_ALLOW_POST` locks, paper and log defaults | The owner's rule: nothing trades or posts publicly without an explicit go |
| `MVP_ALLOWED_AUTHORS`, `MVP_MAX_TRADE_USD`, `MVP_MAX_LEVERAGE` | Without them a mention from anyone could trade the account at any size |
| `tools/xcheck` | Checks PopDEX calldata byte for byte against viem (`crates/popdex/tests/xcheck.rs`) |
