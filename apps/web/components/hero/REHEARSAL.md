# Rehearsal: PINS hero ("Trade the tweet")

Built with the Stageshow skill. The source of truth is `.claude/skills/stageshow/examples/redart-hero`
(filmed there with `?capture=redart-hero`); this folder is its copy for the site, importing the
kit files it needs from `components/kit` directly.

Started from: `examples/pinmaker-x` (this project's earlier X hero, itself from the `overlap` gold:
a post page whole across with a gutter, fading at its foot, the `fade-crop` recipe, and a card in
front over the page's side column). Replies arrive with `Collapse reveal="drop"` as in `ai-chat`.

Changed: the product is PINS (formerly makrtakr; the film was made under that name). X's black ("Lights out") with its line and gray tokens, brand red
only for the live clock and the bot's avatar (the logo), X blue for mentions, green for fills.
Story: a big account (generic, not a real person or company) posts market-moving news; a clock on
the post counts the seconds since; you reply right under it with `@pinsbot l10b50`;
PINS answers with the fill, stamped "Filled at 0:03"; your PopDEX position comes forward
over the side column. The second reply of an earlier draft was cut: it pushed the payoff into the
fade (the calmer frame wins).

Beats: open on the big post (0 s); clock 0:01, your reply drops (1.3 s); clock 0:02 (2 s); clock
0:03 and the bot's reply drops, the clock's dot turns green (3 s); the position card comes forward
(3.6 s); hold. Plays once in view, about 6.4 s; the poster is the final frame.

Captured:
- Widths: 960 wide (filmed at the playground's default and at 1280 on the site) and 390 (compact
  design, 358 x 640: the thread only, no side column or card).
- Look: dark only (the site has one theme).

Gate: `rehearsal passed` on the wide run and the 390 run in the playground.

Film lines fixed on the way:
- `framing` and `uneven gutters` on the side panel: it now runs off the page's foot (a bleed under
  the fade) instead of ending just short of it.
- `touching` between the big post's text and its top row: the clock's digits used `Count`, whose
  digit strips extend the row's box; the clock now uses `Roll`, and the row has a fixed height.
- `framing` on the cut second reply (real words under the crop): the second reply was removed.
- `layout` on the page's last filler reply: the page is now tall enough for its filler.
- `steps in its box` on the clock, on the site only: the demo's wrapper rose in with a transform
  as the page loaded. It now fades in without moving (`.rh-fade`); its own story is the motion.

Still reported on the site, judged false positives:
- `kit override` on `.ss-avatar`: Tailwind's preflight (`*, ::before, ::after { box-sizing;
  border }`) matches every element on the page, and the check exempts kit CSS only by file path.
  The kit neutralizes host resets inside stages (`:where(.ss-stage, .ss-stage *) { border-width:
  revert-layer; ... }`); nothing on the site restyles the avatar. Same as the earlier pinmaker-x host.
- A hydration notice while filming only: the film script tags the stage before React hydrates. A
  normal load has none.
- `401` on `/api/me`: the page asks whether a wallet is signed in; signed out is the answer.

Assumptions: the reply text is the bot's real fill reply; the price and size are illustrative and
consistent ($50 at ~61,240 floors to 0.0008 BTC on PopDEX's 0.0001 lot). "2.4M views" only tells the viewer the account
is big.

Not checked: Safari and Firefox (Chrome only), Windows forced colors, a fresh-eye review by a
second reviewer.

Update 2026-12-02: the words changed for PINS (handle, turbo token, PopDEX in the reply and the
card). The film was not re-run after this change; the strings are about the same width, but
`--gate` should be run again before the next release.
