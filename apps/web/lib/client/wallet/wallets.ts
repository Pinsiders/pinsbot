/*
 * Vendored from PopDEX-Campaign/apps/creator-web/lib/client/wallet/wallets.ts (2026-11-25). See docs/DESIGN.md.
 */
import type { Wallet, WalletList } from '@rainbow-me/rainbowkit';
import {
  bitgetWallet,
  coinbaseWallet,
  injectedWallet,
  metaMaskWallet,
  okxWallet,
  rabbyWallet,
  rainbowWallet,
  trustWallet,
  walletConnectWallet,
} from '@rainbow-me/rainbowkit/wallets';
import type { EIP1193Provider } from 'viem';
import { createConnector } from 'wagmi';
import { injected } from 'wagmi/connectors';

import { FIND_WALLET_URL } from './copy';

/**
 * The wallets the connect dialog offers. Wallets only: RainbowKit has no email, social,
 * passkey or in-app sign-in, and nothing here adds one. Coinbase Wallet is held to its
 * extension or the browser inside its app, because without them its SDK opens Coinbase's
 * own window, which offers a passkey smart wallet. RainbowKit's `base` wallet (a passkey
 * smart wallet) is left out for the same reason.
 *
 * WalletConnect, the route from a desktop page to a wallet app on a phone, needs a project
 * id (NEXT_PUBLIC_WALLETCONNECT_PROJECT_ID). Without one, every wallet that would connect
 * through it is offered only as "not installed" (its download links, never a QR code), and
 * the WalletConnect entry itself is left out, so nothing in the dialog can fail for want of
 * the id. Wallets in this browser (extensions, and the browsers inside wallet apps) work
 * either way.
 *
 * Wallets in this browser are found by asking each to announce itself (EIP-6963,
 * announcedWallets), not only through window.ethereum, which holds one extension at a
 * time: with MetaMask and OKX installed, say, OKX may hold it, and MetaMask is still
 * listed as installed, connecting to its own extension. A named wallet uses its
 * announcement when it made one; every other announced wallet gets an entry of its own
 * under the name and icon it gave; and "Browser Wallet" (window.ethereum) stays as the
 * fallback for a wallet that announces nothing.
 *
 * Every connection also skips RainbowKit's network switch, and signing skips wagmi's
 * (withoutChainSwitch): a message needs no network, so the wallet is never asked to
 * switch or add one, neither to connect nor to sign.
 */

type CreateWallet = WalletList[number]['wallets'][number];
type CreateConnector = Wallet['createConnector'];

/** Every wallet id the dialog can show, for the tests. */
export const WALLET_IDS = [
  'injected',
  'metaMask',
  'rabby',
  'okx',
  'bitget',
  'trust',
  'coinbase',
  'rainbow',
  'walletConnectQr',
] as const;

export const GROUP_NAMES = { popular: 'Popular', more: 'More' } as const;

/**
 * The WalletConnect entry's id. RainbowKit adds the official WalletConnect modal (its own
 * look, with its own wallet catalogue) to any wallet whose id is exactly "walletConnect";
 * under another id the entry shows RainbowKit's own QR code, inside this site's dialog.
 */
const WALLET_CONNECT_QR_ID = 'walletConnectQr';

/**
 * A project id that is never used: wallets that would connect through WalletConnect are
 * built with it only to read their names, icons and download links, and their connectors
 * are replaced before anything could use it (notInstalled).
 */
const UNUSED_PROJECT_ID = 'unused';

type PhoneHints = Pick<Navigator, 'userAgent' | 'platform' | 'maxTouchPoints'>;

/** RainbowKit's own phone test (src/utils/isMobile.ts), which also picks its phone layout. */
export function isPhone(hints: PhoneHints | undefined = globalThis.navigator): boolean {
  if (!hints) return false;
  return (
    /android/i.test(hints.userAgent) ||
    /iPhone|iPod|iPad/.test(hints.userAgent) ||
    (hints.platform === 'MacIntel' && hints.maxTouchPoints > 1)
  );
}

interface InjectedProvider {
  isCoinbaseBrowser?: boolean;
  isCoinbaseWallet?: boolean;
  providers?: InjectedProvider[];
}

