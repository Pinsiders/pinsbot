/*
 * Vendored from PopDEX-Campaign/apps/creator-web/lib/client/wallet/theme.ts (2026-11-25). See docs/DESIGN.md.
 */
import type { Theme } from '@rainbow-me/rainbowkit';

/**
 * RainbowKit's theme, built from the Pinsider-Styles tokens (styles/popdex-ui.tokens.json
 * and popdex-ui.css) rather than from one of RainbowKit's presets, so the connect dialog is
 * the site's own surface: the glass card (.pd-card, as the site's own dialog uses) with
 * its border and shadow, on the .pd-modal scrim, in Manrope, with the pack's 22px and 12px
 * corners. Option rows take the input and choice recipes, a selected row
 * .pd-choice.is-selected.
 *
 * What a theme cannot reach (the glass blur and its orbs, the entrance, title weight and
 * tracking, uppercase captions, the row borders, action buttons, link colour, focus) is
 * in styles/rainbowkit.css. theme.test.ts checks every value here against the token file.
 */
export const pinsiderTheme = {
  colors: {
    // Brand purple is the only call-to-action colour, with white on it.
    accentColor: '#4d42fc',
    accentColorForeground: '#ffffff',
    // Input recipe: rgba(255,255,255,0.10) border, rgba(14,14,18,0.55) fill.
    actionButtonBorder: 'rgba(255, 255, 255, 0.10)',
    actionButtonBorderMobile: 'rgba(255, 255, 255, 0.10)',
    actionButtonSecondaryBackground: 'rgba(14, 14, 18, 0.55)',
    // Muted glyph on a faint chip, like the pack's neutral icon square.
    closeButton: '#a0a3a7',
    closeButtonBackground: 'rgba(255, 255, 255, 0.06)',
    // RainbowKit's own connect button is never rendered (the page uses its .pd-btn), so
    // these only keep it in the palette.
    connectButtonBackground: '#4d42fc',
    connectButtonBackgroundError: '#f03277',
    connectButtonInnerBackground: 'rgba(14, 14, 18, 0.55)',
    connectButtonText: '#ffffff',
    connectButtonTextError: '#ffffff',
    connectionIndicator: '#17a781',
    // Download cards: the choice recipe's fill.
    downloadBottomCardBackground: 'rgba(14, 14, 18, 0.45)',
    downloadTopCardBackground: 'rgba(14, 14, 18, 0.45)',
    error: '#f03277',
    // Card border, and the segmented switch's quieter one.
    generalBorder: 'rgba(255, 255, 255, 0.09)',
    generalBorderDim: 'rgba(255, 255, 255, 0.08)',
    menuItemBackground: 'rgba(14, 14, 18, 0.45)',
    // .pd-modal: the backdrop's ground colour at 72%, blurred (blurs.modalOverlay).
    modalBackdrop: 'rgba(11, 11, 13, 0.72)',
    // Glass card recipe; its blur and orbs are in styles/rainbowkit.css.
    modalBackground: 'rgba(20, 21, 26, 0.55)',
    modalBorder: 'rgba(255, 255, 255, 0.09)',
    modalText: '#f4f4f6',
    modalTextDim: '#6c6f75',
    modalTextSecondary: '#a0a3a7',
    profileAction: 'rgba(14, 14, 18, 0.55)',
    // Ghost button hover.
    profileActionHover: 'rgba(77, 66, 252, 0.08)',
    profileForeground: 'rgba(14, 14, 18, 0.45)',
    // .pd-choice.is-selected border (its fill is set in styles/rainbowkit.css).
    selectedOptionBorder: '#8077ff',
    standby: '#f5c46b',
  },
  fonts: {
    // Manrope through next/font: globals.css sets --font-sans from --font-manrope.
    body: 'var(--font-sans)',
  },
  radii: {
    actionButton: '12px',
    connectButton: '12px',
    menuButton: '12px',
    modal: '22px',
    modalMobile: '22px',
  },
  shadows: {
    connectButton: '0 8px 24px -10px rgba(77,66,252,0.8)',
    dialog:
      'inset 0 1px 0 rgba(255,255,255,0.06), 0 30px 90px -30px rgba(77,66,252,0.35), 0 24px 48px -24px rgba(0,0,0,0.7)',
    profileDetailsAction: '0 8px 24px -10px rgba(77,66,252,0.8)',
    // A selected row is marked by its border and fill, as .pd-choice.is-selected is.
    selectedOption: 'none',
    selectedWallet: 'none',
    walletLogo: 'none',
  },
  blurs: {
    modalOverlay: 'blur(6px)',
  },
} satisfies Theme;
