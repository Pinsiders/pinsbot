# The live test (PopDEX testnet, one real reply on X)

What README.md's "Needs a live test" asks for, as a run sheet. Testnet only: no mainnet funds.
Nothing below the line "The switch" happens without the owner's go in chat.

## Checked on 2026-12-04

- The Builder account holds 1,999 USDT on PopDEX testnet (at least $1,000 is needed for the fee).
- The bot runs on testnet, in paper mode with replies to the log (release 0.1.1).
- The owner's wallet ending 7e6b, linked to @FarajiOranj (id 1795229570859229185), holds 9,999
  test USDT, and PopDEX lists its agent with the name `PINS` (an item of the test, confirmed).
  The fee is not authorized yet. An earlier sign-in linked @eferbarn (id 4774800913).
- `/root/pins/.env.live-test` on the server is staged: the live `.env` with the locks set for
  testnet and the author list narrowed to the owner. Not applied.

## The owner, before the switch

1. Test USDT: open https://testnet-app.popdex.xyz/ (PopDEX Testnet, chain 34952, RPC
   https://testnet-api.popdex.xyz/api/v1/web3/rpc), connect the same wallet, finish PopDEX's
   own onboarding, and claim 1,000 test USDT from the Faucet tab.
2. On https://pinsider.bot, step 3 "Give PINS trading access": approve the access, then
   authorize the fee. Both are wallet signatures on PopDEX testnet. The page then says
   "You are ready to trade". This is the onboarding item of the test.

## The switch (only after the owner's go)

```bash
cd /root/pins && cp -p .env .env.before-live-test && cp -p .env.live-test .env
kubectl -n pinsider create secret generic pins-env --from-env-file=.env --dry-run=client -o yaml | kubectl apply -f -
kubectl -n pinsider rollout restart deploy/pins-server && kubectl -n pinsider rollout status deploy/pins-server
kubectl -n pinsider logs deploy/pins-server | grep "PINS:"     # exec live on PopDEX testnet | replies post
```

It sets `BOT_EXEC_MODE=live`, `BOT_ALLOW_SEND=testnet`, `BOT_REPLY_MODE=post`,
`BOT_X_ALLOW_POST=pinsbot` and `BOT_ALLOWED_AUTHORS=1795229570859229185,4774800913`, so only the owner can trade or
draw a public reply during the test. The bot hands over in about 4 s.

## The test posts (the owner, on X)

Use these exact commands: a turbo token with a digit that PINS cannot read counts as a strike,
and two block the account.

1. Under a post by another account that has other people in its thread:
   `@pinsbot lb15` (long BTC, $15, 1x: the smallest trade).
2. A minute later, under the same post or PINS's reply: `@pinsbot cb` (close BTC).

## What gets checked

| Item | How |
|---|---|
| Market order sized in USD, the self-trade byte | the bot's log: order sent, the `OrderCreate` event `succeeded` |
| The order event and details | Get Order Details for the order id; the fill price and size match the reply |
| The Builder fee | the Builder account's balance or fee history after the fill (0.005% of $15 is $0.00075; 0.1% when this sheet was written) |
| The agent's name | PopDEX's agent list for the owner's wallet reads `PINS` |
| One real reply | the reply comes from @pinsbot, and its "Replying to" names only the owner (`exclude_reply_user_ids`) |
| X rules | the stream rule reads `@pinsbot ... (from:<the owner's id>)`, the stream connects, and the push delay is logged |

## Afterwards

Either keep testnet live, or close the locks again:

```bash
cd /root/pins && cp -p .env.before-live-test .env
kubectl -n pinsider create secret generic pins-env --from-env-file=.env --dry-run=client -o yaml | kubectl apply -f -
kubectl -n pinsider rollout restart deploy/pins-server
```

Costs on X: about $0.01 for each reply and $0.005 for each post read, a few cents in all.