function injectedProvider(): InjectedProvider | undefined {
  return (globalThis as { ethereum?: InjectedProvider }).ethereum;
}

/**
 * True when Coinbase Wallet can connect without Coinbase's window: its extension, or the
 * browser inside its app. Mirrors getCoinbaseInjectedProvider in @coinbase/wallet-sdk.
 */
export function coinbaseInBrowser(): boolean {
  if ((globalThis as { coinbaseWalletExtension?: unknown }).coinbaseWalletExtension) return true;
  return injectedProvider()?.isCoinbaseBrowser === true;
}

/** An injected connector held to one provider, or to none for a wallet that is not installed. */
function injectedConnector(wallet: Pick<Wallet, 'id' | 'name'>, provider: EIP1193Provider | undefined): CreateConnector {
  return (walletDetails) =>
    createConnector((config) => ({
      ...injected({ target: { id: wallet.id, name: wallet.name, provider: () => provider } })(config),
      ...walletDetails,
    }));
}

/**
 * The wallet as "not installed": RainbowKit then offers only its download links. The QR,
 * phone and desktop routes are dropped, since each one is WalletConnect.
 */
export function notInstalled(wallet: Wallet): Wallet {
  const { qrCode: _qrCode, mobile: _mobile, desktop: _desktop, ...rest } = wallet;
  return { ...rest, installed: false, createConnector: injectedConnector(wallet, undefined) };
}

// ------------------------------------------------------------------ announced wallets

/** A wallet in this browser that announced itself (EIP-6963), with the provider it gave. */
export interface AnnouncedWallet {
  info: { uuid: string; name: string; icon: string; rdns: string };
  provider: EIP1193Provider;
}

function isAnnouncedWallet(value: unknown): value is AnnouncedWallet {
  const { info, provider } = (value ?? {}) as Partial<AnnouncedWallet>;
  return (
    typeof info?.uuid === 'string' &&
    typeof info.name === 'string' &&
    info.name.trim() !== '' &&
    typeof info.icon === 'string' &&
    typeof info.rdns === 'string' &&
    info.rdns !== '' &&
    typeof provider?.request === 'function'
  );
}

/**
 * Asks every wallet in this browser to announce itself (EIP-6963) and returns them, the
 * first per reverse-DNS id. A wallet answers the request inside dispatchEvent, so the list
 * is complete when this returns. Extensions are in the page long before the wallet step
 * loads; one that only arrives later is not listed until the page reloads.
 */
export function announcedWallets(target: EventTarget | undefined = globalThis.window): AnnouncedWallet[] {
  if (typeof target?.dispatchEvent !== 'function') return [];
  const byRdns = new Map<string, AnnouncedWallet>();
  const onAnnounce = (event: Event): void => {
    const detail: unknown = (event as CustomEvent<unknown>).detail;
    if (isAnnouncedWallet(detail) && !byRdns.has(detail.info.rdns)) byRdns.set(detail.info.rdns, detail);
  };
  target.addEventListener('eip6963:announceProvider', onAnnounce);
  try {
    target.dispatchEvent(new Event('eip6963:requestProvider'));
  } finally {
    target.removeEventListener('eip6963:announceProvider', onAnnounce);
  }
  return [...byRdns.values()];
}

/**
 * The reverse-DNS id each named wallet announces itself under, as RainbowKit's own wallet
 * gives it (wallets.test.ts checks they agree). A wallet's other builds announce under a
 * longer id that starts with it (io.metamask.mobile, io.metamask.flask).
 */
export const NAMED_RDNS = {
  metaMask: 'io.metamask',
  rabby: 'io.rabby',
  okx: 'com.okex.wallet',
  bitget: 'com.bitget.web3',
  trust: 'com.trustwallet.app',
  coinbase: 'com.coinbase.wallet',
  rainbow: 'me.rainbow',
} as const;

type NamedId = keyof typeof NAMED_RDNS;

/**
 * Splits the announcements between the named wallets (an exact id first, else a longer
 * one that starts with it) and the rest, which get entries of their own.
 */
