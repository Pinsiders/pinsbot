# Pinmaker on X

Users mention the bot to make volume on their own PopDEX account and to see what it did. The
bot is non-custodial: it acts only on the wallet the author linked once on the site, through the
same trade-only agents as the web app, inside the limits the user set there.

Status: phase A is done. It covers commands, linking, volume-target sessions, image replies, the
simulator, the site's link step and "On X" card, and the landing copy. Phase B (the real X API
client) needs the owner actions below.

## Commands

Fixed words, any order, any case. Amounts can be `50k`, `50000`, `50,000`, `$50k` or `1.5m`, and
decimals round up to the next dollar. The venue is optional (`popdex` is the default).

| Post | Reply |
|---|---|
| `@bot vol btc 50k` (also `btc 50k vol`, `vol popdex eth 25,000`, `size 250`) | Text: started, target, estimated time and cost |
| `@bot stats`, `@bot vol`, `@bot how much vol today?` | **Image**: your volume today, this week, this epoch and all time |
| `@bot report` | **Image**: what your last finished session did and cost |
| `@bot status` | Text: progress to the target, fees, cost per $1M |
| `@bot stop` | Text: cancelling, closing, confirming flat |
| `@bot tickets` | Text: Pop Tickets this epoch, pool, draw |
| `@bot link PM7K4Q2X` | Text: linked |
| `@bot help`, `mute`, `unmute`, `unlink` | Text |
| `@bot long eth 100 3x`, `@bot short btc 50` | Text: the market order sent, its size and leverage (only with trades turned on) |
| `@bot close eth`, `@bot close all` | Text: what is being closed, reduce-only; `close all` ends the trades session flat and verified |

Only results are images (Report and Stats); everything else is one short line. No reply ever
holds a wallet address or a link.

## How it works

- **Linking.** On the site (`/start` or the cabinet), the user gets a one-time code
  (`PM` + 6 characters, 15 minutes) and posts `@bot link CODE` from their X account. The post
  proves the account is theirs. Nothing on X is granted to Pinmaker. Identity is X's numeric
  user id; one X account maps to one wallet.
- **Limits** (cabinet, "On X"):
  - paper or live;
  - margin, leverage, loss limit and order size;
  - the largest target per post, and a daily volume cap;
  - trades by post on or off (off by default), and the largest trade.
  - Every post is checked against them.
- **Sessions** started by post are ordinary engine sessions with `target_volume_usd` and
  `origin: x`. They stop themselves at the target: cancel everything, close what is open, and
  check that PopDEX shows the account flat.
- **Trades by post** (`long`, `short`, `close`):
  - The first trade opens the wallet's trades session: all four markets, quoting nothing,
    every risk check on (loss limit, feed loss, mark/index, the kill switch).
  - Each trade is a market order sized from the mid and floored to the lot. It must be at
    least PopDEX's $10 minimum and at most the largest trade set on the site.
  - Leverage defaults to the site setting, and a post may ask for less, never more.
  - All open positions together stay within margin x leverage. The kill switch sits at 1.5x
    that, to allow for price moves.
  - A refused trade opens nothing.
  - A wallet runs a volume session or a trades session, never both.
  - `close` is always allowed, even with trades turned off since; `stop` works too.
  - Closing the last open market, or `close all`, ends the session: cancel all, close,
    verify flat. `report` then shows a "Trades" card.
  - Live trades need the same gates and agents as live volume, plus the owner's go.
- **Exactly once.** Each mention is claimed in the store before anything happens, so a crash or
  a restart never acts twice. The cursor (`since_id`) is stored too.
- **Rules X sets:**
  - One automated reply per post.
  - Replies only to posts that mention the bot (X's API refuses others since 2026-02-23).
  - `mute` is honoured.
  - At most 20 commands an hour per account; beyond that the bot stays silent.
  - An unlinked account gets the "how to link" reply at most once a day.
- **The final report.** X allows one reply per interaction, so a finished session's Report
  card is delivered:
  - on `@bot report`;
  - in the cabinet;
  - by DM if the user opts in (phase B);
  - as a completion reply only if X approves it in writing.

## Safety (the Grok and Bankr lesson)

- Only the author's own text is read: what follows the first `@bot` on that line.
- Retweets are refused, and so are letters outside ASCII after NFKC (look-alike characters).
- One command per post. Two markets, amounts or commands are refused, naming the word.
- No language model reads posts or writes replies.
- Accounts are never created automatically for whoever is mentioned.
- The safety agent's signer can only cancel (`crates/popdex/src/signer.rs`, `AgentScope`).

## Cost (X API, pay-per-use, verified 2026-11-26)

| Item | Price |
|---|---|
| The bot's own mentions ("owned read") | $0.001 per post, if the bot account owns the developer app |
| Reply to a post that mentioned the bot | $0.010 |
| Image alt text | $0.005 |
| DM (a report the user turned on) | $0.015 |
| Media upload | not listed in X's price table |

Example: 200 mentions and 50 replies a day comes to about $20 to $30 a month. To confirm in X's
developer console: whether a reply with an image still costs $0.010.

## Try it locally

```bash
pinmaker serve --network mainnet --x sim          # API with the X simulator (paper, read-only data)
pinmaker x-sim "@pinmaker vol btc 2k" --author 1001 --handle tester
pinmaker x-sim "@pinmaker stats" --author 1001 --save stats.png
node apps/web/scripts/e2e-x.mjs                   # browser: link, post, cabinet, stats image, stop
```

## Running on X (phase B)

The client, poller, replier and DM reports are built and tested against a stand-in for X's API
that checks every OAuth signature (`crates/x/tests/client.rs`). Nothing has called the real X
yet: that needs the owner's keys.

**Keys, from the environment only** (never in files or commits):
- `X_API_KEY`, `X_API_SECRET`: the developer app's consumer key and secret.
- `X_ACCESS_TOKEN`, `X_ACCESS_SECRET`: the bot account's own token and secret (OAuth 1.0a,
  read and write, with DMs).
