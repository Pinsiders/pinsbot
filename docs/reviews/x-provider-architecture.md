# X provider architecture review

Date: 2026-11-27. Scope: Pinmaker on X (`crates/x`, `crates/api`, `crates/store`), the
FxTwitter API v2 and TwitterAPI.io, for about 10,000 users. Review only: no code was changed.

Evidence labels used below:

- **Verified (docs):** stated in the provider's current official documentation, fetched on
  2026-11-26 or 2026-11-27.
- **Verified (live):** called from this machine on 2026-11-27 against public data.
- **Documented, failing live:** the docs list it, the live call failed.
- **Unavailable:** the provider's own docs say it is switched off.
- **Undocumented:** not stated anywhere official; needs a live test or the vendor's answer.
- **Assumption:** my input to a calculation, marked where used.

---

## 1. Executive summary

**Recommendation: keep the official X API as the system of record for mention discovery and
for every write. It is already built, signed and tested here. Do not make FxTwitter a
"primary read provider" for the command path. Do not use TwitterAPI.io for writes. Add
TwitterAPI.io only as a read-only, API-key-only fallback (and later a cost lever) for mention
discovery. Use FxTwitter only for optional, non-critical context reads.**

The reasons, in order of weight:

1. **The binding constraint at 10,000 users is X's per-account write limit, not read cost.**
   - X's limits page, as quoted in search results (the page itself refuses automated
     fetches), gives unverified accounts 200 replies a day and 500 DMs a day.
   - User posts claim 2,400 posts and replies a day for Premium accounts; X's page does not
     clearly confirm this.
   - The API also caps `POST /2/tweets` at 100 per 15 minutes per user and 10,000 per 24
     hours per app (verified, docs).
   - One bot account therefore cannot answer 10,000 to 50,000 commands a day through any
     provider. TwitterAPI.io writes act as the same account, so the same limits apply.
2. **The command bot does not need context reads.**
   - Every template command is read from the mention's own text. The mention payload already
     carries the author id, the handle, the creation time and the repost flag.
   - Fetching parent posts or threads would add attack surface: the May 2026 Bankr/Grok drain
     came from an instruction hidden in content the bot read.
   - FxTwitter's main strengths (timelines, threads, followers, reposters) answer questions
     this product does not ask.
3. **FxTwitter cannot discover mentions.**
   - Its search, user search, typeahead and quote endpoints are documented as unavailable and
     return 503 live.
   - No endpoint lists mentions of an account.
   - The public API has no keys, no terms and no SLA, and a 1,000 requests/min per-IP limit.
   - Live, user timelines and followers returned 404 for large public accounts.
4. **TwitterAPI.io writes would hand the bot account to two third parties.**
   - Writes need the account's email, username, password and TOTP secret (or its `auth_token`
     and `ct0` session cookies), plus a residential proxy.
   - Calls are billed even when X rejects the action.
   - Driving a web session is outside X's developer terms and puts the bot account at risk of
     suspension.
   - The official reply costs $0.010, and we already sign it with our own keys.
