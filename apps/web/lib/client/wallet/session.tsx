'use client';

import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import { getAddress, toHex } from 'viem';
import { createSiweMessage } from 'viem/siwe';
import { useAccount, useDisconnect } from 'wagmi';

import { api, ApiError } from '@/lib/api';

import { walletErrorMessage } from './errors';
import type { Eip1193 } from './popdex-tx';

/**
 * The signed-in wallet. The session is the API's HttpOnly cookie and stands on its own: a
 * user who comes back is signed in from it without a wallet connected. A wallet is needed
 * again only to sign something (sign in, approve agents, bind the referral code).
 */

export type SignPhase = 'idle' | 'signing' | 'verifying';

interface SessionValue {
  /** Lowercase wallet of the session, null when signed out, undefined while checking. */
  me: string | null | undefined;
  /** The connected wallet, lowercase, or null. */
  connected: string | null;
  phase: SignPhase;
  error: string | null;
  signIn: () => Promise<void>;
  signOut: () => Promise<void>;
  provider: () => Promise<Eip1193>;
}

const Ctx = createContext<SessionValue | null>(null);

export function useSession(): SessionValue {
  const v = useContext(Ctx);
  if (!v) throw new Error('useSession outside SessionProvider');
  return v;
}

export function SessionProvider({ children }: { children: ReactNode }): ReactNode {
  const { address, connector, status } = useAccount();
  const { disconnectAsync } = useDisconnect();
  const [me, setMe] = useState<string | null | undefined>(undefined);
  const [phase, setPhase] = useState<SignPhase>('idle');
  const [error, setError] = useState<string | null>(null);
  const connected = status === 'connected' && address ? address.toLowerCase() : null;

  useEffect(() => {
    api<{ wallet: string }>('/me')
      .then((r) => setMe(r.wallet))
      .catch(() => setMe(null));
  }, []);

  const provider = useCallback(async (): Promise<Eip1193> => {
    if (!connector) throw new Error('Connect your wallet first.');
    return (await connector.getProvider()) as Eip1193;
  }, [connector]);

  const signIn = useCallback(async () => {
    if (!address) return;
    setError(null);
    setPhase('signing');
    try {
      const p = await provider();
      const { nonce } = await api<{ nonce: string }>('/auth/nonce');
      const chainId = Number.parseInt((await p.request({ method: 'eth_chainId' })) as string, 16) || 1;
      const message = createSiweMessage({
        domain: window.location.host,
        address: getAddress(address),
        statement: 'Sign in to Pinsider Pinmaker. This is a message, not a transaction.',
        uri: window.location.origin,
        version: '1',
        chainId,
        nonce,
        issuedAt: new Date(),
      });
      const signature = (await p.request({ method: 'personal_sign', params: [toHex(message), address] })) as string;
      setPhase('verifying');
      const r = await api<{ wallet: string }>('/auth/verify', { method: 'POST', body: { message, signature } });
      setMe(r.wallet);
    } catch (e) {
      setError(walletErrorMessage(e) ?? (e instanceof ApiError ? e.message : 'Signing in did not work. Try again.'));
    } finally {
      setPhase('idle');
    }
  }, [address, provider]);

  const signOut = useCallback(async () => {
    await api('/auth/logout', { method: 'POST' }).catch(() => undefined);
    setMe(null);
    if (status === 'connected') await disconnectAsync().catch(() => undefined);
  }, [disconnectAsync, status]);

  const value = useMemo(() => ({ me, connected, phase, error, signIn, signOut, provider }), [me, connected, phase, error, signIn, signOut, provider]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}
