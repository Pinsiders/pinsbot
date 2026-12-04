# Rehearsal: PINS hero ("Trade the tweet"), Pinsider look

Built with the Stageshow skill. The source of truth is `.claude/skills/stageshow/examples/pins-hero`
(filmed there with `?capture=pins-hero`); this folder is its copy for the site. The two differ only
in imports (the site takes kit files from `components/kit` one by one) and fonts (the playground
loads the same Manrope and JetBrains Mono latin files locally; the site loads them through
`next/font`).

Started from: this project's earlier red X hero, itself from the `overlap` gold (a post page in a
window, fading at its foot as in `fade-crop`, a card in front on the window's column line). Replies
arrive with `Collapse reveal="drop"` as in `ai-chat`; the profit rolls with `Count` as in `story`.

Changed:
- Look: the Pinsider pack (ui.pinsider.org). Violet on near-black, the window and the card in glass
  with the pack's border, shadow and five drifting corner lights on the card, Manrope for words,
  JetBrains Mono for figures and the token, radius-6 uppercase pills, one easing curve.
- Colour, one per meaning: violet for PINS (the mention, the token's rules and captions, the
  account, the card's border), green for the fill, the finished clock and the profit.
- The token is the product: `@pinsbot l10b50` opens into its four parts, each with a glowing rule
  and what it means (LONG, 10X, BTC, $50), staggered 90ms apart.
- The window gained X's side column (filler), and the card sits over it on the thread's column line
  with its right edge on the window's: one 24px gutter around the composition.

Story: a big account (generic) posts market-moving news; a clock on the post counts the seconds;
you reply under it with one token; the token reads as four; PINS answers with the fill, stamped
"Filled at 0:03"; your PopDEX position comes forward and its profit rolls in.

Beats: open on the post (0 s); clock 0:01, your reply drops (1.2 s); the token opens (2.0 s); clock
0:02 (2.9 s); clock 0:03, the fill drops, the clock turns green (3.9 s); the card comes forward
(4.6 s); the profit rolls to +$1.84 (5.5 s); hold. Plays once in view, about 8 s. The poster
(reduced motion, screenshots) is the final frame.

Captured:
- Widths: 648 x 580 (the playground default, and at 1280 on the site, where the column is about
  640 wide) and 390 (the compact design, 358 x 700: one column, the card full width at the foot,
  no sparkline). The compact design starts below 540px of container.
- Look: dark only.

Gate: `rehearsal passed` with no lines at all, wide and 390, in the playground.

Film lines fixed on the way:
- jump, steps in its box, settle snap at 3.2 s: the playground's Google Fonts `@import` arrived
  after the film started and swapped the faces mid-run. The fonts are now local in the playground
  and self-hosted by next/font in the site.
- framing: the card ended 12px short of the stage's right edge. It is now 200 wide, its right edge
  on the window's.
- uneven gutters, framing (phone): before the replies opened, the phone window stopped short of
  the foot, then ran a sliver past it. The compact window now always runs well past, under the fade,
  and there are seven filler replies.
- settle snap (phone, 0.8px): the reply body was sized to its content, so it widened as the token
  opened. It now takes the row's width. Line boxes are whole pixels throughout.

Not checked, or checked only partly:
- On the site the film samples at about 32 ms (dev-mode React beside the grid canvas and the glass
  blur), so motion lines there are not conclusive; the motion was judged in the playground. The
  site run's "kit override: .ss-avatar" is the check misreading Next's bundled CSS (it cannot tell
  the kit's own stylesheet from the page's); the playground, where it can, has no such line.
- The film tool adds an attribute before React hydrates, so a site run logs a hydration warning
  that a visitor never gets.
- Light theme, right-to-left, and a production build were not filmed.
