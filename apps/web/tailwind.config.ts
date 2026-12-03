import type { Config } from 'tailwindcss';

/**
 * Tailwind mapped onto the Pinsider-Styles tokens.
 *
 * Values mirror popdex-ui.tokens.json so a utility class and a `.pd-` primitive can never
 * drift apart. Nothing new is invented here: if a colour, radius or font is not in the
 * token file, it does not belong in this config.
 *
 * The default palette is switched off. The pack is explicit that Tailwind's emerald, rose,
 * cyan and amber must not appear; mapping them away at the config level makes that
 * impossible rather than merely discouraged.
 *
 * Fonts point at the CSS variables that globals.css sets from next/font, because next/font
 * renames each family to a hashed name and a literal 'Manrope' would miss it.
 */
export default {
  content: ['./app/**/*.{ts,tsx}', './components/**/*.{ts,tsx}', './lib/**/*.{ts,tsx}'],
  theme: {
    // Replaces the default palette rather than extending it.
    colors: {
      transparent: 'transparent',
      current: 'currentColor',
      white: '#ffffff',
      bg: '#0b0b0d',
      panel: '#141518',
      panel2: '#1b1c20',
      line: '#26272c',
      line2: '#34363c',
      text: '#f4f4f6',
      muted: '#a0a3a7',
      dim: '#6c6f75',
      brand: {
        DEFAULT: '#4d42fc',
        hover: '#645aff',
        soft: '#8077ff',
        tint: '#bdb9ff',
        deep: '#201c5c',
      },
      success: { DEFAULT: '#17a781', light: '#5fd1b3' },
      error: '#f03277',
      warning: '#f5c46b',
    },
    borderRadius: {
      none: '0',
      chip: '6px',
      kbd: '5px',
      control: '12px',
      'control-sm': '10px',
      segmented: '14px',
      card: '22px',
      full: '999px',
    },
    fontFamily: {
      sans: ['var(--font-sans)'],
      mono: ['var(--font-mono)'],
    },
    extend: {
      maxWidth: {
        dashboard: '1152px',
        form: '720px',
      },
      boxShadow: {
        card: 'inset 0 1px 0 rgba(255,255,255,0.06), 0 30px 90px -30px rgba(77,66,252,0.35), 0 24px 48px -24px rgba(0,0,0,0.7)',
        button: '0 8px 24px -10px rgba(77,66,252,0.8)',
        ring: '0 0 0 3px rgba(128,119,255,0.28)',
        'glow-purple': '0 0 12px rgba(128,119,255,0.8)',
        'glow-green': '0 0 12px rgba(23,167,129,0.7)',
      },
      transitionTimingFunction: {
        pd: 'cubic-bezier(0.22, 1, 0.36, 1)',
      },
      letterSpacing: {
        caption: '0.12em',
        counter: '0.06em',
        tight: '-0.015em',
      },
    },
  },
  plugins: [],
} satisfies Config;