5. **PopDEX, not X, caps live trading.** The engine allows at most 10 live wallets per server
   IP (PopDEX's account-channel limit) and shares 100 transactions/min per IP across them. At
   10,000 users, live volume sessions need PopDEX builder terms or more IPs (only if PopDEX
   allows it). No X provider choice changes this.

**Costs.** Assumptions: replies capped by X, 30% of replies carry an image, 15 s polling, server
not included. On the official API alone, monthly cost runs from about **$114** (10,000
registered, 1 command per active user per day, 200-reply cap) to about **$2,328** (10,000
daily active, 5 a day, 2,400-reply cap). Moving mention discovery to TwitterAPI.io saves
$12 to $1,250 a month. The saving only matters above roughly 10,000 mentions a day.

**Answers to A to F** are in section 11.

---

## 2. What the brief assumes, and what the repository is

| The brief assumes | The repository |
|---|---|
| Ordinary TypeScript logic for request handling | A Rust workspace (`crates/core`, `popdex`, `engine`, `api`, `store`, `x`). TypeScript is only the Next.js site (`apps/web`). The deterministic command logic exists and is tested in Rust: no rewrite is needed or advisable. |
| TwitterAPI.io and FxTwitter integrations | Neither exists. The X client is the official X API v2 with OAuth 1.0a user-context signing (`crates/x/src/oauth1.rs`, `client.rs`). |
| A queue (Redis or similar) | None. Tokio tasks in one process; Postgres (`x_mentions`) provides exactly-once claiming. |
| An AI fallback classifier | None. A strict deterministic grammar; unreadable posts get a fixed "could not read that" reply. |
| A deployment | None yet. `pinmaker serve` plus the Next.js app, run locally; the owner plans to provide a server. |

---

## 3. Existing implementation audit (Phase 1)

| Area | Status | Where | Notes |
|---|---|---|---|
| Backend shape | Built | `crates/api/src/main.rs` (`serve`) | One binary: axum API, engine actor, X worker, report notifier, store writer. |
| Command grammar (templates) | Built, tested | `crates/x/src/grammar.rs` | Order-free tokens, verb and market aliases, amounts (`50k`, `50,000`, decimals rounded up), venue word, NFKC and ASCII-only command tokens, one command per post. 16 test groups (`crates/x/tests/grammar.rs`). |
| Command execution | Built, tested | `crates/x/src/executor.rs` | Link, volume, stop, status, stats, report, tickets, mute, unlink, long, short, close. Caps from site settings, per-user 20 commands/hour, stale-post rule, dry run, repost skip. |
| Reply templates and image cards | Built, tested | `replies.rs`, `cards.rs` | Text at most 280 characters, never a link or address. Images only for Report and Stats (resvg, embedded fonts). |
| Mention ingestion | Built, never run against real X | `x_api.rs` (`XApiSource`), `client.rs` (`mentions`) | Polls `GET /2/users/:id/mentions` every 15 s with `since_id`. On first start only the last 15 minutes. Up to 3 pages of 100, oldest first. Reads both `tweet.*` and `post.*` field names. |
| Tweet retrieval beyond the mention | Not built, by design | none | Only the mention's own text is parsed. |
| Search | Not built | none | Not needed for commands. |
| Replies and DMs | Built, never run against real X | `client.rs`, `x_api.rs` (`XApiReplier`, `XApiDm`) | `POST /2/tweets` with `in_reply_to_tweet_id`; image via `POST /2/media/upload` and alt text via `POST /2/media/metadata`; DMs via `/2/dm_conversations/with/:id/messages`. Creation is never retried. |
| Background work | Built | `worker.rs`, `notify.rs`, engine runtime | `Worker::run` loop, `Notifier::run` on engine snapshots. No external queue. |
| Database | Built | `crates/store/migrations/0002_x.sql`, `mem.rs`, `pg.rs` | `x_links`, `x_link_codes`, `x_settings`, `x_mentions` (primary key = post id: the idempotency claim, outcome, reply text and id), `x_cursor`. Hash-chained audit log. |
| Spend control | Built | `worker.rs` (`Spend`) | Daily cap (default $5), reseeded from the records at start. |
| Gates | Built | `main.rs` (`x_state`) | `--x off|sim|dry-run|live`. Live refuses to start unless `PINMAKER_X_ALLOW_POST` equals the bot's handle. |
| Error handling | Built | `client.rs` (`XError`) | 401, 403, 429 with reset time, other HTTP, network, decode. 429 pauses reading until the reset. |
| Caching | Partial | `worker.rs` (`CardCache`) | Card PNGs only, in memory (200), lost on restart. |
| AI or classifier | Absent | none | Intentional so far. |
| Monitoring | Absent | logs only | No metrics or alerts. |
| Deployment | Absent | `.claude/launch.json` (local only) | No container, service unit or backup plan. |
| Tests | Strong | 112 Rust tests; `apps/web/scripts/e2e-x.mjs` | The client is tested against a stand-in X that re-verifies every OAuth signature; worker end to end on a paper engine. |

**Do not rewrite:** the grammar, the executor, the reply and card templates, the OAuth signer
and client, the claim-based idempotency in `x_mentions`, the spend cap, the gates, and the
store schema. They are the deterministic core this brief asks for, already in place.

**Incomplete:** never run against real X; no recovery for a record left in `processing`; no
reply-budget policy for X's write limits; no metrics; card cache not persisted; no deployment;
no secondary mention source.

---

## 4. FxTwitter API v2 capability matrix (Phase 2)

Source: `https://api.fxtwitter.com/2/openapi.json` (OpenAPI 3.0.0, "FxTwitter API 2.0.0") and
docs.fxembed.com. Live calls were made with no key, from one IP, on 2026-11-27.

Platform facts:
- **Rate limit:** "1000 requests per minute (16.7 requests per second) per IP address" (docs).
  No rate-limit headers in live responses.
- **Terms:** none published. No terms of service, SLA, keys or contact in the spec.
- **Errors:** the upstream status is mirrored in the body's `code`. 401 means private or
  unavailable, 404 means not found (profiles add `reason: suspended`), 503 means search is
  disabled. The schema includes a tombstone status shape.
- **Self-hosting:** FxEmbed (MIT) runs as a Cloudflare Worker and "works best with X/Twitter
  account credentials": the `auth_token` and `ct0` cookies of logged-in X web sessions
  (`docs/src/content/docs/deployment/credentials.mdx`). It scrapes X's internal web API with
  real accounts.

| Capability | Endpoint | Parameters | Pagination | Status | Production use | Replaces a paid op? |
|---|---|---|---|---|---|---|
| Fetch a post by ID | `GET /2/status/{id}` | `id` (numeric), `lang`, `about_account` | none | Verified (docs, live 200, about 1 s) | Best effort only (no SLA) | Would replace a paid post read; our flow needs none |
| Post author and profile | `GET /2/profile/{handle}` (handle or `id:<rest_id>`) | `about_account` | none | Verified (docs, live 200, about 2.5 s) | Best effort | Not needed: the mention carries id and handle |
| User timeline | `GET /2/profile/{handle}/statuses` | `count` ≤100, `cursor`, `since` (204 if nothing newer), `groupthreads` | `cursor.bottom` | **Documented, failing live** (404 for @NASA and @jack) | No, until it passes a live test | n/a |
| Timeline with replies | same, `with_replies=1` | as above | as above | **Documented, failing live** (404) | No | n/a |
| Full thread | `GET /2/thread/{id}` | `id`, `lang` | none | Documented, not live-tested | Requires live test | n/a |
| Full conversation | `GET /2/conversation/{id}` | `ranking_mode` likes or recency, `cursor` | `cursor.bottom` | Verified (docs, live 200, about 3 s) | Best effort | Useful for one check (section 9) |
| Paginate conversation replies | same | `cursor` | `cursor.bottom` | Documented | Best effort | n/a |
| Quote posts | `GET /2/status/{id}/quotes` | `count`, `cursor` | `cursor.bottom` | **Unavailable** (docs say 503; live 503) | No | No |
| Reposters | `GET /2/status/{id}/reposts` | `count` ≤100, `cursor` | `cursor.bottom` | Verified (docs, live 200) | Best effort | Not needed |
| Followers | `GET /2/profile/{handle}/followers` | `count` ≤100, `cursor` | `cursor.bottom` | **Documented, failing live** (404 for @NASA) | No | Not needed |
| Following | `GET /2/profile/{handle}/following` | `count` ≤100, `cursor` | `cursor.bottom` | Documented, not live-tested | Requires live test | Not needed |
| User media | `GET /2/profile/{handle}/media` | `count` ≤100, `cursor` | `cursor.bottom` | Verified (docs, live 200) | Best effort | Not needed |
| User articles | `GET /2/profile/{handle}/articles` | `count` ≤100, `cursor` | `cursor.bottom` | Documented, not live-tested | Requires live test | Not needed |
| Search posts | `GET /2/search` | `q` ≤512, `feed`, `count`, `cursor` | `cursor` | **Unavailable** (live 503: "X/Twitter search is unavailable due to current API limitations") | No | No |
| Search users | `GET /2/search/users` | `q`, `count`, `cursor` | `cursor.bottom` | **Unavailable** (503) | No | No |
| Search mentions / discover mentions of our bot | none | n/a | n/a | **Not supported.** There is no mentions endpoint, and search (which would carry `@pinmaker`) is off. A user timeline is that user's posts, not posts mentioning them. | No | No |
| Engagement metrics | in the status payload: `likes`, `reposts`, `replies`, `quotes`, `views`, `bookmarks` | n/a | n/a | Verified (live keys) | Best effort | Not needed |
| Poll | `poll` in the status schema | n/a | n/a | Documented (schema) | Best effort | Not needed |
| Media metadata | `media` in the status payload | n/a | n/a | Verified (live keys) | Best effort | Not needed |
| Trends | `GET /2/trends` | `type=trending`, `count` ≤50 | `cursor` | Verified (docs, live 200) | Best effort | Not needed |
| Deleted, protected, suspended | status 401 (private or unavailable) or 404; profile 404 with `reason: suspended`; `author.protected` | n/a | n/a | Verified (docs; live 404 for a nonexistent id) | Yes, as a signal | n/a |

User timeline, mention timeline, search results and conversation replies are four different
things:
- **User timeline:** an author's own posts. FxTwitter documents it, but it failed live.
- **Mention timeline:** posts by anyone that mention an account. FxTwitter has no endpoint for
  this; X API has `GET /2/users/:id/mentions` and TwitterAPI.io has `/twitter/user/mentions`.
- **Search results:** query matches. Off in FxTwitter.
- **Conversation replies:** replies under one post. FxTwitter has `/2/conversation/{id}`.

Only the mention timeline matters for discovery, and FxTwitter cannot serve it.

---

## 5. TwitterAPI.io capability matrix (Phase 3)

Source: docs.twitterapi.io (Mintlify, MIT-licensed OpenAPI), twitterapi.io/pricing and
twitterapi.io/twitter-stream, fetched 2026-11-27. Nothing was called live (it needs a paid key).

Platform facts (verified, docs):
- **Auth:** `x-api-key` header (or `Authorization: Bearer`).
- **Billing:** 100,000 credits = $1.00, pay as you go. A tweet costs 15 credits ($0.00015). A
  user profile costs 18. Every successful request costs **at least 15 credits, even when
  empty**. Write actions cost 60 credits ($0.0006). Login costs 10,000 ($0.10). "Advanced
  Search (Priority)" has a $0.0020 minimum per call.
- **Rate:** per API key, per second. 1 request every 5 s until the first top-up, then 20/s.
  Scale plans get 50/s, Business 500/s, up to 1,000 by request.
- **Pagination:** `has_next_page` and `next_cursor`, up to 20 tweets per page. `has_next_page`
  can be true when nothing is left.
- **Errors:** retry 429, 500, 502 and 503 with backoff. Do not retry 400, 401, 402 (out of
  credits), 403 or 404. A 200 can carry `status: "error"`.

| Capability | Endpoint | Status | Limitations |
|---|---|---|---|
| Mention monitoring (polling) | `GET /twitter/user/mentions` (`userName`, `sinceTime`, `untilTime` in seconds, `cursor`) | Verified (docs) | 20 per page, newest first; by screen name (a handle change breaks it); no `since_id`. Fields: `isReply`, `inReplyToId`, `conversationId`, `author`, `entities`, `quoted_tweet`, `retweeted_tweet`. |
| Advanced search | `GET /twitter/tweet/advanced_search` (`query` ≤512, `queryType` Latest or Top, `cursor`) | Verified (docs) | Supports `since_id:`, `since_time:`, `until_time:`, `from:`, `-filter:replies`; recommends time slices and dedup by id; edge duplicates documented. |
| Search operators | X operators, with stated exceptions (`retweets_of:` unsupported, `list:` cannot combine with OR, `since:` date form unsupported) | Verified (docs) | Invalid queries return 400 and are not charged. |
| Real-time WebSocket | `wss://ws.twitterapi.io/twitter/tweet/websocket` | Verified (docs) | One connection per key; a new one replaces the old (close 4001); ping every 20 s; one handshake per 5 s. **No delivery or replay guarantee is documented.** |
| Webhooks and filter rules | `POST /oapi/tweet_filter/add_rule`, `update_rule` (activate with `is_effect: 1`), `delete_rule`, `get_rules`; webhook URL set in the dashboard | Verified (docs) | Rule value ≤255 characters, checked every 0.05 to 86,400 s. **Billing for rule checks and deliveries is undocumented.** Webhook retries and guarantees are undocumented. |
| Account stream ("Twitter Stream") | `POST /oapi/x_user_stream/add_user_to_monitor_tweet` | Verified (docs, product page) | Follows monitored **accounts' own** posts, not mentions of an account. $29/month (6 accounts) to $999/month (2,000). Median push 265 ms over 7 days (vendor figure). |
| Post publishing | `POST /twitter/create_tweet_v2` | Verified (docs) | Requires `login_cookies` (from `user_login_v2`, or browser `auth_token` and `ct0`) **and a residential proxy**. 60 credits, billed on HTTP 200 even when X rejects the action. |
| Reply publishing | same, with `reply_to_tweet_id` | Verified (docs) | As above. |
| Media for replies | `POST /twitter/upload_media_v2` | Verified (docs) | As above, 60 credits. |
| DMs | `POST /twitter/send_dm_v2` | Verified (docs) | As above; only to users who accept DMs. |
| Quote retrieval | `get_tweet_quote` | Verified (docs, endpoint listed) | 15 credits per tweet; not needed. |
| Tweet by ids, replies, thread context | `get_tweet_by_ids`, `get_tweet_replies_v2`, `get_tweet_thread_context` | Verified (docs, endpoints listed) | Per-tweet billing; not needed. |
| Retry behavior | client-side backoff as above | Verified (docs) | No idempotency key for writes is documented: a retried create can post twice. |
| Write restrictions | account credentials, a proxy, X's own account limits | Verified (docs) | Login wants email, password and TOTP secret; cookies "remain valid indefinitely" if the account is in good standing. |

**What genuinely needs TwitterAPI.io:** nothing, for this product. It is cheaper than X's
official reads for mention discovery at high volume, and it can serve as a second source while
the official API is down. Everything else it offers is either unneeded or (writes) unsafe here.

**What FxTwitter can take over from TwitterAPI.io:** post, profile, conversation, reposter,
media and trend reads, all best effort. None of them sits on our critical path.

---

## 6. The constraints that decide the design

| Constraint | Value | Evidence | Effect at 10,000 users |
|---|---|---|---|
| Replies per account per day | 200 unverified; 2,400 for Premium (unconfirmed) | X limits page as quoted by search; Premium figure only from user posts | At 1 command per DAU per day (10,000), most commands cannot get a public reply. |
| `POST /2/tweets` | 100 per 15 min per user, 10,000 per 24 h per app | X API rate-limit docs | At most 9,600 a day per user even before account limits. |
| DMs | 500 per day per account; API 1,440 per 24 h and 15 per 15 min | X DM FAQ as quoted by search; X API docs | Report DMs cannot reach everyone either. |
| X pay-per-use read cap | 3 million post reads per billing month | X pricing docs | 50,000 mentions a day is 1.5 million a month: inside the cap. |
| Official prices | Owned read $0.001 per post; summoned reply $0.010; alt text $0.005; DM $0.015; a post with a URL $0.200 | X pricing docs | Replies dominate; never put a link in a reply. |
| PopDEX per IP | 100 transactions/min; account channels for 10 wallets | `docs/ENGINE.md`, `scheduler.rs` | About 10 live sessions per server. Paper sessions are not limited this way. |

**Design consequence: replies are the scarce resource, so budget them.**
- Reply first to commands that change state (link, volume, stop, long, short, close) and to
  refusals that change what the user does next.
- Serve read-only questions (stats, status, tickets, report) from the cabinet, and reply to
  them only while the day's budget allows.
- Ask X in the approval request for higher write limits for an automated account. Verify the
  Premium figure before relying on it.
- Running many bot accounts to multiply the limits would breach X's rules against duplicate
  accounts. Do not plan on it.

---

## 7. Provider architecture options (Phase 4)

| Criterion | A. Official X API (current) | B. Proposed hybrid (FxTwitter reads, TwitterAPI.io discovery and writes) | C. FxTwitter only | D. TwitterAPI.io only | E. Self-hosted FxEmbed | F. Official primary + TwitterAPI.io read-only fallback (+ FxTwitter optional) |
|---|---|---|---|---|---|---|
| Can discover mentions | Yes | Yes | **No** | Yes | **No** (search off) | Yes, two sources |
| Can reply | Yes, own keys | Yes, via the bot's password or cookies and a proxy | **No** | Same as B | **No** | Yes, own keys |
| Read cost per mention | $0.001 | $0.00015 plus floor | $0 | $0.00015 plus floor | $0 plus accounts | $0.001 (fallback $0.00015) |
| Write cost per reply | $0.010 | $0.0006 plus proxy | n/a | $0.0006 plus proxy | n/a | $0.010 |
| Reliability | Official, documented limits | Two unofficial dependencies; writes break when X ends the session | No SLA; live 404s | Single unofficial vendor | You run a scraper with real accounts | Best: no single unofficial dependency on the critical path |
| Latency | Poll 15 s (can go lower; empty polls are free) | WebSocket sub-second (vendor median) | n/a | Same as B | n/a | 15 s, or faster with filter rules later |
| Completeness | Full mention payload | Full | n/a | Full | n/a | Full |
| Account and ToS risk | Lowest | **High** (credential sharing, web-session automation) | Low (read only) | **High** | **High** | Lowest |
| Operational complexity | Low (built) | High (three vendors, cookies, proxies) | Low but useless here | Medium | High (Workers, accounts, cookie rotation) | Medium-low |
| Maintenance | Low | High | n/a | Medium | High | Low |
| Scalability limit | X account write limits | Same write limits | n/a | Same | n/a | Same write limits |

**Verdict.** B does not hold up. Its cheap writes depend on sharing the bot's credentials and
on web-session automation, and the same account limits still apply. Its FxTwitter half covers
reads the bot does not perform. **F** keeps what is built, adds a second discovery source
without credentials, and leaves FxTwitter where it is harmless. Move discovery to TwitterAPI.io
as primary only if mention volume makes the read saving material (section 8) and a live trial
shows acceptable completeness.

---

## 8. Cost model (Phase 5)

### Prices used (all verified, docs)

| Item | Price |
|---|---|
| X API: mention read (owned read) | $0.001 per post returned; empty polls return nothing and cost nothing |
| X API: reply (Post create, summoned) | $0.010 |
| X API: alt text (Media Metadata) | $0.005 |
| X API: DM | $0.015 |
| X API: media upload | not listed in the price table |
| TwitterAPI.io: tweet returned | 15 credits = $0.00015; minimum 15 credits per request |
| TwitterAPI.io: write action | 60 credits = $0.0006 (comparison only) |
| FxTwitter public API | no price stated; treated as $0 with reliability risk |
| Server | the owner's server. Example: Hetzner "Regular Performance (shared)" from €5.49/month excl. VAT (the page lists no specs) |

### Assumptions (mine)

- **Daily active users A:**
  - 10,000 registered with 15% active daily: A = 1,500.
  - 10,000 weekly active, each active 2 days a week: A = 2,857.
  - 10,000 daily active: A = 10,000.
- **Interactions per active user per day k:** 1, 3 or 5. Interactions I = A × k.
- **Image share:** 30% of replies are Stats or Report images (alt text billed).
- **Reply cap L:** 200 (unverified account) or 2,400 (Premium, unconfirmed). Replies
  R = min(I, L).
- **Polling:** every 15 s, 5,760 polls a day. TwitterAPI.io's floor is 5,760 × $0.00015 =
  $0.86 a day ($25.92 a month), counted in full as an upper bound.
- **Context reads:** profile, thread, conversation and search reads are **zero** in the
  recommended design. The mention payload carries what the templates need. FxTwitter reads,
  if added for enrichment, are $0 direct.
- **Not included:** DMs (opt-in, capped at 500 a day, at most $7.50 a day); paid AI.

### Formulas

- Official per day = I × $0.001 + R × $0.010 + 0.3 × R × $0.005.
- Hybrid (TwitterAPI.io discovery, official replies) per day = (I + 5,760) × $0.00015 +
  R × $0.010 + 0.3 × R × $0.005.
- Week = day × 7; month = day × 30.
- Per active user per month = month ÷ A; per interaction = day ÷ I.

### Results with the reply cap at 200 a day

| Users | k | I per day | Replies | Unanswered | Official per day | per week | per month | per active user per month | per interaction | Hybrid per month |
|---|---|---|---|---|---|---|---|---|---|---|
| 10k registered | 1 | 1,500 | 200 | 1,300 | $3.80 | $27 | $114 | $0.076 | $0.0025 | $102 |
| 10k registered | 3 | 4,500 | 200 | 4,300 | $6.80 | $48 | $204 | $0.136 | $0.0015 | $115 |
| 10k registered | 5 | 7,500 | 200 | 7,300 | $9.80 | $69 | $294 | $0.196 | $0.0013 | $129 |
| 10k weekly active | 1 | 2,857 | 200 | 2,657 | $5.16 | $36 | $155 | $0.054 | $0.0018 | $108 |
| 10k weekly active | 3 | 8,571 | 200 | 8,371 | $10.87 | $76 | $326 | $0.114 | $0.0013 | $133 |
| 10k weekly active | 5 | 14,285 | 200 | 14,085 | $16.59 | $116 | $498 | $0.174 | $0.0012 | $159 |
| 10k daily active | 1 | 10,000 | 200 | 9,800 | $12.30 | $86 | $369 | $0.037 | $0.0012 | $140 |
| 10k daily active | 3 | 30,000 | 200 | 29,800 | $32.30 | $226 | $969 | $0.097 | $0.0011 | $230 |
| 10k daily active | 5 | 50,000 | 200 | 49,800 | $52.30 | $366 | $1,569 | $0.157 | $0.0010 | $320 |

### Results with the reply cap at 2,400 a day

| Users | k | I per day | Replies | Unanswered | Official per day | per week | per month | per active user per month | per interaction | Hybrid per month |
|---|---|---|---|---|---|---|---|---|---|---|
| 10k registered | 1 | 1,500 | 1,500 | 0 | $18.75 | $131 | $562 | $0.375 | $0.0125 | $550 |
| 10k registered | 3 | 4,500 | 2,400 | 2,100 | $32.10 | $225 | $963 | $0.642 | $0.0071 | $874 |
| 10k registered | 5 | 7,500 | 2,400 | 5,100 | $35.10 | $246 | $1,053 | $0.702 | $0.0047 | $888 |
| 10k weekly active | 1 | 2,857 | 2,400 | 457 | $30.46 | $213 | $914 | $0.320 | $0.0107 | $867 |
| 10k weekly active | 3 | 8,571 | 2,400 | 6,171 | $36.17 | $253 | $1,085 | $0.380 | $0.0042 | $892 |
| 10k weekly active | 5 | 14,285 | 2,400 | 11,885 | $41.88 | $293 | $1,257 | $0.440 | $0.0029 | $918 |
| 10k daily active | 1 | 10,000 | 2,400 | 7,600 | $37.60 | $263 | $1,128 | $0.113 | $0.0038 | $899 |
| 10k daily active | 3 | 30,000 | 2,400 | 27,600 | $57.60 | $403 | $1,728 | $0.173 | $0.0019 | $989 |
| 10k daily active | 5 | 50,000 | 2,400 | 47,600 | $77.60 | $543 | $2,328 | $0.233 | $0.0016 | $1,079 |

For reference only: if X granted unlimited replies, every interaction would cost $0.0125, which
is $18,750 a month at 50,000 a day. Replies are 80% of that.

### By category, at 10,000 daily active and 3 interactions each (cap 2,400, official)

| Category | Per day | Notes |
|---|---|---|
| Mention reads (discovery and monitoring) | $30.00 | 30,000 × $0.001 |
| Tweet reads, profile reads, threads, conversations | $0 | Not needed; FxTwitter if ever wanted |
| Search | $0 | Not needed |
| Writes (replies plus alt text) | $27.60 | 2,400 × $0.010 + 720 × $0.005 |
| Server, database, queue | the owner's server | Postgres on the same host; no Redis needed |
| Local classifier | $0 cash; about 2 to 3 GB RAM (estimate) | Only after a parse failure |

### Infrastructure sizing (estimates, to confirm by load test)

- **One server** runs the engine, API, X worker, Postgres and the Next.js site. 4 vCPU and
  8 GB is a comfortable start. The engine's decision step is about 2 µs per tick, and paper
  sessions are in-process.
- **Database:**
  - `x_mentions` grows by about I rows a day, roughly 50,000 at the top scenario; at well
    under 1 KB a row that is under 50 MB a day.
  - Fills dominate storage for active sessions.
  - Add a retention policy (for example, 90 days of mentions).
- **Queue:** not needed at this scale. If the worker is split into several processes, use
  Postgres `FOR UPDATE SKIP LOCKED` on a jobs table rather than adding Redis.
- **Local model (GLiNER2.5-Decide):**
  - Fastino, released 2026-09-24, Apache 2.0, about 340M parameters (486M by the safetensors
    header).
  - fp32 weights are about 1.9 GB (estimate: 486M × 4 bytes).
  - Vendor latency is 167 ms on a 48-vCPU Xeon; on 2 to 4 vCPU expect several hundred ms to
    over 1 s (estimate, needs a benchmark).
  - It ships as a Python package (`gliner2`), so it would run as a sidecar process.

---

## 9. Template-first pipeline (Phase 6)

The proposed pipeline is close, with two changes.

1. **Remove "Fetch tweet context via FxTwitter" from the hot path.**
   - The command is in the mention itself.
   - Fetching parent or quoted content re-opens the Bankr/Grok attack.
   - It would also add an unofficial dependency (1 to 3 s live, no SLA) before every command.
   - Keep context fetches for optional enrichment only, never as an input to a command.
2. **The classifier proposes text, never an action.**
   - On a parse failure the classifier may map the post to the nearest template, for example
     "did you mean `vol btc 50k`?".
   - The bot replies with that exact command for the user to post again. The user's next post
     goes through the deterministic grammar as usual.
   - It never fills trade parameters. The Decide model's robustness was tested in published
     adversarial work ("JevBreak", arXiv 2611.03759), which supports keeping it out of
     authorization.

Recommended flow:

```
Mention (X API primary; TwitterAPI.io fallback)
  -> claim by post id in x_mentions (exactly once)          [built]
  -> skip: repost, own post, older than 15 min, muted        [built]
  -> rate limits: per user 20/hour, daily spend cap          [built]
  -> deterministic grammar (Rust)                            [built]
       match    -> link and settings lookup -> caps, gates   [built]
                -> engine (paper or live, risk checks)       [built]
                -> reply budget decision                     [to build]
                -> reply (official API) or cabinet only
       no match -> optional local classifier (sidecar)       [optional]
                -> confident: "did you mean <exact command>" reply (budget permitting)
                -> unsure: fixed "could not read that" reply, or silence when over budget
                -> never an engine call
```

---

## 10. Production reliability (Phase 7)

| Risk | Today | Proposal |
|---|---|---|
| Missing mentions | `since_id` cursor; up to 3 pages per poll; logs when truncated | **MUST:** a reconciliation sweep every 10 to 15 minutes: re-read mentions with `start_time` = now minus 30 minutes and let the claim table drop duplicates (costs $0.001 per re-read post). Raise `max_pages` adaptively. |
| Duplicate mentions | Primary-key claim in `x_mentions` | Keep. Key on the post id across providers, so a fallback source dedupes for free. |
| Out of order | Batch sorted oldest first; cursor only moves forward | Keep. Order across batches does not matter; each mention is independent. |
| Delayed events | Stale rule (15 min) | Keep. Tell late posters in the cabinet rather than replying. |
| API outage | 5xx is logged; the next poll retries | **SHOULD:** after N failed polls, switch to TwitterAPI.io `/twitter/user/mentions` (read only, API key only); switch back on success. |
| Rate limit (429) | Pauses until `x-rate-limit-reset` | Keep; add jitter. |
| Partial or malformed responses | Decode errors are logged; field-name fallback | **SHOULD:** count and alert on decode errors. |
| Deleted posts | Reply fails (403 or 404) and is logged | Keep; mark the outcome `reply_failed`. |
| Protected accounts | Their mentions are not visible to the bot | Document it in the site's help. |
| Provider changes | Dual field names; mock tests | **MUST:** a contract test against recorded real responses after the first dry run. |
| Pagination failures | `max_pages` bound; dedup by id | Keep. |
| Write failures | No retry, so no duplicates | **MUST:** add a `reply_pending` state. On restart, check whether the bot already replied before retrying. FxTwitter `/2/conversation/{id}` (free) or the bot's own timeline via X can show a reply from the bot. Retry at most once. |
| Duplicate replies | Prevented by never retrying | Keep; the check above preserves it. |
| Queue retries | No queue | Not needed now. |
| Crash after acting, before recording | The record stays `processing`; never re-run (safe), never replied | **MUST:** a startup sweep that marks old `processing` rows `interrupted` and surfaces them in the cabinet. Never re-run them. |

**Idempotency:** one row per post id, claimed before any action (built). The engine also
refuses a second session per wallet. Keep both.

**Cursor:** the stored `since_id` advances only past posts that were handled, and stops at the
cap (built). Add the reconciliation window above. If the fallback source has no `since_id`,
store a last-seen time per provider.

**Retry policy:**
- Reads: exponential backoff on 429 and 5xx, capped.
- Writes: no blind retry. Retry once only after verifying no reply exists.
- Never retry 400, 401, 402 or 403.

**Dead-letter:** use `x_mentions` itself. Rows with outcome `error`, `reply_failed` or
`interrupted` are the dead-letter set. Add a daily report and a cabinet view.

**Caching:**
- Persist card PNGs to disk or Postgres. Cards are regenerable from the stored session, so a
  render on cache miss also works.
- Cache any FxTwitter reads by post id for minutes to hours.
- Do not cache mention polls.

**FxTwitter without depending on it for discovery:** FxTwitter answers "show me this post" or
"did we already reply under it". It never decides what happened. Every path that uses it has a
fallback of "skip" or "ask X".

**Monitoring and alerts (SHOULD):**
- Mentions per minute.
- Discovery lag (created to claimed, p95).
- Replies per day against the reply budget.
- 403 and 429 counts.
- Spend against the cap.
- Stale and unparsed rates.
- Engine conflicts.
- Alert when lag exceeds 2 minutes, spend passes 80%, 403s pass zero, or there is no poll
  success for 5 minutes.

---

## 11. Final decision (Phase 8)

### Recommended architecture

```
                   +------------------------------+
   X (official) -->| Mention source               |<-- TwitterAPI.io /twitter/user/mentions
   GET mentions    | primary: X API (OAuth 1.0a)  |    (fallback, API key only, read only)
                   +--------------+---------------+
                                  v
                   x_mentions claim (post id, exactly once)  -- Postgres
                                  v
                   deterministic grammar (Rust) --no match--> optional classifier sidecar
                                  v                            (suggests text only)
                   caps, gates, link, settings
                                  v
                   engine (paper / live, risk, kill switch) -- PopDEX
                                  v
                   reply budget --> POST /2/tweets (official, own keys) | cabinet only
                                  v
   FxTwitter (optional, best effort): "did the bot already reply?" check, display enrichment
```

### Provider responsibilities

| Job | Provider |
|---|---|
| Mention discovery | X API (primary); TwitterAPI.io (fallback, read only) |
| Replies, media, DMs | X API only, with the bot's own OAuth keys |
| Context, profiles, threads | Not needed; FxTwitter for optional enrichment |
| Search, quotes, trends | Not needed |
| Real-time push | Not needed at launch (15 s polling). Later: TwitterAPI.io filter rule `@pinmaker` once its billing is confirmed |

### What should remain unchanged

The Rust grammar and executor, the templates and cards, the OAuth 1.0a client, the
`x_mentions` claim, the stale and repost rules, the per-user limit, the spend cap, the dry-run
and live gates, and "only the author's own text is parsed".

### What should improve, by priority

**MUST HAVE (before the first live post)**
1. **Run `--x dry-run` against real X** for a few days. Record real responses into contract
   tests, and confirm the field names and owned-read billing.
2. **Confirm the account's real write limits** (200 or 2,400, and whether API posts count) in
   the developer console and in X's approval reply. Add them to config.
3. **Add a reply budget:** a daily and per-30-minute counter, with priority for
   state-changing commands. Read-only commands fall back to the cabinet when the budget is
   short.
4. **Recover from crashes:** a `processing` sweep to `interrupted`, plus a `reply_pending`
   state with a single verified retry.
5. **Add a reconciliation sweep** (a 30-minute window every 10 to 15 minutes).
6. **Deploy:** a service unit or container on the owner's server, Postgres with backups, and
   secrets in the environment only.

**SHOULD HAVE (first month)**
1. TwitterAPI.io read-only fallback for discovery behind a feature flag, deduped by post id.
2. Metrics and alerts as listed above.
3. Persist cards, or re-render them on cache miss.
4. Retention for `x_mentions` and logs.
5. A cabinet view for refused, failed and interrupted posts.
6. Plan PopDEX capacity: ask PopDEX about builder terms for more than 10 live wallets per IP.

**NICE TO HAVE**
1. The optional GLiNER2.5-Decide sidecar for "did you mean" replies, after benchmarking on
   real parse failures.
2. Filter-rule push (TwitterAPI.io) for sub-second discovery, once billing is confirmed in
   writing.
3. FxTwitter check for "already replied?" and display enrichment.
4. TwitterAPI.io as the primary discovery source if volume passes about 10,000 mentions a day
   and a trial shows the same completeness as X.

### Answers

- **A. Can FxTwitter handle most read-only operations?**
  - For a general social app, partly: posts, profiles, conversations, reposters, media and
    trends work today, best effort.
  - Timelines and followers failed live, and search, quotes and mention discovery are off.
  - For this product the question barely arises, because the command path needs no reads
    beyond the mention itself.
- **B. Which operations must stay on a paid API?** Mention discovery (no free source exists)
  and every write. Writes should stay on the **official** X API, not TwitterAPI.io.
- **C. Can the hybrid cut paid consumption substantially?** Only on mention reads, from $0.001
  to $0.00015 per mention plus a $26/month polling floor. That is $12 to $1,250 a month across
  the scenarios. Replies dominate cost and are capped by X either way.
- **D. Is the architecture appropriate for 10,000 users?** The software is. The platforms are
  not, as is:
  - One X account cannot reply to most commands at 10,000 daily users. Design for a reply
    budget and the cabinet.
  - PopDEX allows about 10 live wallets per server IP.
  - Paper sessions scale on one server.
- **E. The cheapest reliable architecture to deploy:**
  - One server, Postgres, the current Rust binary.
  - The official X API for discovery (empty polls are free) and replies.
  - A reply budget.
  - TwitterAPI.io as a credential-free read fallback.
  - No Redis, no paid AI.
  - Roughly $114 to $2,328 a month in X fees across the scenarios (cap-dependent), plus the
    server.
- **F. Continue or change course?**
  - Continue with the current direction: official API, deterministic Rust core.
  - Do not adopt the proposed hybrid's write path or FxTwitter-as-primary.
  - Before scaling, do the MUST items, especially confirming X's write limits and adding the
    reply budget, which shape the product more than any provider choice.

---

## Sources

- FxTwitter OpenAPI: https://api.fxtwitter.com/2/openapi.json
- FxEmbed API introduction (rate limit): https://docs.fxembed.com/api/introduction/
- FxEmbed Twitter API index: https://docs.fxembed.com/api/twitter/
- FxEmbed credentials (self-hosting): https://github.com/FxEmbed/FxEmbed/blob/main/docs/src/content/docs/deployment/credentials.mdx
- FxEmbed repository (MIT): https://github.com/FxEmbed/FxEmbed
- TwitterAPI.io docs index: https://docs.twitterapi.io/llms.txt
- TwitterAPI.io pricing: https://docs.twitterapi.io/pricing and https://twitterapi.io/pricing
- TwitterAPI.io rate limits, pagination, errors, authentication: https://docs.twitterapi.io/rate-limits , /pagination , /errors , /authentication
- TwitterAPI.io mentions: https://docs.twitterapi.io/api-reference/endpoint/get_user_mention
- TwitterAPI.io advanced search: https://docs.twitterapi.io/api-reference/endpoint/tweet_advanced_search
- TwitterAPI.io WebSocket: https://docs.twitterapi.io/websocket-stream
- TwitterAPI.io filter rules: https://docs.twitterapi.io/api-reference/endpoint/add_webhook_rule
- TwitterAPI.io writes and login: https://docs.twitterapi.io/api-reference/post-action-v2 , /endpoint/create_tweet_v2 , /endpoint/user_login_v2
- TwitterAPI.io Twitter Stream: https://twitterapi.io/twitter-stream
- X API pricing: https://docs.x.com/x-api/getting-started/pricing
- X API rate limits: https://docs.x.com/x-api/fundamentals/rate-limits
- X account limits (page refuses automated fetches; figures as quoted by search): https://help.x.com/en/rules-and-policies/x-limits
- X DM FAQ: https://help.x.com/en/using-x/direct-message-faqs
- GLiNER2.5-Decide: https://fastino.ai/blog/gliner-2-5-decide-open-weight-decision-model
- JevBreak (adversarial study): https://arxiv.org/pdf/2611.03759
- Hetzner Cloud pricing: https://www.hetzner.com/cloud/
