import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

// With its extension: Next has no exports map, so plain Node needs the file's own name.
import { ImageResponse } from 'next/og.js';
import { createElement as h } from 'react';

/**
 * Draws PINS's wide social card and writes it beside the page: app/opengraph-image.png and
 * app/twitter-image.png, each with its alt text file. Run it after changing the copy:
 * `node apps/web/scripts/social-card.mjs`. The PNGs are committed, so the build serves them
 * as they are and draws nothing.
 *
 * The card follows the Pinsider pack, as Pinsider's own cards do (creator-web
 * scripts/social-cards.mjs): the page ground with its 48px grid and violet light, the
 * lock-up "[mark] Pinsider /PINS", a pill, a display headline with its last word in
 * brand-soft, a muted line, beside the square mark (app/icon.png) on its glow. Manrope at
 * 500, 700 and 800 (static instances, Latin only) is in scripts/fonts with its licence.
 */

export const CARD = {
  pill: 'Trading bot on X',
  headline: ['Trade the', 'tweet'],
  line: 'Reply under any post with @pinsbot l10b50. PINS trades it on your own PopDEX account.',
  alt: 'The Pinsider mark beside "Trade the tweet": reply under any post with @pinsbot l10b50 and PINS trades it on your own PopDEX account.',
};

const SIZE = { width: 1200, height: 630 };
const APP_DIR = fileURLToPath(new URL('../app/', import.meta.url));
const FONT_DIR = fileURLToPath(new URL('./fonts/', import.meta.url));
const FONTS = [
  ['Manrope-Medium.ttf', 500],
  ['Manrope-Bold.ttf', 700],
  ['Manrope-ExtraBold.ttf', 800],
].map(([file, weight]) => ({ name: 'Manrope', data: readFileSync(path.join(FONT_DIR, file)), weight, style: 'normal' }));

const COLOR = { background: '#0b0b0d', text: '#f4f4f6', muted: '#a0a3a7', brandSoft: '#8077ff', brandTint: '#bdb9ff' };

/** The Pinsider mark, a P of four blocks, in the text colour. */
function mark(height) {
  return h(
    'svg',
    { width: (height * 787.35) / 984.18, height, viewBox: '118.33 19.91 787.35 984.18' },
    h('path', {
      fill: COLOR.text,
      d: 'M315.16 610.42h393.67v196.84H315.16zM708.84 216.74h196.84v393.67H708.84zM315.16 19.91h393.67v196.84H315.16zM118.33 216.74h196.84v787.35H118.33z',
    }),
  );
}

function layer(style) {
  return h('div', { style: { position: 'absolute', top: 0, left: 0, width: '100%', height: '100%', display: 'flex', ...style } });
}

function card(icon) {
  const [plain, accent] = CARD.headline;
  return h(
    'div',
    { style: { width: '100%', height: '100%', display: 'flex', position: 'relative', backgroundColor: COLOR.background, fontFamily: 'Manrope', color: COLOR.text } },
    layer({
      backgroundImage: 'linear-gradient(rgba(255,255,255,0.035) 1px, transparent 1px), linear-gradient(90deg, rgba(255,255,255,0.035) 1px, transparent 1px)',
      backgroundSize: '48px 48px',
    }),
    layer({
      backgroundImage: [
        'radial-gradient(circle at 80% 50%, rgba(100,90,255,0.40), transparent 36%)',
        'radial-gradient(circle at 34% 44%, rgba(77,66,252,0.30), transparent 50%)',
        'radial-gradient(circle at 60% 14%, rgba(240,50,119,0.10), transparent 28%)',
        'radial-gradient(circle at 100% 100%, rgba(100,90,255,0.18), transparent 42%)',
        'linear-gradient(180deg, rgba(11,11,13,0), rgba(11,11,13,0.55))',
      ].join(', '),
    }),
    h(
      'div',
      { style: { position: 'relative', display: 'flex', width: '100%', height: '100%', padding: '64px 72px', alignItems: 'center', justifyContent: 'space-between' } },
      h(
        'div',
        { style: { display: 'flex', flexDirection: 'column', width: 690, height: '100%' } },
        h(
          'div',
          { style: { display: 'flex', alignItems: 'center', gap: 12 } },
          mark(32),
          h('div', { style: { fontSize: 30, fontWeight: 800, letterSpacing: '-0.015em' } }, 'Pinsider'),
          h('div', { style: { fontSize: 26, fontWeight: 700, color: COLOR.brandSoft } }, '/PINS'),
        ),
        h(
          'div',
          { style: { display: 'flex', flexDirection: 'column', marginTop: 'auto', marginBottom: 'auto' } },
          h(
            'div',
            {
              style: {
                display: 'flex',
                alignSelf: 'flex-start',
                fontSize: 18,
                fontWeight: 700,
                letterSpacing: '0.12em',
                textTransform: 'uppercase',
                color: COLOR.brandTint,
                backgroundColor: 'rgba(128,119,255,0.14)',
                border: '1px solid rgba(128,119,255,0.28)',
                borderRadius: 8,
                padding: '6px 12px',
              },
            },
            CARD.pill,
          ),
          h(
            'div',
            { style: { display: 'flex', flexDirection: 'column', marginTop: 26, fontSize: 96, fontWeight: 800, lineHeight: 1.0, letterSpacing: '-0.04em' } },
            h('span', null, plain),
            h('span', { style: { color: COLOR.brandSoft } }, accent),
          ),
          h('div', { style: { display: 'flex', marginTop: 28, fontSize: 28, fontWeight: 500, lineHeight: 1.4, color: COLOR.muted } }, CARD.line),
        ),
      ),
      h('img', {
        src: icon,
        width: 300,
        height: 300,
        style: { borderRadius: 64, border: '2px solid rgba(255,255,255,0.12)', boxShadow: '0 40px 120px -20px rgba(77,66,252,0.65), 0 24px 48px -24px rgba(0,0,0,0.7)' },
      }),
    ),
  );
}

const icon = `data:image/png;base64,${readFileSync(path.join(APP_DIR, 'icon.png')).toString('base64')}`;
const png = Buffer.from(await new ImageResponse(card(icon), { ...SIZE, fonts: FONTS }).arrayBuffer());
for (const name of ['opengraph-image', 'twitter-image']) {
  writeFileSync(path.join(APP_DIR, `${name}.png`), png);
  writeFileSync(path.join(APP_DIR, `${name}.alt.txt`), CARD.alt);
  console.log(`[social-card] wrote app/${name}.png`);
}