- `X_BOT_USER_ID` (optional): refuse to start if the keys belong to another account.

```bash
pinmaker serve --network mainnet --x dry-run      # reads real mentions; posts nothing, changes nothing
PINMAKER_X_ALLOW_POST=<bot handle> pinmaker serve --network mainnet --x live   # only after the owner's go
```

- **Start-up check.** One `GET /2/users/me` call: the keys must work, and the handle is read
  from X (no `--x-handle` needed).
- **Dry run:**
  - Reads mentions every 15 s and logs each reply it would post.
  - Commands that change nothing (help, status, stats, report, tickets) run for real.
  - The rest are logged as "Dry run: I would run ...".
  - Unlinked authors get the same "link first" reply as live.
  - Report DMs are logged, not sent.
- **Live** posts replies and DM reports. It refuses to start unless `PINMAKER_X_ALLOW_POST`
  equals the bot's handle, the same pattern as `PINMAKER_ALLOW_SEND` for trading.
- **Old posts are never acted on.**
  - On first start (no cursor) only the last 15 minutes are read.
  - Any post older than 15 minutes is recorded as "too old" and left alone, after a restart or
    a pause (`--x-max-age-min`).
- **Spend cap.** At most `--x-daily-usd` (default $5) per UTC day, counted from the records,
  so a restart does not reset it. Past it the bot stops reading until midnight UTC. Set X's own
  monthly spending limit too.
- **Rate limits.** A 429 pauses reading until X's reset time.
- **Replies are never retried.** X would show a retry as a second reply. A refused reply (403,
  for example a post that does not mention the bot) is logged.
- **Bursts.** At most 300 mentions per read (3 pages); beyond that the oldest are skipped, with
  a warning.
- **Report by DM.**
  - The user turns it on in the cabinet; it is off by default.
  - When a session started by post finishes, the Report card goes to their X account by DM.
  - The user must follow the bot or accept DMs, or X refuses it (logged).

**To check on the first dry run:**
- **Field names.** X's guides say `tweet.fields`, its generated reference `post.fields`. The
  client sends the first and switches once, logged, if X refuses it.
- **Billing.** In the developer console, that mention reads bill at the owned rate, and that a
  reply with an image is still $0.010.

## Owner actions (needed for phase B)

1. Pick the handle and create the bot account. Turn on X's "automated" label, and write a bio
   that says it is automated, how to opt out (`mute`), and the site link.
2. Create the developer app while logged in as the bot account. Generate OAuth 1.0a keys, buy
   credits, and set a monthly spending limit.
3. Send X the approval request (draft below).
4. Give an explicit go before the bot posts publicly. Live trading needs its own go, testnet
   first.

## Draft: approval request to X

> **App:** Pinmaker (by Pinsider), a command bot for PopDEX traders.
>
> **What it does:** People who linked their own account on our site (by posting a one-time
> code) post fixed commands to the bot, such as "vol btc 50k" or "stats". The bot replies once to
> each post that mentions it: a short confirmation, or an image of the user's own results.
>
> **What it never does:**
> - It never replies to anyone who did not mention it.
> - It never likes, follows, sends unrequested messages, or posts more than one reply per post.
> - It never generates replies with AI: replies are fixed templates filled with the user's own
>   numbers.
>
> **Endpoints:**
> - `GET /2/users/:id/mentions` (the bot's own mentions);
> - `POST /2/tweets` (replies with `in_reply_to_tweet_id`);
> - media upload for result images;
> - optional direct messages only for users who turn them on.
>
> **Safeguards:**
> - The automated account label, and a bio that explains the bot.
> - The `mute` and `unlink` commands, honoured immediately.
> - Per-user rate limits (20 commands an hour) and a monthly spending limit.
>
> **One request:** may the bot send a single second reply under a command when the session it
> started finishes, with the result image? Until X approves this, users get the result by asking
> (`report`) or on our site.