function sortAnnounced(announced: AnnouncedWallet[]): { named: Map<NamedId, AnnouncedWallet>; others: AnnouncedWallet[] } {
  const left = [...announced];
  const named = new Map<NamedId, AnnouncedWallet>();
  const take = (match: (rdns: string) => boolean): AnnouncedWallet | undefined => {
    const index = left.findIndex((wallet) => match(wallet.info.rdns));
    return index === -1 ? undefined : left.splice(index, 1)[0];
  };
  const ids = Object.keys(NAMED_RDNS) as NamedId[];
  for (const id of ids) {
    const found = take((rdns) => rdns === NAMED_RDNS[id]);
    if (found) named.set(id, found);
  }
  for (const id of ids) {
    if (named.has(id)) continue;
    const found = take((rdns) => rdns.startsWith(`${NAMED_RDNS[id]}.`));
    if (found) named.set(id, found);
  }
  return { named, others: left };
}

/**
 * The wallet connecting straight to the provider it announced: installed, and with none
 * of its WalletConnect routes (QR code, phone or desktop app), since it is right here.
 */
export function fromAnnouncement(wallet: Wallet, { provider }: AnnouncedWallet): Wallet {
  const { qrCode: _qrCode, mobile: _mobile, desktop: _desktop, ...rest } = wallet;
  return { ...rest, installed: true, createConnector: injectedConnector(wallet, provider) };
}

/**
 * RainbowKit asks every new connection for a network (the wallet's own when the site
 * supports it, else the site's first), and a wallet on any other network is asked to
 * switch, or to add PopDEX, before it can connect; declining that fails the connection.
 * Signing a message needs no network, so the connector is called without one.
 *
 * Signing asks too: wagmi fetches the provider for the connection's network, and the
 * WalletConnect connector answers that by switching the session to it, which fails for
 * any network but PopDEX (the only one the config holds) before the wallet sees the
 * message. A wallet app approves the session on its own networks, so most sessions are
 * on another one. The provider is fetched without a network as well; injected wallets
 * ignore it either way.
 */
function withoutChainSwitch(wallet: Wallet): Wallet {
  const createWalletConnector = wallet.createConnector;
  return {
    ...wallet,
    createConnector: (walletDetails) => {
      const create = createWalletConnector(walletDetails);
      return (config) => {
        const connector = create(config);
        const { connect, getProvider } = connector;
        // `this` is the connector wagmi calls them on, as the originals expect.
        const connectAnywhere = function (this: unknown, parameters?: { chainId?: number }) {
          const { chainId: _chainId, ...rest } = parameters ?? {};
          return connect.call(this as typeof connector, rest);
        } as typeof connect;
        const getProviderAnywhere = function (this: unknown, parameters?: { chainId?: number }) {
          const { chainId: _chainId, ...rest } = parameters ?? {};
          return getProvider.call(this as typeof connector, rest);
        } as typeof getProvider;
        return { ...connector, connect: connectAnywhere, getProvider: getProviderAnywhere };
      };
    },
  };
}

/** What the wallets built so far found, for the browser's own entry (browserWallet). */
interface Seen {
  /** A named wallet found itself by RainbowKit's own checks (window.ethereum's flags, or its own namespace). */
  namedInstalled: boolean;
  /** Every provider already listed under its own name, from its announcement. */
  listed: Set<unknown>;
}

function named(create: CreateWallet, projectId: string | undefined, seen: Seen, announced?: AnnouncedWallet): CreateWallet {
  return (parameters) => {
    if (announced) {
      seen.listed.add(announced.provider);
      // Built only for its name, icon and download links; its connector is replaced.
      return withoutChainSwitch(fromAnnouncement(create({ ...parameters, projectId: projectId ?? UNUSED_PROJECT_ID }), announced));
    }
    let wallet: Wallet;
    if (projectId) {
      wallet = create({ ...parameters, projectId });
    } else {
      try {
        // RainbowKit refuses to build a wallet that would connect through WalletConnect
        // without a project id (getWalletConnectConnector throws), so building it with
        // none is the test of whether it works without one.
        wallet = create({ ...parameters, projectId: '' });
      } catch {
        wallet = notInstalled(create({ ...parameters, projectId: UNUSED_PROJECT_ID }));
      }
    }
    if (wallet.installed === true) seen.namedInstalled = true;
    return withoutChainSwitch(wallet);
  };
}

