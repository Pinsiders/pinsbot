import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

/**
 * Draws PINS's brand images in the landing's look (white paper, ink, one violet) with headless
 * Chrome, and writes them beside the pages. Run it after changing the copy or the look:
 * `node apps/web/scripts/brand-images.mjs`. The PNGs are committed, so the build serves them as
 * they are and draws nothing.
 *
 *   app/(site)/opengraph-image.png, twitter-image.png   the wide card link previews show
 *   app/(site)/icon.png, apple-icon.png                 the logo, framed on its head
 *   app/(app)/icon.png, apple-icon.png                  the same, for the app's address
 *   public/bot.png                                     the PINS account's avatar in the thread
 *
 * Chrome: $CHROME, or the usual place on a Mac. The card uses the site's two families, from
 * scripts/fonts with their licences (Latin subsets, SIL Open Font License); the thread in the
 * card uses the system font X itself falls back to.
 */

export const CARD = {
  headline: ['The reply', 'is the trade.'],
  line: 'Reply under any post with @pinsbot l10b50. PINS places the trade on your own PopDEX account and answers with the fill.',
  alt: 'PINS: "The reply is the trade." An X thread in which the reply "@pinsbot l10b50" is answered with the fill: Long BTC, 10x, $50, post to fill 4.80 s.',
};

const CHROME = process.env.CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const APP = fileURLToPath(new URL('../app/', import.meta.url));
const font = (file) => pathToFileURL(path.join(fileURLToPath(new URL('./fonts/', import.meta.url)), file)).href;

/**
 * The owner's logo (2026-12-07): the robot on its own lavender, `logo.png` beside this script.
 * It is framed on the head: at a favicon's or an avatar's size, the whole picture leaves the
 * face too small to read. HEAD is x, y and the side of that square, in the logo's pixels.
 */
const LOGO = new URL('./logo.png', import.meta.url);
const LOGO_SIDE = 1500;
const HEAD = [183, 86, 1000];
/** The logo filling a square box with its head. The box clips and gives the background. */
const headInBox = `position:absolute;left:${(-HEAD[0] / HEAD[2]) * 100}%;top:${(-HEAD[1] / HEAD[2]) * 100}%;width:${(LOGO_SIDE / HEAD[2]) * 100}%;height:${(LOGO_SIDE / HEAD[2]) * 100}%`;

/** The Pinsider mark, a P of four blocks. */
const MARK = 'M315.16 610.42h393.67v196.84H315.16zM708.84 216.74h196.84v393.67H708.84zM315.16 19.91h393.67v196.84H315.16zM118.33 216.74h196.84v787.35H118.33z';
const mark = (size, color = '#4d42fc') =>
  `<svg xmlns="http://www.w3.org/2000/svg" width="${(size * 787.35) / 984.18}" height="${size}" viewBox="118.33 19.91 787.35 984.18"><path fill="${color}" d="${MARK}"/></svg>`;

