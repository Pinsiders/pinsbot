/*
 * Vendored from PopDEX-Campaign/apps/creator-web/lib/client/wallet/copy.ts (2026-11-25). See docs/DESIGN.md.
 */
import { shortAddress } from '@/lib/format';

/**
 * Every word step 1 and the connect dialog add of their own, kept here so the copy rules
 * can be checked on each line (copy.test.ts). The admin panel's sign-in uses them too, with
 * its own few in lib/client/admin-copy.ts. RainbowKit's own English strings are
 * reworded at build time (rainbowkit-en.mjs) and checked by the build
 * (checkRainbowKitLocale in scripts/check-bundle.mjs).
 */

export const APP_NAME = 'Pinsider';

/** Under the dialog's wallet list (appInfo.disclaimer). */
export const MODAL_DISCLAIMER = 'Signing in is a message, not a transaction.';

/** The dialog's "Learn more": a plain explanation of wallets, by no wallet maker. */
export const LEARN_MORE_URL = 'https://ethereum.org/wallets/';

/**
 * Where WalletConnect's "Get" leads: WalletConnect is a protocol, not an app to install,
 * so its QR code points at a directory of wallets instead of an empty install page.
 */
export const FIND_WALLET_URL = 'https://ethereum.org/wallets/find-wallet/';

export const WALLET_LABELS = {
  connect: 'Connect wallet',
  connecting: 'Connecting…',
  signIn: 'Sign in',
  signing: 'Waiting for signature…',
  verifying: 'Signing in…',
  retry: 'Try again',
  changeWallet: 'Change wallet',
  signOut: 'Sign out',
  signInWithThis: 'Sign in with this wallet',
  /** On step 1's bar, in place of the address, while the wallet in hand is another account. */
  otherWallet: 'Other wallet',
  connectedCaption: 'Connected wallet',
  signedInCaption: 'Signed in as',
  hint: 'You will be asked to sign a message, not a transaction',
  checkingSession: 'Checking your session',
} as const;

/** The wallet step itself failed (an error inside RainbowKit or a wallet library). */
export const WALLET_STEP_FAILED = 'The wallet step stopped working. Try again, or reload the page.';

/** A wallet connected but not signed in yet. */
export const SIGN_PROMPT = 'Sign the message in your wallet to prove this wallet is yours. Nothing is sent or approved.';

/** The session ended because the wallet that holds it moved to another account. */
export function switchedNotice(wallet: string): string {
  return `Your wallet switched to ${shortAddress(wallet)}, so you were signed out. Sign in with it to continue.`;
}

/** The session ended because the wallet that holds it disconnected. */
export const DISCONNECTED_NOTICE = 'Your wallet disconnected, so you were signed out. Connect it again to continue.';

/** Signed in with one wallet while the wallet in hand is another. */
export function mismatchNotice(connected: string, signedIn: string): string {
  return `Your wallet is on ${shortAddress(connected)}, but you signed in with ${shortAddress(signedIn)}. Switch back to it in your wallet, or sign in with this wallet instead.`;
}

/** Plain words for what a wallet can answer instead of a signature. */
export const WALLET_ERRORS = {
  rejected: 'The request was declined in your wallet. Nothing was signed.',
  pending: 'Your wallet already has a request open. Finish or close it there, then try again.',
  unauthorized: 'Your wallet did not let this site ask for a signature. Unlock it, allow this site, then try again.',
  notConnected: 'Your wallet is no longer connected. Connect it again to sign in.',
  /** A wallet that only signs after a network switch, which signing in never asks for. */
  network: 'Your wallet would not sign on its current network. Disconnect this site in your wallet, connect again, then try again.',
  /** The page's own disconnect (sign out, change wallet) left the wallet connected. */
  stillConnected: 'This page could not disconnect your wallet. Disconnect this site in your wallet, then try again.',
} as const;
