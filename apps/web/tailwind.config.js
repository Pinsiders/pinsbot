/** @type {import('tailwindcss').Config} */
// makrtakr's look, in step with @makrtakrbot on X: X's black ("Lights out"), the logo's red, an
// off-white like the mark, and X's own grays for secondary text and lines.
export default {
  content: ['./app/**/*.{ts,tsx}', './components/**/*.{ts,tsx}'],
  theme: {
    extend: {
      colors: {
        ink: '#000000',
        surface: { DEFAULT: '#0b0b0c', 2: '#16181c', 3: '#1f2125' },
        line: '#2f3336',
        muted: '#8b9196',
        fg: '#e7e9ea',
        bone: '#ebe9e4',
        brand: { DEFAULT: '#d9141e', bright: '#ef2b2f', deep: '#a8020f', glow: '#ff1a1f' },
        good: '#00ba7c',
        bad: '#ff6b6b',
      },
      fontFamily: {
        sans: ['-apple-system', 'BlinkMacSystemFont', '"Segoe UI"', 'Inter', 'Roboto', '"Helvetica Neue"', 'Arial', 'sans-serif'],
        mono: ['ui-monospace', 'SFMono-Regular', 'Menlo', 'monospace'],
      },
      letterSpacing: { brand: '0.38em' },
      boxShadow: {
        glow: '0 0 0 1px rgba(239,43,47,0.35), 0 10px 40px -10px rgba(239,43,47,0.55)',
      },
    },
  },
  plugins: [],
};