/** Renders one page with headless Chrome and returns its PNG. */
function shoot(html, width, height) {
  const dir = mkdtempSync(path.join(tmpdir(), 'pins-brand-'));
  const page = path.join(dir, 'page.html');
  const png = path.join(dir, 'out.png');
  writeFileSync(page, html);
  try {
    execFileSync(
      CHROME,
      [
        '--headless=new',
        '--disable-gpu',
        '--hide-scrollbars',
        '--no-first-run',
        '--user-data-dir=' + path.join(dir, 'profile'),
        '--window-size=' + width + ',' + height,
        '--virtual-time-budget=4000',
        '--screenshot=' + png,
        pathToFileURL(page).href,
      ],
      { stdio: ['ignore', 'ignore', 'ignore'] },
    );
    return readFileSync(png);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const face = `
@font-face { font-family: 'Bricolage Grotesque'; src: url('${font('BricolageGrotesque-latin.woff2')}') format('woff2'); font-weight: 200 800; }
@font-face { font-family: 'IBM Plex Mono'; src: url('${font('IBMPlexMono-Medium-latin.woff2')}') format('woff2'); font-weight: 500; }
`;

// -- the icon: the logo on its head, the page its frame ----------------------------------------

// The frame is set in pixels, not in vw and vh: headless Chrome lays a small window out at its
// own least size, and the picture would sit off the part of the page that is taken.
const iconPage = (size) => `<!doctype html><html><head><meta charset="utf-8"><style>
html, body { margin: 0; overflow: hidden; }
body { position: relative; width: ${size}px; height: ${size}px; background: #c7d0ed; }
</style></head><body><img src="${LOGO.href}" style="${headInBox}"></body></html>`;

// -- the card -----------------------------------------------------------------------------------

const INK = '#0a0a0e';
const MUTED = '#6c6b7a';
const VIOLET = '#4d42fc';

const avatar = (cls, inner) => `<span class="av ${cls}">${inner}</span>`;

const THREAD = `
<div class="thread">
  <div class="post main">
    <div class="rail">${avatar('big', 'B')}</div>
    <div><div class="who"><b>Big Account</b><span>@bigaccount</span></div>
      <div class="bigtext">Big news: we just added Bitcoin to our treasury.</div>
      <div class="meta">9:41 AM · Today</div></div>
  </div>
  <div class="post">
    <div class="rail">${avatar('you', 'Y')}</div>
    <div><div class="who"><b>You</b><span>@you</span></div>
      <div class="replying">Replying to @bigaccount</div>
      <div><span class="at">@pinsbot</span> <span class="parts">
        <span class="part"><i>l</i><u></u><em>Long</em></span><span class="part"><i>10</i><u></u><em>10x</em></span><span class="part"><i>b</i><u></u><em>BTC</em></span><span class="part"><i>50</i><u></u><em>$50</em></span>
      </span></div></div>
  </div>
  <div class="post">
    <div class="rail">${avatar('bot', `<img src="${LOGO.href}" alt="">`)}</div>
    <div><div class="who"><b>PINS</b><span>@pinsbot</span><span class="tag">Automated</span></div>
      <div class="answer">🟢 Long BTC · 10x<br>💵 Size: $50.00<br>🎯 Bought 0.001083 BTC at 46,156.00<br>⚡ Post to fill: 4.80 s<br>🏦 PopDEX</div></div>
  </div>
</div>`;

const card = () => `<!doctype html><html><head><meta charset="utf-8"><style>
${face}
* { box-sizing: border-box; margin: 0; padding: 0; }
html, body { width: 1200px; height: 630px; background: #fff; color: ${INK}; font-family: 'Bricolage Grotesque', system-ui, sans-serif; }
body { display: flex; gap: 64px; padding: 62px 64px 58px 72px; }
.left { display: flex; flex-direction: column; align-items: flex-start; width: 508px; padding-top: 4px; }
.brand { display: flex; align-items: center; gap: 10px; font-size: 28px; font-weight: 800; letter-spacing: -0.035em; line-height: 1; }
.label { font-family: 'IBM Plex Mono', monospace; font-size: 12.5px; font-weight: 500; letter-spacing: 0.1em; text-transform: uppercase; color: ${MUTED}; }
.label.violet { color: ${VIOLET}; }
.left .label { margin-top: 54px; }
h1 { margin-top: 18px; font-size: 92px; font-weight: 800; line-height: 0.9; letter-spacing: -0.045em; font-optical-sizing: auto; }
.line { margin-top: 22px; max-width: 440px; font-size: 21px; line-height: 1.45; font-weight: 450; color: #3b3a46; }
.btn { margin-top: 30px; padding: 12px 20px; border-radius: 10px; background: ${VIOLET}; color: #fff; font-size: 17px; font-weight: 600; }
.right { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 14px; }
.fig { display: flex; gap: 16px; }
.thread { background: #000; color: #e7e9ea; border-radius: 20px; padding: 0 20px; font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif; font-size: 14.5px; line-height: 19px; }
.post { display: flex; gap: 12px; padding: 14px 0; }
.post + .post { border-top: 1px solid #2f3336; }
.post.main { padding-top: 17px; }
.rail { flex: none; width: 38px; display: flex; flex-direction: column; align-items: center; }
.av { display: grid; place-items: center; width: 38px; height: 38px; border-radius: 50%; color: #fff; font-weight: 700; }
.av.big { background: linear-gradient(135deg, #e9b74d, #d8692b); }
.av.you { background: linear-gradient(135deg, #2cc4e6, #3a6cf0); }
.av.bot { position: relative; overflow: hidden; background: #c7d0ed; }
.av.bot img { ${headInBox} }
.who { display: flex; align-items: center; gap: 4px; white-space: nowrap; }
.who b { font-weight: 700; }
.who span { color: #71767b; }
.tag { margin-left: 8px; padding: 0 4px; border: 1px solid #2f3336; border-radius: 4px; font-size: 11px; line-height: 15px; }
.bigtext { margin-top: 5px; font-size: 20px; font-weight: 700; line-height: 25px; letter-spacing: -0.01em; }
.meta { margin-top: 7px; color: #71767b; font-size: 12.5px; }
.replying { color: #71767b; font-size: 12.5px; line-height: 16px; }
.at { color: #8f87ff; }
.parts { display: inline-flex; font-family: 'IBM Plex Mono', monospace; font-weight: 500; font-size: 14.5px; }
.part { display: inline-flex; flex-direction: column; align-items: center; min-width: 44px; }
.part + .part { margin-left: 3px; }
.part i { font-style: normal; line-height: 19px; }
.part u { width: calc(100% - 4px); height: 2px; margin-top: 1px; border-radius: 2px; background: #8f87ff; }
.part em { margin-top: 4px; font-style: normal; font-family: 'IBM Plex Mono', monospace; font-size: 9.5px; letter-spacing: 0.1em; text-transform: uppercase; color: #8f87ff; }
.answer { line-height: 20px; }
.under { display: flex; justify-content: space-between; align-items: baseline; border-top: 1px solid #e7e6ef; padding-top: 12px; }
</style></head><body>
<div class="left">
  <div class="brand">${mark(24)} PINS</div>
  <div class="label violet">Trading bot on X · @pinsbot</div>
  <h1>${CARD.headline.join('<br>')}</h1>
  <div class="line">${CARD.line}</div>
  <div class="btn">pinsider.bot</div>
</div>
<div class="right">
  <div class="fig"><span class="label violet">Fig. 1</span><span class="label">A reply, then the fill</span></div>
  ${THREAD}
  <div class="under"><span class="label">Post to fill: 4.80 s</span><span class="label">On your own PopDEX account</span></div>
</div>
</body></html>`;

// -- write them all -----------------------------------------------------------------------------

for (const [file, size] of [
  ['icon.png', 512],
  ['apple-icon.png', 180],
]) {
  const png = shoot(iconPage(size), size, size);
  for (const root of ['(site)', '(app)']) {
    writeFileSync(path.join(APP, root, file), png);
    console.log(`[brand-images] wrote app/${root}/${file}`);
  }
}

// the avatar the thread shows at 40 px: the same frame, large enough for any screen
const avatarPng = shoot(iconPage(240), 240, 240);
writeFileSync(new URL('../public/bot.png', import.meta.url), avatarPng);
console.log('[brand-images] wrote public/bot.png');

const cardPng = shoot(card(), 1200, 630);
for (const name of ['opengraph-image', 'twitter-image']) {
  writeFileSync(path.join(APP, '(site)', `${name}.png`), cardPng);
  writeFileSync(path.join(APP, '(site)', `${name}.alt.txt`), CARD.alt);
  console.log(`[brand-images] wrote app/(site)/${name}.png`);
}
