# Design provenance

Pinmaker uses the Pinsider design system exactly as shipped on the campaign site. The
authoritative description is `PopDEX-Campaign/docs/PINSIDER-DESIGN-SYSTEM.md`; this file
records what was copied, from where, and every change.

## Vendored files (copied 2026-11-24 from `PopDEX-Campaign/apps/creator-web`)

| Pinmaker path | Source | Changes |
|---|---|---|
| `apps/web/app/styles/popdex-ui.css` | `app/styles/popdex-ui.css` | none (byte-identical) |
| `apps/web/app/styles/popdex-ui.tokens.json` | `app/styles/popdex-ui.tokens.json` | none (byte-identical) |
| `apps/web/app/styles/rainbowkit.css` | `app/styles/rainbowkit.css` | none |
| `apps/web/tailwind.config.ts` | `tailwind.config.ts` | none (byte-identical; same content globs) |
| `apps/web/postcss.config.mjs` | `postcss.config.mjs` | none |
| `apps/web/app/globals.css` | `app/globals.css`, lines 1 to 2162 | The site layer only (font variables, brand lock-up, backdrop, base, modal, navigation, misc). The campaign's page sections (line 2163 onward) are not copied. Unused `@layer components` rules are dropped by Tailwind. |
| `apps/web/components/ui.tsx` | `components/ui.tsx` | `TierPill` and `PostStatusPill` removed (they depend on campaign packages). Everything else unchanged. |

## Vendored in milestone 5 (copied 2026-11-25 from `PopDEX-Campaign/apps/creator-web`)

| Pinmaker path | Source | Changes |
|---|---|---|
| `apps/web/lib/client/wallet/{chain,config,theme,wallets}.ts` | same paths | `chain.ts`: the RPC URL is `api.popdex.xyz` (nothing reads from it; wagmi needs one chain to start). Otherwise unchanged. |
| `apps/web/lib/client/wallet/copy.ts` | same path | The dialog disclaimer reads "Signing in is a message, not a transaction.", since setup steps later sign PopDEX actions. |
| `apps/web/lib/client/wallet/{rainbowkit-en,cuer-qr-code}.mjs` | same paths | none |
| `apps/web/lib/client/wallet/errors.ts` | `lib/client/wallet/sign-in.ts` | The wallet-error mapping only. |
| `apps/web/components/wallet/WalletProviders.tsx` | same path | none |
| `apps/web/components/client/{Modal,Toast,Segmented,CopyButton}.tsx`, `use-mounted.ts` | same paths | none |
| `apps/web/next.config.ts` (webpack section) | `next.config.ts` | The wallet aliases, the QR fix and the RainbowKit wording loader only. The app builds with webpack (`--webpack`), as creator-web does. |

## Stageshow kit

`apps/web/components/stageshow/kit` is the Stageshow skill's kit (`.claude/skills/stageshow/kit`,
MIT, licence alongside). Changes: one long dash in a `window.tsx` comment replaced; null checks
added in `act.ts`, `measure.ts`, `motion/Count.tsx` and `stage.tsx` for the app's
`noUncheckedIndexedAccess` (no behaviour change). The kit folder is excluded from the app's
typecheck and lint except for the files the hero imports, which are checked.

The landing hero (`apps/web/components/hero/PinmakerXHero.tsx`) shows the X flow: a post,
Pinmaker's reply, and the session card rolling to its target. The cabinet illustration
(`apps/web/components/hero/PinmakerHero.tsx`) now sits lower, under "Watch it work". Both were
built and filmed in the skill's preview (`.claude/skills/stageshow/examples/pinmaker-x` and
`pinmaker-hero`, each with its `REHEARSAL.md`), passing the rehearsal gate at 960 and 390 wide.
The site's ground is transparent, so a stage's edge is invisible there: frame the product
whole or fading at its foot, never bled off a side.

## Pinmaker additions

- **Lock-up:** mark, "Pinsider", then the brand-soft section label `/Pinmaker`, the same
  pattern as `/Campaign` and `/Creators`. The name lives in `apps/web/lib/brand.ts`.
- **Copy check:** `apps/web/scripts/check-copy.mjs` fails the build on a long dash, as the
  campaign build does, and on "on-chain" and its variants in Pinmaker's own pages.
- **`apps/web/app/pinmaker.css`:** Pinmaker's own primitives (FAQ row, how-it-works beat,
  wizard step key, market tile, data table, signed figures), each derived from a named pack
  recipe, loaded after `globals.css` so the vendored layer stays byte-identical.
- **Motion:** GSAP scenes and Radix popovers and dialogs must use the pack's easing
  (`cubic-bezier(0.22, 1, 0.36, 1)`), honour `prefers-reduced-motion`, and never move under
  text being read.

## Rules carried over

Dark only, glass cards with 22px corners, one purple primary action per view, every number in
JetBrains Mono with tabular figures, English only, sentence case, no exclamation marks, no
long dashes.
