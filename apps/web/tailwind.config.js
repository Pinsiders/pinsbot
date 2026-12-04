/** @type {import('tailwindcss').Config} */
// PINS in the Pinsider look (the popdex-ui pack, ui.pinsider.org): violet on near-black, glass
// surfaces, Manrope for words and JetBrains Mono for figures. The names stay the site's own
// (ink, surface, line, fg, muted, brand, good, bad) so every component follows the palette.
export default {
  content: ['./app/**/*.{ts,tsx}', './components/**/*.{ts,tsx}'],
  theme: {
    extend: {
      colors: {
        ink: '#0b0b0d',
        surface: { DEFAULT: '#141518', 2: '#1b1c20', 3: '#26272c' },
        line: { DEFAULT: '#26272c', 2: '#34363c' },
        muted: '#a0a3a7',
        dim: '#6c6f75',
        fg: '#f4f4f6',
        bone: '#f4f4f6',
        brand: { DEFAULT: '#4d42fc', bright: '#645aff', soft: '#8077ff', tint: '#bdb9ff', deep: '#201c5c', glow: '#8077ff' },
        good: { DEFAULT: '#17a781', light: '#5fd1b3' },
        bad: '#f03277',
        warn: '#f5c46b',
      },
      fontFamily: {
        sans: ['var(--font-sans)', 'Manrope', 'system-ui', '-apple-system', 'sans-serif'],
        mono: ['var(--font-mono)', '"JetBrains Mono"', 'ui-monospace', 'SFMono-Regular', 'Menlo', 'monospace'],
      },
      letterSpacing: { brand: '0.12em' },
      boxShadow: {
        glow: '0 8px 24px -10px rgba(77, 66, 252, 0.8)',
        card: 'inset 0 1px 0 rgba(255, 255, 255, 0.06), 0 30px 90px -30px rgba(77, 66, 252, 0.35), 0 24px 48px -24px rgba(0, 0, 0, 0.7)',
      },
      transitionTimingFunction: { pd: 'cubic-bezier(0.22, 1, 0.36, 1)' },
    },
  },
  plugins: [],
};
