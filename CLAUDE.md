# PINS (`@pinsbot`, https://pinsider.bot)

A trading bot on X: a user replies under any post (or posts on its own) with a command that
mentions the bot, and PINS places the trade on the user's own PopDEX account through an
agent they approved in the app (https://app.pinsider.bot). README.md has the whole flow;
`docs/market-codes.md` has every market and code.

## Owner rules (always)

- Never place a real or testnet order, sign anything with a funded key, post on X or switch
  a lock (`BOT_ALLOW_SEND`, `BOT_X_ALLOW_POST`, `BOT_REPLY_MODE=post`, `BOT_EXEC_MODE=live`)
  without the owner's explicit go in chat.
- Never start the real bot against X to test something: it syncs stream rules on the real X
  app. Preview the site with the `mock-api` and `web` entries in `.claude/launch.json`.
- Secrets only in `.env` (never committed, never printed). No withdrawal permissions, ever.
  No wash trading and no trading between the owner's own accounts.
- Commit or push only when the owner asks. No AI attribution in commits or PRs.
- Writing: never the em dash or the en dash, anywhere (code, comments, docs, commits).
- The owner writes in Persian; answer and work in English unless a part is asked in Persian.

## Product decisions (do not undo without the owner)

- **PopDEX only.** `pd`, `popdex`, `*` are accepted no-ops; `p` is PEPE.
- **The trade fee is 0.005%** of each fill (`BOT_BUILDER_FEE`, the team's call on 2026-12-09;
  it was 0.1%), and 0.002% on market making.
- **No caps of PINS's own** (no max size, no max leverage). Only `BOT_MIN_TRADE_USD` ($15,
  the break-even with X's cost) and `BOT_MAX_AGE_SECS` stay. Leverage left out: 1x when the
  size fits the balance; above it the largest whole multiple of the balance, capped by the
  market's maximum, size cut to fit (`resolve::sizing`).
- **Two command forms.** Turbo: one token, fixed order, `<l|s><leverage><code><amount>` and
  `c<code>`, read strictly by position (`sx500` is short XRP). Long form: any word order;
  leverage is `25x`, a number after `lev`, or the one bare whole number beside a size written
  as money or a percent (`long btc 500$ 25`, the owner's call on 2026-12-05).
  Amounts take `k` and `m`. Full symbols always work next to the codes.
- **Limit orders: the long form only** (`limit 44k`, `close btc limit 48k`, `cancel btc`);
  turbo stays market orders, for speed. Never `@` for a price (a mention on X). A resting
  order is followed by the limit watcher (`watch.rs`), a service beside the two queues: price
  reached (from prices polled anyway) or a backup timer by distance, one account per tick,
  background reads only; a second reply when it fills or ends; followed for 7 days.
- **Market making (DMM), never "volume".** Only `make start` and `make stop`, nothing after
  them (the owner's call on 2026-12-09): no turbo form, no market, no leverage, no amount, no
  "volume" wording anywhere (it reads like wash trading). One run per user quotes five markets
  at 10x: BTC, ETH, gold, the S&P 500 and the Nasdaq 100 (Vesper's four and gold;
  `BOT_MAKER_MARKETS`), small post-only quotes, $25 each to start or what the balance carries
  if less (`BOT_MAKER_QUOTE_USD`), then DMM v3 sizes each side from its own fills, $15 to $200
  (`BOT_MAKER_MAX_QUOTE_USD`; the owner's call on 2026-12-09), again and again on the user's own account, shrinking as the balance
  runs down; the whole balance may be spent over time on fees, never used at once. Its goal is
  fast fills at the lowest cost per $1M near Vesper's: quotes are priced from outside prices
  that lead PopDEX's book (Binance, OKX; `signals.rs`, research in `architecture/DMM.md`).
  **It never stops on its own:** only `make stop`, or a balance that can no longer carry one
  quote; no loss stop, refusals are retried, a trade of the user's own in that market only
  pulls the quotes for a moment. It pauses on price jumps and closes what it held 10 minutes;
  it ends by closing what it holds. Builder fee 0.002% (`BOT_MAKER_BUILDER_FEE`), not the
  trades' 0.005%. `maker.rs`, a service beside the queues; off until `BOT_MAKER=on`.
- **No amount = the whole available balance** (`lb`, `l10b`, `long btc 10x`; in the long form
  only when every word is a command word, so an opinion is never a trade; a close follows the
  same rule); a trailing `p`
  is a percent of it (`l10b50p`; the long form also takes `%`). No `*`, no `%` in turbo. The
  owner accepted the pitfalls (`lol` = long ORCL all-in, `s4s`, `50k` vs `50p`); do not add
  guards unless asked.
- **Two strikes block.** Only single turbo tries with a digit that do not read count (no reply,
  once per post); words never do. A blocked user is ignored and out of the stream rules until
  the admin (`@pinsiderorg`, `POST /admin/unblock`) unblocks them.
- **Codes:** CTC (Crypto Tag Code, one letter, first letter of a well-known coin) and TTC
  (TradFi Tag Code, first and last letter of the symbol). The owner sets them; never rename a
  code or drop symbol support to avoid a collision. A new code must not equal another code,
  another market's symbol, or a two-letter crypto symbol. Edit `crates/bot/src/codes.rs` and
  `docs/market-codes.md` together; the guide reads the tables from the server. The landing's
  demonstration (`apps/web/components/landing/`) reads posts with `apps/web/lib/command.ts`,
  a port of the parser, the sizer and the replies. Its copies (aliases, the not-listed list,
  `FILLER`, `WORDLIKE`, the reply and mistake texts) must match `codes.rs` and `command.rs`,
  and `apps/web/lib/markets.ts` holds maximum leverages with sample prices; the code tables
  come from the server. When the parser changes, change the port with it and compare the two
  on a corpus of posts (parse and sizing): they must not differ. The limit examples on the
  site are written against BTC near $46.5k (a buy limit at 44k rests, a close limit at 48k
  takes profit): move them when the price moves far.
- **PopDEX over REST and RPC for trades.** Market making reads PopDEX's book and its wallets'
  fills over PopDEX's WebSocket (the owner's call on 2026-12-09; 10 connections and 10 pushed
  wallets per IP), and outside prices from Binance's and OKX's public WebSockets. Orders are
  sized in USD; reads happen only when a trade needs them, within 1,200 weight a minute per IP.
- **X:** official API v2 only. The Filtered Stream rule has no keywords (`@bot` plus `from:`
  ids); the parser decides what is a trade. Only trades get a reply. A reply never mentions
  anyone (`xapi::reply_text`) and excludes everyone else in the thread.
- No users and no live test yet: renames need no backward compatibility.
- **Two addresses (the owner's call on 2026-12-06).** `https://pinsider.bot` (and
  `https://bot.pinsider.org`) is the landing; `https://app.pinsider.bot` is the app, where the
  wallet, Connect X and the approvals are. The landing's look is the owner's pick too: the old
  Pinsider look (X's black and red, glass, the kit) was dropped for it as "AI-looking". What
  replaced it: minimal, white paper and one violet, an editorial grid, mono labels, the X
  thread as the one dark object, the reply replayed at true speed, no scroll fade-ins. The
  app's pages keep the old dark look only until their own redesign, which the owner left for
  later: do not restyle them unprompted, only keep them working.
- **The landing's names and words** (the owner's call on 2026-12-07). The first section is
  "Simulator" (in the nav and as its label), titled "One word. Read by position." The owner
  calls market making DMM, "Democratizing Market Making": the nav says "DMM" and the section is
  titled "Democratizing Market Making." Never call a command a
  "token" in the landing's copy, where it reads like a crypto token: "command", or "one word"
  for the turbo form.
- **No "#" in the landing's addresses** (the owner's call on 2026-12-07). The menu's three links
  are addresses of their own, named as the menu names them: `/simulator`, `/limit-orders` and
  `/dmm`. Each is the landing opened on its section (`app/(site)/opened.tsx` and a folder per
  address); a click on the landing changes the address and scrolls there (`follow` in
  `Landing.tsx`). Write any new link to a section in that form, not as `#name`.
- **Motion on the landing** (the owner's call on 2026-12-07). The owner finds base.org attractive
  for its animation and visual elements and wants the landing to feel like that too, but never
  with a copied element: take the spirit and draw the picture from PINS's own things. So far
  one place, the closing band: "Be first under the next post." stands on a black band (the
  second dark object, with the X thread) with a picture behind its right half
  (`components/landing/Flow.tsx`): posts whose replies keep arriving, each lighting violet as
  it lands. CSS animation only; it rests while off screen and stands still with reduced motion.

## Layout

- `crates/bot`: the bot and the site's API. Trade path: `filtered.rs` (stream rules) ->
  `pipeline.rs` + `lanes.rs` (one trade queue, then one reply queue, for all posts) ->
  `command.rs` + `codes.rs` (parse) -> `resolve.rs` (intent, sizing) ->
  `accounts.rs` -> `venues/popdex.rs` (live) or `venues/paper.rs` -> `reply.rs`/`xapi.rs`;
  resting limit orders -> `watch.rs` (the limit watcher) -> the reply queue; market making ->
  `maker.rs` (its own service, prices and fills from `signals.rs`) -> the reply queue.
  Users in `users.rs` (redb), onboarding in `onboarding.rs`, `web.rs`, `siwe.rs`, `xlogin.rs`.
- `crates/popdex`: PopDEX client (calls, signing, REST, RPC, receipts).
- `architecture/`: the architecture and infrastructure docs. `LIMITS.md`: every rate limit,
  cap and price PINS runs into, with PINS's use of each. `SCALE.md`: what 10 to 1,000,000
  users need, worked out from LIMITS.md. When a value in LIMITS.md changes, update SCALE.md
  in the same commit. Also the X provider review.
- `docs/`: product docs (`market-codes.md`, the live test run sheet, the litepaper).
  Neither `docs/` nor `architecture/` is part of a release: changing them never builds or
  restarts anything.
- `apps/web`: one Next.js site on two addresses; `next.config.mjs` does the routing (the app's
  host is rewritten to `/app/*`, the landing's hosts redirect `/app/*` to the app). The
  landing is `app/(site)/` and `components/landing/` (light root). The app is `app/(app)/`
  (dark root) with `components/setup/Setup.tsx` (set up, `/app`) and
  `components/guide/Guide.tsx` (the guide, `/app/guide`). Brand images come from
  `scripts/brand-images.mjs`. The owner's logo is `apps/web/scripts/logo.png` (2026-12-07): the
  icons of both addresses and PINS's avatar in the landing's thread (`public/bot.png`) are cut
  from it, framed on the robot's head. The landing's footer links two documents: the litepaper
  (`apps/web/public/lite.pdf`, a copy of `docs/PINS-Litepaper.pdf`; copy it again when the
  litepaper changes) and the pitch deck at `/deck.pdf`, which gives the litepaper until the
  deck exists (a redirect in `next.config.mjs`; the owner's call on 2026-12-07). The landing's
  lengths are in rem, with the root a tenth smaller from 761px up (`landing.css`, "the scale"):
  the owner liked the page at 90% zoom on a 13-inch MacBook.
- `deploy/k3s`: production on the Pinsider server's k3s, behind its Traefik ingress (README,
  "On the Pinsider server", "CI/CD", "Versioning"). Pushes to main deploy through
  `.github/workflows/ci-cd.yml`; never start the repo's Caddy there (k3s owns 80 and 443 for the
  other Pinsider sites), and never deploy by hand around `pins-deploy`.

## Commands

On this Mac Rust needs `export DEVELOPER_DIR=/Library/Developer/CommandLineTools`.

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
pnpm --dir apps/web typecheck
```

`crates/bot/tests/flow.rs` is the end-to-end suite (stand-ins for X, PopDEX REST and the
model); add to it for any change to the trade path.

## Before a live test (needs the owner's go)

One testnet order (USD-sized market order, the self-trade byte, order events and details,
the Builder fee) and one real reply on X (`exclude_reply_user_ids`). README.md, "Needs a
live test", has the list.
