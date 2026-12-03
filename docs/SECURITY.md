# Security model

Pinmaker trades on users' PopDEX accounts through agent keys it holds. That makes key
handling the most important part of the system.

## What Pinmaker can and cannot do

- **Trading agent:** places and cancels orders for one user's account. PopDEX agents cannot
  withdraw or transfer funds; withdrawals always need the user's own wallet.
- **Safety agent:** a second key used only by the watchdog, to cancel everything if the engine
  stops. It never opens positions.
- **Signer allowlist.** PopDEX agents may also call the Vault and Earn contracts, so
  Pinmaker's signer refuses to sign anything except calls to the Order and UserConfig
  precompiles, for the account that key belongs to.
- **Expiry.** Agents are approved with a fixed expiry (default 30 days) and must be renewed
  by the user. Revoking is one transaction from the user's wallet, effective immediately.
- **No withdrawal permission is ever requested.**

## Key storage

- Keys are generated server-side and never sent to the browser.
- At rest they use AES-256-GCM envelope encryption: a per-key data key, wrapped by a master
  key from the environment (or a KMS in production).
- Keys are decrypted only inside the engine process, only for signing, and never logged.

## Audit

Every transaction the engine sends is written to an append-only audit log: who, what,
calldata hash, transaction hash, result.

## Gates

No transaction is signed and no order is placed without the owner's explicit go: first on
PopDEX testnet, then a tiny mainnet run on the owner's own account.

## Secrets

Secrets come from environment variables only and are never committed (see `.gitignore`).
