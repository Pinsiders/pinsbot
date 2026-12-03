// End-to-end smoke test of the signed-in flow, against a running web app and API:
// connect a wallet, sign in, plan a paper session, start it, watch the cabinet, stop it.
//
//   node scripts/e2e-paper.mjs [http://localhost:3100] [--shots /tmp/pm-e2e] [--watch 8000] [--width 1280]
//
// The wallet is a stand-in injected into headless Chrome (EIP-1193 plus an EIP-6963
// announcement) holding the public Hardhat test key 1. It only ever signs the sign-in
// message for the local API; paper sessions approve and send nothing.
import { mkdirSync } from 'node:fs';

import { chromium } from 'playwright-core';
import { walletContext } from './e2e-wallet.mjs';

const base = process.argv[2]?.startsWith('http') ? process.argv[2] : 'http://localhost:3100';
const shotsAt = process.argv.indexOf('--shots');
const shots = shotsAt > 0 ? process.argv[shotsAt + 1] : null;
const watchAt = process.argv.indexOf('--watch');
const watchMs = watchAt > 0 ? Number(process.argv[watchAt + 1]) : 8000;
const widthAt = process.argv.indexOf('--width');
const width = widthAt > 0 ? Number(process.argv[widthAt + 1]) : 1280;
if (shots) mkdirSync(shots, { recursive: true });

const browser = await chromium.launch({ channel: 'chrome' });
const ctx = await walletContext(browser, width);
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
  await step('open the wizard', async () => {
    await page.goto(`${base}/start`, { waitUntil: 'networkidle' });
    await page.getByRole('button', { name: /^(Connect wallet|Sign in)$/ }).first().waitFor();
  });
  // wagmi restores an injected wallet that already authorized the site, as for a returning user
  if (await page.getByRole('button', { name: 'Connect wallet' }).isVisible()) {
    await step('connect the wallet', async () => {
      await page.getByRole('button', { name: 'Connect wallet' }).click();
      await page.getByText('Test Wallet').first().click();
      await page.getByRole('button', { name: 'Sign in' }).waitFor({ timeout: 15000 });
    });
  }
  await step('sign in', async () => {
    await page.getByRole('button', { name: 'Sign in' }).click();
    await page.getByText('Signed in as').first().waitFor({ timeout: 15000 });
  });
  await step('clear any running session', async () => {
    await page.goto(`${base}/app`, { waitUntil: 'domcontentloaded' });
    await page.waitForFunction(() => /Cabinet|Session \d/.test(document.body.innerText), null, { timeout: 30000 });
    if (await page.getByRole('button', { name: 'Stop session' }).isVisible()) {
      await page.getByRole('button', { name: 'Stop session' }).click();
      await page.getByRole('button', { name: 'Stop and close positions' }).click();
      await page.waitForFunction(() => /New session/.test(document.body.innerText), null, { timeout: 30000 });
    }
    await page.goto(`${base}/start`, { waitUntil: 'networkidle' });
  });
  await step('see the estimate', async () => {
    await page.getByText('Pop Tickets per week').waitFor({ timeout: 15000 });
  });
  await step('start a paper session', async () => {
    await page.getByRole('button', { name: 'Start paper session' }).click();
    await page.waitForURL('**/app', { timeout: 30000 });
    await page.getByRole('cell', { name: 'BTC', exact: true }).first().waitFor({ timeout: 30000 });
  });
  await step('watch it quote', async () => {
    await page.waitForFunction(() => document.body.innerText.includes('Quoting'), null, { timeout: 15000 });
    await page.waitForTimeout(watchMs);
  });
  await step('stop and verify flat', async () => {
    await page.getByRole('button', { name: 'Stop session' }).click();
    await page.getByRole('button', { name: 'Stop and close positions' }).click();
    await page.waitForFunction(() => /Stopped/.test(document.body.innerText) && /New session/.test(document.body.innerText), null, { timeout: 30000 });
  });
  const summary = await page.evaluate(() => document.querySelector('.pd-statrow')?.textContent ?? '');
  console.log(`cabinet: ${summary.replace(/\s+/g, ' ').trim()}`);
  if (errors.length) throw new Error(`page errors:\n  ${errors.join('\n  ')}`);
  console.log('e2e passed');
} catch (e) {
  if (shots) await page.screenshot({ path: `${shots}/failure.png`, fullPage: true });
  console.error(`FAILED: ${e.message}`);
  process.exitCode = 1;
} finally {
  await browser.close();
}
