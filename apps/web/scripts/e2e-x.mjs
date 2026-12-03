// End-to-end test of Pinmaker on X against a running web app and an API started with
// `pinmaker serve --x sim`: sign in, get a link code, "post" it (simulator), see the link,
// post a volume command, watch the session in the cabinet, ask for stats (image), stop.
//
//   node scripts/e2e-x.mjs [http://localhost:3100] [--api http://127.0.0.1:8787] [--shots dir]
import { mkdirSync } from 'node:fs';

import { chromium } from 'playwright-core';

import { signIn, walletContext } from './e2e-wallet.mjs';

const base = process.argv[2]?.startsWith('http') ? process.argv[2] : 'http://localhost:3100';
const arg = (name, dflt) => {
  const i = process.argv.indexOf(name);
  return i > 0 ? process.argv[i + 1] : dflt;
};
const api = arg('--api', 'http://127.0.0.1:8787');
const shots = arg('--shots', null);
if (shots) mkdirSync(shots, { recursive: true });
const AUTHOR = `e2e${Date.now() % 100000}`;

async function post(text) {
  const res = await fetch(`${api}/api/x/sim`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ author_id: AUTHOR, handle: 'e2e_tester', text }) });
  const v = await res.json();
  if (!res.ok) throw new Error(`sim ${res.status}: ${v.error}`);
  return v;
}

const browser = await chromium.launch({ channel: 'chrome' });
const ctx = await walletContext(browser);
const page = await ctx.newPage();
const errors = [];
page.on('pageerror', (e) => errors.push(String(e)));
const step = async (name, fn) => {
  const t = Date.now();
  await fn();
  console.log(`ok   ${name} (${Date.now() - t} ms)`);
  if (shots) await page.screenshot({ path: `${shots}/${name.replace(/\W+/g, '-')}.png`, fullPage: true });
};

try {
  await step('sign in', () => signIn(page, base));
  await step('clear any running session', async () => {
    await page.goto(`${base}/app`, { waitUntil: 'domcontentloaded' });
    await page.waitForFunction(() => /Cabinet|Session \d/.test(document.body.innerText), null, { timeout: 30000 });
    if (await page.getByRole('button', { name: 'Stop session' }).isVisible()) {
      await page.getByRole('button', { name: 'Stop session' }).click();
      await page.getByRole('button', { name: 'Stop and close positions' }).click();
      await page.waitForFunction(() => /New session/.test(document.body.innerText), null, { timeout: 30000 });
    }
    // a previous run may have linked this wallet: unlink from the site
    await fetch(`${api}/api/health`);
    await page.goto(`${base}/start`, { waitUntil: 'networkidle' });
    if (await page.getByText('Linked', { exact: true }).isVisible()) {
      await page.evaluate(() => fetch('/api/x/unlink', { method: 'POST' }));
      await page.reload({ waitUntil: 'networkidle' });
    }
  });
  let linkPost = '';
  await step('get a link code', async () => {
    await page.getByRole('button', { name: 'Get my link code' }).click();
    const code = page.locator('.pd-code', { hasText: 'link PM' }).first();
    await code.waitFor({ timeout: 15000 });
    linkPost = (await code.innerText()).trim();
    if (!/^@\w+ link PM[A-Z0-9]{6}$/.test(linkPost)) throw new Error(`unexpected post text: ${linkPost}`);
  });
  await step('post the code on X (simulator) and see the link', async () => {
    const r = await post(linkPost.toUpperCase().replace(/^@\w+/, (h) => h.toLowerCase()));
    if (r.outcome !== 'done') throw new Error(`link: ${JSON.stringify(r)}`);
    await page.getByText('@e2e_tester').waitFor({ timeout: 15000 });
  });
  await step('post a volume command', async () => {
    const r = await post('@pinmaker BTC Vol 2,000 size 250');
    if (!String(r.reply).startsWith('Started: BTC volume to $2,000')) throw new Error(`volume: ${JSON.stringify(r)}`);
  });
  await step('see it in the cabinet', async () => {
    await page.goto(`${base}/app`, { waitUntil: 'domcontentloaded' });
    await page.getByRole('cell', { name: 'BTC', exact: true }).first().waitFor({ timeout: 30000 });
    await page.getByText('Volume by post').waitFor();
    await page.getByText('@pinmaker BTC Vol 2,000 size 250').waitFor({ timeout: 15000 });
  });
  await step('ask for stats and see the image', async () => {
    const r = await post('@pinmaker how much vol today?');
    if (!r.card_url) throw new Error(`stats: ${JSON.stringify(r)}`);
    await page.getByRole('button', { name: 'Refresh' }).click();
    const img = page.locator(`img[src="${r.card_url}"]`);
    await img.waitFor({ timeout: 15000 });
    await img.scrollIntoViewIfNeeded();
    await page.waitForFunction((src) => {
      const el = document.querySelector(`img[src="${src}"]`);
      return el && el.complete && el.naturalWidth === 1200;
    }, r.card_url, { timeout: 15000 });
  });
  await step('stop by post', async () => {
    const r = await post('@pinmaker stop');
    if (!String(r.reply).startsWith('Stopping')) throw new Error(`stop: ${JSON.stringify(r)}`);
    await page.waitForFunction(() => /New session/.test(document.body.innerText), null, { timeout: 30000 });
  });
  if (errors.length) throw new Error(`page errors:\n  ${errors.join('\n  ')}`);
  console.log('e2e x passed');
} catch (e) {
  if (shots) await page.screenshot({ path: `${shots}/failure.png`, fullPage: true });
  console.error(`FAILED: ${e.message}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
