# Pinmaker

Pinsider's volume agent for PopDEX perpetuals (BTC, ETH, US500, US100). It quotes maker
orders on a user's own PopDEX account through a trade-only agent key.

- **No Pinmaker fee.** Users pay only PopDEX's trading fees, with 24% back through Pinsider's
  referral (80% of the PINSIDER rebate; the owner can raise it to 100%, i.e. 30%, in
  `config/fees.toml` and on PopDEX).
- **Real numbers.** Cost per $1M and per Pop Ticket are measured from each user's own fills.
- **Limits the user sets.** Daily loss limit, kill switch, closed-session pause, and a signer
  that can only trade.

**Status:** Pinmaker on X, phase A (`docs/X.md`): users mention the bot to make volume
(`vol btc 50k`, any order) and to see their results (Report and Stats image replies), on top of
the milestone 5 web app and the milestone 4 engine, API and store. The real X API client
(phase B) waits for the bot account and keys. Paper sessions run end to end on live PopDEX data; live
sessions are built and tested against a recording broadcaster but have never sent a
transaction. Nothing is sent without the owner's explicit go: live sessions need both
`pinmaker serve --live` and `PINMAKER_ALLOW_SEND=<network>`.

## Layout

| Path | Contents |
|---|---|
| `apps/web` | Next.js 16 on the vendored Pinsider design pack (`docs/DESIGN.md`): landing with the Stageshow hero, fees, safety, the `/start` wizard (wallet sign-in, PINSIDER referral, agent approval, plan with live estimate) and the `/app` cabinet. The browser talks only to `/api` on its own origin (proxied to the Rust API) and to PopDEX's RPC for the wallet's own setup transactions |
| `crates/core` | Pure strategy, ported from popdex-maker; 141,084 parity checks against the Python reference; about 2 µs per decision |
| `crates/popdex` | PopDEX REST (weight budget), JSON-RPC, MegaPop reads, market and account WebSocket feeds, calldata and agent signing with an allowlist, EIP-712 `0x7f` encoding. See `docs/ENGINE.md` |
| `crates/engine` | Sessions on shared feeds, fair transaction scheduler, paper venue (queue model), live sender, kill switch with a verified-flat stop, safety watchdog, cost analytics, estimates |
| `crates/api` | axum API: wallet sign-in, account check, agent and referral setup, session control, live stream; the `pinmaker` binary |
| `crates/x` | Pinmaker on X: the flexible command grammar, reply templates, Report and Stats image cards (resvg, embedded Pinsider fonts), the executor and the worker loop, a simulator |
| `crates/store` | Postgres (sqlx) or in-memory: users, sealed agent keys, sessions, fills, hash-chained append-only audit log |
| `services/tv-feed` | TradingView reference prices for US500/US100 (unofficial API, best effort) |
| `config` | Fee terms, market specs and sessions, risk defaults |
| `docs` | Design provenance, security model, PopDEX engine notes |
| `tools` | Golden-vector generators (Python parity, viem cross-check) |

## Strategy parity

`tools/gen_vectors.py` runs the reference Python strategy from popdex-maker on seeded inputs
and writes golden vectors to `crates/core/tests/vectors`. `cargo test -p pinmaker-core`
requires the Rust port to reproduce every decision. Regenerate after changing the Python:

```bash
POPDEX_MAKER=~/Desktop/popdex-maker ~/Desktop/popdex-maker/.venv/bin/python tools/gen_vectors.py
```

## Run

```bash
pnpm install
pnpm dev:web          # http://localhost:3100 (proxies /api to PINMAKER_API_URL, default :8787)
pnpm tv:smoke         # one SPX and NDX quote from TradingView
cargo test --workspace
cargo run --release -p pinmaker-core --example bench   # decision latency
cargo run -p pinmaker-popdex --example probe           # read-only live check, signs nothing
cargo run -p pinmaker-api --bin pinmaker -- paper --network mainnet --minutes 10   # paper run on live data
cargo run -p pinmaker-api --bin pinmaker -- serve --network testnet                # API on :8787
pnpm --filter @pinmaker/web exec node scripts/e2e-paper.mjs                        # sign in, paper session, stop (needs both running)
cargo run -p pinmaker-api --bin pinmaker -- serve --network mainnet --x sim        # API with the X simulator
cargo run -p pinmaker-api --bin pinmaker -- x-sim "@pinmaker vol btc 2k"           # post a fake mention
pnpm --filter @pinmaker/web exec node scripts/e2e-x.mjs                            # link X, post, cabinet, stats image, stop
pnpm --filter @pinmaker/xcheck vectors                 # regenerate viem cross-check vectors
```

Environment (never committed): `DATABASE_URL` (Postgres; in-memory without it),
`PINMAKER_MASTER_KEY` (64 hex chars, `openssl rand -hex 32`; needed for agent setup),
`PINMAKER_SESSION_SECRET` (64+ hex chars), `PINMAKER_ALLOW_SEND` (unset = locked).
Pinmaker on X (`--x dry-run` or `live`): `X_API_KEY`, `X_API_SECRET`, `X_ACCESS_TOKEN`,
`X_ACCESS_SECRET`, optional `X_BOT_USER_ID`, and for `live` only `PINMAKER_X_ALLOW_POST=<bot
handle>` (unset = no public posts). See [docs/X.md](docs/X.md).
Postgres tests: `PINMAKER_TEST_DATABASE_URL=postgres://localhost/pinmaker_test cargo test -p pinmaker-store`.

macOS note: if linking fails with "You have not agreed to the Xcode license agreements",
either accept it (`sudo xcodebuild -license`) or build with the Command Line Tools:
`export DEVELOPER_DIR=/Library/Developer/CommandLineTools`.

The repo also contains `.claude/skills/stageshow`, the Stageshow skill used to build and
film the product animations.
