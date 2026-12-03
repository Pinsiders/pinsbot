// A stand-in browser wallet for the e2e scripts: EIP-1193 plus an EIP-6963 announcement,
// holding the public Hardhat test key 1. It only ever signs sign-in messages for the local
// API; it has no funds and can sign nothing else.
import { privateKeyToAccount } from 'viem/accounts';

export const account = privateKeyToAccount('0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d');

export async function walletContext(browser, width = 1280) {
  const ctx = await browser.newContext({ viewport: { width, height: 900 } });
  await ctx.exposeFunction('__pmSign', (hex) => account.signMessage({ message: { raw: hex } }));
  await ctx.addInitScript((address) => {
    const provider = {
      async request({ method, params }) {
        switch (method) {
          case 'eth_requestAccounts':
          case 'eth_accounts':
            return [address];
          case 'eth_chainId':
            return '0x1';
          case 'net_version':
            return '1';
          case 'personal_sign':
            return window.__pmSign(params[0]);
          case 'wallet_getPermissions':
          case 'wallet_requestPermissions':
            return [{ parentCapability: 'eth_accounts' }];
          default:
            throw Object.assign(new Error(`test wallet: ${method} is not supported`), { code: 4200 });
        }
      },
      on() {},
      removeListener() {},
    };
    window.ethereum = provider;
    const info = { uuid: '9b0d7a43-0000-4000-8000-000000000001', name: 'Test Wallet', icon: 'data:image/svg+xml,%3Csvg xmlns=%22http://www.w3.org/2000/svg%22/%3E', rdns: 'org.example.testwallet' };
    const announce = () => window.dispatchEvent(new CustomEvent('eip6963:announceProvider', { detail: Object.freeze({ info, provider }) }));
    window.addEventListener('eip6963:requestProvider', announce);
    announce();
  }, account.address);
  return ctx;
}

/** Signs in on /start with the stand-in wallet. */
export async function signIn(page, base) {
  await page.goto(`${base}/start`, { waitUntil: 'networkidle' });
  await page.getByRole('button', { name: /^(Connect wallet|Sign in)$/ }).first().waitFor();
  if (await page.getByRole('button', { name: 'Connect wallet' }).isVisible()) {
    await page.getByRole('button', { name: 'Connect wallet' }).click();
    await page.getByText('Test Wallet').first().click();
  }
  await page.getByRole('button', { name: 'Sign in' }).waitFor({ timeout: 15000 });
  await page.getByRole('button', { name: 'Sign in' }).click();
  await page.getByText('Signed in as').first().waitFor({ timeout: 15000 });
}