/**
 * Coinbase Wallet through its extension or in-app browser only (see the module comment):
 * its announcement when it made one, else the SDK, which uses them when they are there.
 */
function coinbase(seen: Seen, announced?: AnnouncedWallet): CreateWallet {
  return (parameters) => {
    // Never the smart wallet, whose sign-in is a passkey.
    coinbaseWallet.preference = 'eoaOnly';
    const wallet = coinbaseWallet(parameters);
    if (announced) {
      seen.listed.add(announced.provider);
      return withoutChainSwitch(fromAnnouncement(wallet, announced));
    }
    if (!coinbaseInBrowser()) return withoutChainSwitch(notInstalled(wallet));
    seen.namedInstalled = true;
    return withoutChainSwitch({ ...wallet, installed: true });
  };
}

/** A wallet the list does not name, under the name and icon it announced. */
function otherAnnounced(announced: AnnouncedWallet, seen: Seen): CreateWallet {
  return () => {
    seen.listed.add(announced.provider);
    const { name, rdns, icon } = announced.info;
    const wallet = { id: rdns, name };
    return withoutChainSwitch({
      ...wallet,
      rdns,
      // EIP-6963 icons are data: URIs; anything else would be blocked by the CSP.
      iconUrl: icon.startsWith('data:image/') ? icon : injectedWallet().iconUrl,
      iconBackground: 'transparent',
      installed: true,
      createConnector: injectedConnector(wallet, announced.provider),
    });
  };
}

/**
 * The browser's own wallet (window.ethereum), whatever it is, for a wallet that does not
 * announce itself. Hidden when there is none, or when it is already listed: under its
 * own name from its announcement, or, when nothing announced, found by a named wallet's
 * own checks. RainbowKit asks hidden() once every wallet is built.
 */
function browserWallet(seen: Seen, anyAnnounced: boolean): CreateWallet {
  return () => {
    const wallet = injectedWallet();
    return withoutChainSwitch({
      ...wallet,
      hidden: () => {
        const provider = injectedProvider();
        if (provider === undefined || seen.listed.has(provider)) return true;
        return !anyAnnounced && seen.namedInstalled;
      },
    });
  };
}

/** RainbowKit's QR code for any WalletConnect wallet, on a computer only (WALLET_CONNECT_QR_ID). */
function walletConnectQr(projectId: string): CreateWallet {
  return (parameters) => {
    const wallet = walletConnectWallet({ projectId, options: parameters.options });
    return withoutChainSwitch({
      ...wallet,
      id: WALLET_CONNECT_QR_ID,
      downloadUrls: { qrCode: FIND_WALLET_URL },
      // On a phone there is no QR code to scan; each named wallet opens its own app instead.
      hidden: () => isPhone(),
    });
  };
}

/**
 * The dialog's wallet groups, for connectorsForWallets. `announced` is what
 * announcedWallets() found in this browser.
 */
export function walletGroups({
  projectId,
  announced = [],
}: {
  projectId?: string | null;
  announced?: AnnouncedWallet[];
}): WalletList {
  const id = projectId || undefined;
  const seen: Seen = { namedInstalled: false, listed: new Set() };
  const found = sortAnnounced(announced);
  return [
    {
      groupName: GROUP_NAMES.popular,
      wallets: [
        named(metaMaskWallet, id, seen, found.named.get('metaMask')),
        named(rabbyWallet, id, seen, found.named.get('rabby')),
        named(okxWallet, id, seen, found.named.get('okx')),
        named(bitgetWallet, id, seen, found.named.get('bitget')),
        named(trustWallet, id, seen, found.named.get('trust')),
        ...found.others.map((wallet) => otherAnnounced(wallet, seen)),
        browserWallet(seen, announced.length > 0),
      ],
    },
    {
      groupName: GROUP_NAMES.more,
      wallets: [
        coinbase(seen, found.named.get('coinbase')),
        named(rainbowWallet, id, seen, found.named.get('rainbow')),
        ...(id ? [walletConnectQr(id)] : []),
      ],
    },
  ];
}
