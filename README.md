# Pinmaker

Pinsider's volume agent for PopDEX perpetuals (BTC, ETH, US500, US100). It quotes maker
orders on a user's own PopDEX account through a trade-only agent key.

- **No Pinmaker fee.** Users pay only PopDEX's trading fees, with 30% back through Pinsider's
  referral (configurable in `config/fees.toml`).
- **Real numbers.** Cost per $1M and per Pop Ticket are measured from each user's own fills.
- **Limits the user sets.** Daily loss limit, kill switch, closed-session pause, and a signer
  that can only trade.

**Status:** milestone 1 (setup). No transaction is signed and no order is placed without the
owner's explicit go.

## Layout

| Path | Contents |
|---|---|
| `apps/web` | Next.js 16 interface on the vendored Pinsider design pack (see `docs/DESIGN.md`) |
| `crates/core` | Pure strategy, ported from popdex-maker (milestone 2) |
| `crates/popdex` | PopDEX REST, WebSocket and transaction client (milestone 3) |
| `crates/engine` | User sessions, transaction scheduler, kill switch (milestone 4) |
| `crates/api` | axum API for the web app (milestone 4) |
| `crates/store` | Postgres persistence and the audit log (milestone 4) |
| `services/tv-feed` | TradingView reference prices for US500/US100 (unofficial API, best effort) |
| `config` | Fee terms, market specs and sessions, risk defaults |
| `docs` | Design provenance, security model |

## Run

```bash
pnpm install
pnpm dev:web          # http://localhost:3100
pnpm tv:smoke         # one SPX and NDX quote from TradingView
cargo check --workspace
```

The repo also contains `.claude/skills/stageshow`, the Stageshow skill used to build and
film the product animations.
