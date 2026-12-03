/**
 * RainbowKit's English strings in the site's voice: sentence case for every title and
 * button, capitals only in pills and captions (the pack's copy rules), the site's own
 * "Try again" and ellipsis. RainbowKit writes its buttons in capitals ("GET", "RETRY")
 * and its titles in Title Case ("Connect a Wallet").
 *
 * RainbowKit keeps its English strings in one module, which both of its ways of loading
 * English go through. As a webpack loader for that module (next.config.ts), this file
 * returns the same module with these strings in place; scripts/check-bundle.mjs reads the
 * wording the same way, so the build checks what ships. A key RainbowKit no longer has
 * fails the build, so an update that renames one is noticed.
 */

/** New wording, by key path in RainbowKit's English locale. */
export const SITE_WORDING = {
  // Titles and buttons.
  'connect.title': 'Connect a wallet',
  'intro.title': 'What is a wallet?',
  'intro.digital_asset.title': 'A home for your digital assets',
  'intro.login.title': 'A new way to sign in',
  // "Sign in", as the site says it, where RainbowKit says "log in".
  'intro.description':
    "A wallet is used to send, receive, store, and display digital assets. It's also a new way to sign in, without needing to create new accounts and passwords on every website.",
  'intro.get.label': 'Get a wallet',
  'intro.learn_more.label': 'Learn more',
  'connect.new_to_ethereum.learn_more.label': 'Learn more',
  'get.title': 'Get a wallet',
  'get_options.mobile.title': '%{wallet} for mobile',
  'get_instructions.mobile.learn_more.label': 'Learn more',
  'get_instructions.extension.learn_more.label': 'Learn more',
  'get_instructions.desktop.learn_more.label': 'Learn more',
  // Buttons RainbowKit writes in capitals.
  'get.action.label': 'Get',
  'connect.secondary_action.get.label': 'Get',
  'connect.secondary_action.install.label': 'Install',
  'connect.secondary_action.retry.label': 'Try again',
  'connect.walletconnect.open.label': 'Open',
  // What each wallet in the "Get a wallet" list is.
  'get.mobile.description': 'Mobile wallet',
  'get.extension.description': 'Browser extension',
  'get.mobile_and_extension.description': 'Mobile wallet and extension',
  'get.mobile_and_desktop.description': 'Mobile and desktop wallet',
  // The site's ellipsis, as in its own "Connecting…".
  'connect.status.opening': 'Opening %{wallet}…',
  // Setup steps of the wallets the dialog offers.
  'wallet_connectors.metamask.qr_code.step2.title': 'Create or import a wallet',
  'wallet_connectors.metamask.extension.step2.title': 'Create or import a wallet',
  'wallet_connectors.rabby.extension.step2.title': 'Create or import a wallet',
  'wallet_connectors.okx.qr_code.step2.title': 'Create or import a wallet',
  'wallet_connectors.okx.extension.step2.title': 'Create or import a wallet',
  'wallet_connectors.bitget.qr_code.step2.title': 'Create or import a wallet',
  'wallet_connectors.bitget.extension.step2.title': 'Create or import a wallet',
  'wallet_connectors.trust.qr_code.step2.title': 'Create or import a wallet',
  'wallet_connectors.trust.qr_code.step3.title': 'Tap WalletConnect in settings',
  'wallet_connectors.trust.qr_code.step3.description':
    'Choose a new connection, then scan the QR code and confirm the prompt to connect.',
  'wallet_connectors.trust.extension.step2.title': 'Create or import a wallet',
  'wallet_connectors.coinbase.qr_code.step2.title': 'Create or import a wallet',
  'wallet_connectors.coinbase.extension.step2.title': 'Create or import a wallet',
  'wallet_connectors.rainbow.qr_code.step2.title': 'Create or import a wallet',
};

/**
 * A copy of RainbowKit's English `locale` with SITE_WORDING in place. Throws for a key
 * that is not a string in it.
 *
 * @param {Record<string, unknown>} locale
 * @returns {Record<string, unknown>}
 */
export function withSiteWording(locale) {
  const worded = structuredClone(locale);
  for (const [key, text] of Object.entries(SITE_WORDING)) {
    const path = key.split('.');
    const last = path.pop();
    /** @type {any} */
    let node = worded;
    for (const name of path) node = node?.[name];
    if (typeof node?.[last] !== 'string') throw new Error(`RainbowKit's English strings have no "${key}" any more`);
    node[last] = text;
  }
  return worded;
}

/** Where RainbowKit's module holds the strings: its source file's name, then a template literal. */
export const LOCALE_MARKER = '// src/locales/en_US.json';

/**
 * The span of the locale inside a RainbowKit module's source, opening and closing
 * backtick included, or null when the source does not hold it.
 *
 * @param {string} source
 * @returns {{ start: number; end: number; json: string } | null}
 */
export function localeIn(source) {
  const marker = source.indexOf(LOCALE_MARKER);
  if (marker === -1) return null;
  const start = source.indexOf('`', marker);
  const end = source.indexOf('`', start + 1);
  if (start === -1 || end === -1) return null;
  return { start, end: end + 1, json: source.slice(start + 1, end) };
}

/**
 * The webpack loader: RainbowKit's English module, with the template literal that holds
 * the strings replaced by a plain string of the reworded JSON.
 *
 * @param {string} source
 * @returns {string}
 */
export default function rainbowKitEnglish(source) {
  const found = localeIn(source);
  if (!found) throw new Error(`RainbowKit's English strings were not found (looked for "${LOCALE_MARKER}")`);
  const worded = JSON.stringify(withSiteWording(JSON.parse(found.json)));
  return source.slice(0, found.start) + JSON.stringify(worded) + source.slice(found.end);
}
