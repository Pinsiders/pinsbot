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

## Pinmaker additions

- **Lock-up:** mark, "Pinsider", then the brand-soft section label `/Pinmaker`, the same
  pattern as `/Campaign` and `/Creators`. The name lives in `apps/web/lib/brand.ts`.
- **Copy check:** `apps/web/scripts/check-copy.mjs` fails the build on a long dash, as the
  campaign build does.
- **Motion:** GSAP scenes and Radix popovers and dialogs must use the pack's easing
  (`cubic-bezier(0.22, 1, 0.36, 1)`), honour `prefers-reduced-motion`, and never move under
  text being read.

## Rules carried over

Dark only, glass cards with 22px corners, one purple primary action per view, every number in
JetBrains Mono with tabular figures, English only, sentence case, no exclamation marks, no
long dashes.
