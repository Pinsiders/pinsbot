# Security model

Pinmaker trades on users' PopDEX accounts through agent keys it holds. That makes key
handling the most important part of the system.

## What Pinmaker can and cannot do

- **Trading agent** (`PINMAKER`): places and cancels orders for one user's account. PopDEX
  agents cannot withdraw or transfer funds; withdrawals always need the user's own wallet.
- **Safety agent** (`PMSAFETY`): a second key used only by the watchdog, to cancel everything
  if the engine stops. It never opens positions.
- **Signer allowlist** (`crates/popdex/src/signer.rs`). PopDEX agents may also call the Vault
  and Earn contracts, so Pinmaker's signer refuses to sign anything except these calls, and
  only when their `account` argument is the key's own user:
  - Order: placeOrder, batchPlaceOrders, cancelOrder, batchCancelOrders, cancelAllOrders,
    closeAllPositions;
  - UserConfig: updateLeverage, updatePositionMode.
- **Expiry.** Agents are approved with a fixed expiry (`config/risk.toml`, 30 days) and must be
  renewed. A live session refuses to start unless both agents stay valid for at least an hour.
- **Revoking** is one transaction from the user's wallet (`POST /api/agents/revoke` returns
  the calls; a running session must be stopped first).
- **No withdrawal permission is ever requested.**

## Main-wallet transactions

The server never signs for a user's main wallet. For setup calls (approve or revoke agents,
bind the referral code) the API returns calldata, builds the EIP-712 typed data, and encodes
the wallet's signature as a `0x7f` transaction. The browser submits it to PopDEX's RPC
itself. The typed-data and encode endpoints accept only the Account agent functions and
Referral `bind`, so they cannot be used to prepare a Vault or Token call.

## Key storage (`crates/store/src/crypto.rs`)

- Keys are generated server-side (`crates/engine/src/keys.rs`) and never sent to the browser.
- At rest: AES-256-GCM envelope encryption (ring). Each key has its own random 256-bit data
  key; the data key is sealed with the master key from `PINMAKER_MASTER_KEY`.
- Both layers bind associated data (wallet, agent address, role), so a sealed key copied to
  another row, user or role fails to open. Each row records the master key's fingerprint.
- Keys are opened only to build a signer, never logged, and `Debug` output of signers and
  sealed values contains no key material.
- Production should replace the environment master key with a KMS-held key.

## Sign-in (`crates/api/src/auth.rs`)

- EIP-4361 (Sign-In with Ethereum): the domain must match this server, the nonce is stored
  server-side and accepted once within 10 minutes, the issue time must be recent, and the
  recovered signer must equal the address in the message.
- Session tokens are `wallet.expiry.HMAC-SHA256` under `PINMAKER_SESSION_SECRET`, valid 24 h,
  sent as an HttpOnly SameSite=Lax cookie or a bearer header.

## Audit (`crates/store`)

- Append-only and hash-chained: each entry stores sha256(previous hash, sequence, time,
  wallet, kind, exact JSON detail). `verify_audit_chain` finds the first altered or missing
  entry.
- In Postgres, triggers reject UPDATE, DELETE and TRUNCATE on the table.
- Recorded: sign-ins, agent creation and status changes, session start, stop requests, every
  state change, risk trips, the venue check that confirms a stop, every live transaction
  (sent or failed, with its hash), and watchdog actions.

## Kill switch and watchdog

- Any of these stops a session: the user, the daily loss limit, mark/index divergence over
  50 bps, a position over 1.5 x the inventory scale, the account channel down for 5 s, or a
  market feed dark for 10 s while the session holds a position or orders there.
- A market whose feed is quiet for 3 s (no book, trade or ticker message) stops quoting
  first: its quotes are cancelled and resume when data returns. A flat market going dark
  does not stop the others.
- Stop = one `cancelAllOrders` for every market, reduce-only market exits for what is left,
  then a REST check of open orders and positions. The session is "stopped" only when PopDEX
  shows it flat; after three failed checks it is marked "needs attention".
- The watchdog (`pinmaker watchdog`) is a separate process. If the engine's heartbeat is
  older than 15 s, it signs `cancelAllOrders` with each live user's safety agent.
- Sessions left running by a crashed process are never resumed: they are closed (paper) or
  flagged for attention (live).

## Gates

- No transaction is signed and no order is placed without the owner's explicit go: first on
  PopDEX testnet, then a tiny mainnet run on the owner's own account.
- Two locks must both open for a live session:
  - `pinmaker serve --live`;
  - `PINMAKER_ALLOW_SEND` set to the network's name.
- With either one closed, live starts are refused, and `RpcClient::send_raw` refuses to
  broadcast.
- The X bot posts publicly only with `pinmaker serve --x live` and `PINMAKER_X_ALLOW_POST` set
  to the bot's handle; otherwise it refuses to start. `--x dry-run` reads mentions and posts
  nothing.

## Secrets

Secrets come from environment variables only and are never committed (see `.gitignore`):
`PINMAKER_MASTER_KEY`, `PINMAKER_SESSION_SECRET`, `DATABASE_URL`, and the X bot's OAuth 1.0a
keys `X_API_KEY`, `X_API_SECRET`, `X_ACCESS_TOKEN`, `X_ACCESS_SECRET`. The X keys never print
(`Credentials` redacts them in logs) and are used only to sign requests to `api.x.com`.
