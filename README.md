# Pinmaker

Pinsider's volume agent for PopDEX perpetuals (BTC, ETH, US500, US100). It quotes maker
orders on a user's own PopDEX account through a trade-only agent key.

- **No Pinmaker fee.** Users pay only PopDEX's trading fees, with 30% back through Pinsider's
  referral (configurable in `config/fees.toml`).
- **Real numbers.** Cost per $1M and per Pop Ticket are measured from each user's own fills.
- **Limits the user sets.** Daily loss limit, kill switch, closed-session pause, and a signer
  that can only trade.

**Status:** milestone 3 (PopDEX client: reads, feeds, and transaction building that matches
viem byte for byte). No transaction is sent without the owner's explicit go: sending is
locked unless `PINMAKER_ALLOW_SEND` names the network.

## Layout

| Path | Contents |
|---|---|
| `apps/web` | Next.js 16 interface on the vendored Pinsider design pack (see `docs/DESIGN.md`) |
| `crates/core` | Pure strategy, ported from popdex-maker; 141,084 parity checks against the Python reference; about 2 µs per decision |
| `crates/popdex` | PopDEX REST (weight budget), JSON-RPC, MegaPop reads, market and account WebSocket feeds, calldata and agent signing with an allowlist, EIP-712 `0x7f` encoding. See `docs/ENGINE.md` |
| `crates/engine` | User sessions, transaction scheduler, kill switch (milestone 4) |
| `crates/api` | axum API for the web app (milestone 4) |
| `crates/store` | Postgres persistence and the audit log (milestone 4) |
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
pnpm dev:web          # http://localhost:3100
pnpm tv:smoke         # one SPX and NDX quote from TradingView
cargo test --workspace
cargo run --release -p pinmaker-core --example bench   # decision latency
cargo run -p pinmaker-popdex --example probe           # read-only live check, signs nothing
pnpm --filter @pinmaker/xcheck vectors                 # regenerate viem cross-check vectors
```

macOS note: if linking fails with "You have not agreed to the Xcode license agreements",
either accept it (`sudo xcodebuild -license`) or build with the Command Line Tools:
`export DEVELOPER_DIR=/Library/Developer/CommandLineTools`.

The repo also contains `.claude/skills/stageshow`, the Stageshow skill used to build and
film the product animations.
