'use client';

import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';

import { ApiError, api, type Me, type SiteConfig, type Step } from '@/lib/api';
import { confirmUntil, declined, provider, sendSetupCall, signIn } from '@/lib/wallet';

type StepState = 'done' | 'current' | 'locked';
type Notice = { text: string; kind: 'info' | 'error' } | null;
type LinkCode = { code: string; text: string; expires_ms: number };

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function percent(rate: string): string {
  return `${Number.parseFloat((Number.parseFloat(rate) * 100).toFixed(4))}%`;
}

function short(addr: string): string {
  return `${addr.slice(0, 6)}...${addr.slice(-4)}`;
}

function Button({ children, onClick, disabled, variant = 'primary', small }: { children: ReactNode; onClick: () => void; disabled?: boolean; variant?: 'primary' | 'ghost' | 'danger'; small?: boolean }) {
  const look = {
    primary: 'bg-accent text-white hover:bg-accent-strong',
    ghost: 'border border-white/10 text-slate-100 hover:bg-white/[0.07]',
    danger: 'border border-bad/40 text-red-200 hover:bg-bad/10',
  }[variant];
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      className={`${small ? 'px-3 py-1.5 text-[13px]' : 'px-4 py-2.5'} inline-flex items-center rounded-[10px] font-semibold transition disabled:cursor-progress disabled:opacity-60 ${look}`}
    >
      {children}
    </button>
  );
}

function Code({ children }: { children: ReactNode }) {
  return <code className="rounded-md border border-white/10 bg-white/[0.07] px-1.5 py-0.5 font-mono text-[13px]">{children}</code>;
}

function Card({ n, title, state, children }: { n: number; title: string; state: StepState; children: ReactNode }) {
  const ring = state === 'current' ? 'border-accent/55 bg-white/[0.07]' : 'border-white/10 bg-white/[0.04]';
  const num =
    state === 'done' ? 'border-good bg-good text-[#06140f]' : state === 'current' ? 'border-accent text-slate-100' : 'border-white/10 text-slate-400';
  return (
    <li className={`rounded-2xl border p-4 backdrop-blur-md sm:p-5 ${ring} ${state === 'locked' ? 'opacity-45' : ''}`}>
      <div className="flex items-center gap-3">
        <span className={`grid size-[26px] shrink-0 place-items-center rounded-full border text-[13px] ${num}`}>{n}</span>
        <h2 className="flex-1 text-base font-semibold">{title}</h2>
        {state === 'done' && <span className="text-xs text-good">Done</span>}
      </div>
      {state !== 'locked' && <div className="mt-3 space-y-3 sm:ml-[38px]">{children}</div>}
    </li>
  );
}

function Muted({ children }: { children: ReactNode }) {
  return <p className="text-[13px] text-slate-400">{children}</p>;
}

export function Onboarding() {
  const [cfg, setCfg] = useState<SiteConfig | null>(null);
  const [me, setMe] = useState<Me | null>(null);
  const [notice, setNotice] = useState<Notice>(null);
  const [busy, setBusy] = useState(false);
  const [code, setCode] = useState<LinkCode | null>(null);
  const [hasWallet, setHasWallet] = useState(true);
  const meRef = useRef<Me | null>(null);
  meRef.current = me;

  const run = useCallback(async (fn: () => Promise<void>) => {
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      if (declined(e)) setNotice({ text: 'Cancelled in your wallet.', kind: 'info' });
      else setNotice({ text: e instanceof Error ? e.message : 'Something went wrong.', kind: 'error' });
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    setHasWallet(Boolean(provider()));
    run(async () => {
      setCfg(await api<SiteConfig>('/config'));
      try {
        setMe(await api<Me>('/me'));
      } catch (e) {
        if (!(e instanceof ApiError && e.status === 401)) throw e;
      }
    });
  }, [run]);

  // signing in with another account in the wallet ends this session
  useEffect(() => {
    const eth = provider();
    if (!eth?.on) return;
    const onAccounts = (...args: unknown[]) => {
      const accounts = (args[0] as string[] | undefined) ?? [];
      const current = meRef.current;
      if (current && accounts[0]?.toLowerCase() !== current.wallet) {
        api('/auth/sign-out', {}).finally(() => {
          setMe(null);
          setCode(null);
        });
      }
    };
    eth.on('accountsChanged', onAccounts);
    return () => eth.removeListener?.('accountsChanged', onAccounts);
  }, []);

  // after a code is shown, wait for the post to arrive
  useEffect(() => {
    if (!code) return;
    let stop = false;
    (async () => {
      while (!stop && Date.now() < code.expires_ms) {
        await sleep(3000);
        if (stop) return;
        try {
          const next = await api<Me>('/me');
          if (next.x_pending || next.x) {
            setMe(next);
            setCode(null);
            return;
          }
        } catch {
          // a missed poll is retried on the next tick
        }
      }
      if (!stop) {
        setCode(null);
        setNotice({ text: 'The code expired. Get a new one.', kind: 'error' });
      }
    })();
    return () => {
      stop = true;
    };
  }, [code]);

  const eth = provider();
  const signed = Boolean(me?.wallet);
  const linked = Boolean(me?.x);
  const agentOk = me?.agent?.status === 'active';
  const feeOk = Boolean(me && (!me.fee || me.fee.authorized));
  const bot = cfg?.bot ?? 'bot';
  const min = cfg?.min_trade_usd ?? 15;
  const rate = cfg?.fee?.rate ?? '0';

  const setup = async (step: Step | null, label: string) => {
    if (!step || !eth || !me) return;
    await sendSetupCall(eth, cfg?.rpc ?? '', me.wallet, step.call, (p) => setNotice({ text: `${label}: ${p}...`, kind: 'info' }));
  };

  const connect = () =>
    run(async () => {
      if (!eth) {
        setHasWallet(false);
        return;
      }
      setMe(await signIn(eth));
      setNotice(null);
    });

  const approve = () =>
    run(async () => {
      const { step } = await api<{ step: Step | null }>('/agent/prepare', {});
      await setup(step, step?.kind === 'renew_agent' ? 'Renewing access' : 'Trading access');
      const { me: next, ok } = await confirmUntil((m) => m.agent?.status === 'active');
      setMe(next);
      setNotice(ok ? null : { text: 'PopDEX does not show the access yet. If your PopDEX account has no deposit, deposit first, then try again.', kind: 'error' });
    });

  const authorize = () =>
    run(async () => {
      const { step } = await api<{ step: Step | null }>('/fee/prepare', {});
      await setup(step, 'Fee authorization');
      const { me: next, ok } = await confirmUntil((m) => !m.fee || m.fee.authorized);
      setMe(next);
      setNotice(ok ? null : { text: 'PopDEX does not show the fee authorization yet. Try again in a minute.', kind: 'error' });
    });

  const leave = () =>
    run(async () => {
      if (!window.confirm("Remove Pinmaker's trading access and fee authorization, and unlink your X account?")) return;
      const { calls } = await api<{ calls: Step[] }>('/leave/prepare', {});
      for (const c of calls) await setup(c, c.kind === 'revoke_agent' ? 'Removing trading access' : 'Removing the fee');
      await confirmUntil((m) => m.agent?.status !== 'active');
      setMe(await api<Me>('/link/remove', {}));
      setNotice({ text: "Pinmaker's access is removed.", kind: 'info' });
    });

  const stepState = (done: boolean, open: boolean): StepState => (done ? 'done' : open ? 'current' : 'locked');

  return (
    <>
      <header className="mx-auto flex max-w-3xl items-center justify-between px-5 pt-5">
        <div className="flex items-center gap-2.5 font-bold tracking-wide">
          <span className="size-[22px] rounded-[7px] bg-gradient-to-br from-accent to-accent-soft shadow-[0_0_18px_rgba(123,114,255,0.5)]" aria-hidden />
          Pinmaker
        </div>
        <div className="flex items-center gap-2">
          {cfg && (
            <span className="rounded-full border border-white/10 bg-white/[0.04] px-2.5 py-1 text-xs text-slate-400">
              {cfg.exec === 'paper' ? `${cfg.network}, paper trading` : cfg.network}
            </span>
          )}
          {signed && me && (
            <>
              <span className="rounded-full border border-white/10 bg-white/[0.04] px-2.5 py-1 font-mono text-xs">{short(me.wallet)}</span>
              <Button
                variant="ghost"
                small
                disabled={busy}
                onClick={() =>
                  run(async () => {
                    await api('/auth/sign-out', {});
                    setMe(null);
                    setCode(null);
                    setNotice(null);
                  })
                }
              >
                Sign out
              </Button>
            </>
          )}
        </div>
      </header>

      <main className="mx-auto max-w-3xl px-5 pb-10 pt-6">
        <section>
          <h1 className="mb-2.5 mt-4 text-[26px] font-bold leading-tight tracking-tight sm:text-3xl">Trade on PopDEX by posting on X</h1>
          <p className="mb-3.5 text-slate-400">
            Link your X account and your PopDEX wallet once. Then post <Code>{`@${bot} long btc ${min}$ 10x`}</Code> and Pinmaker places the order on your own account.
          </p>
          <ul className="mb-6 grid gap-1.5 text-slate-400">
            <li>Your funds stay in your PopDEX account. Pinmaker&apos;s access can trade, never withdraw.</li>
            {cfg?.fee && (
              <li>
                One fee: <strong className="text-slate-100">{percent(rate)}</strong> of each trade&apos;s size, charged by PopDEX at the fill.
              </li>
            )}
            <li>You can remove the access at any time from this page.</li>
          </ul>
        </section>

        {notice && (
          <p role="alert" className={`mb-4 rounded-[10px] border bg-white/[0.07] px-3.5 py-3 ${notice.kind === 'error' ? 'border-bad/45 text-red-200' : 'border-white/10'}`}>
            {notice.text}
          </p>
        )}

        <ol className="grid gap-3">
          <Card n={1} title="Sign in with your wallet" state={stepState(signed, true)}>
            {!signed && (
              <>
                <p>Your wallet signs a sign-in message. It costs nothing and sends no transaction.</p>
                <Button onClick={connect} disabled={busy}>
                  Connect wallet
                </Button>
                {!hasWallet && <Muted>No wallet found in this browser. Install a wallet such as MetaMask or Rabby, then reload this page.</Muted>}
              </>
            )}
          </Card>

          <Card n={2} title="Link your X account" state={stepState(linked, signed)}>
            {linked && me?.x && (
              <div className="flex flex-wrap items-center gap-3">
                <p>
                  Linked to <strong>@{me.x.handle}</strong>.
                </p>
                <Button variant="ghost" small disabled={busy} onClick={() => run(async () => setMe(await api<Me>('/link/remove', {})))}>
                  Unlink
                </Button>
              </div>
            )}
            {!linked && me?.x_pending && (
              <>
                <p>
                  Your code was posted by <strong>@{me.x_pending.handle}</strong>. Is this your account?
                </p>
                <div className="flex flex-wrap gap-2">
                  <Button disabled={busy} onClick={() => run(async () => setMe(await api<Me>('/link/confirm', {})))}>
                    Yes, link it
                  </Button>
                  <Button variant="ghost" disabled={busy} onClick={() => run(async () => setMe(await api<Me>('/link/remove', {})))}>
                    No
                  </Button>
                </div>
              </>
            )}
            {!linked && !me?.x_pending && !code && (
              <>
                <p>Post a one-time code from your X account. The post proves the account is yours; nothing on X is shared with Pinmaker.</p>
                <Button disabled={busy} onClick={() => run(async () => setCode(await api<LinkCode>('/link/code', {})))}>
                  Get my code
                </Button>
              </>
            )}
            {!linked && !me?.x_pending && code && (
              <>
                <p>Post exactly this from your X account:</p>
                <div className="flex flex-wrap items-center gap-2">
                  <code className="rounded-md border border-white/10 bg-white/[0.07] px-2.5 py-2 font-mono text-sm">{code.text}</code>
                  <Button variant="ghost" small onClick={() => navigator.clipboard?.writeText(code.text)}>
                    Copy
                  </Button>
                </div>
                <a
                  className="inline-flex rounded-[10px] bg-accent px-4 py-2.5 font-semibold text-white hover:bg-accent-strong"
                  href={`https://x.com/intent/post?text=${encodeURIComponent(code.text)}`}
                  target="_blank"
                  rel="noopener noreferrer"
                >
                  Post on X
                </a>
                <Muted>Waiting for your post. The code works for 15 minutes.</Muted>
              </>
            )}
          </Card>

          <Card n={3} title="Give Pinmaker trading access" state={stepState(agentOk, linked)}>
            {!agentOk && (
              <>
                <p>
                  Your wallet approves a PopDEX agent for your account only. It can place and cancel orders and set leverage. It cannot withdraw or move your funds. It
                  expires in {cfg?.agent_days ?? 30} days.
                </p>
                <Muted>Your PopDEX account needs a deposit first.</Muted>
                <Button onClick={approve} disabled={busy || !eth}>
                  Approve in wallet
                </Button>
              </>
            )}
            {me?.agent && (
              <Muted>
                Agent {me.agent.address.slice(0, 10)}... is {me.agent.status}
                {me.agent.status === 'active' ? `, valid until ${new Date(me.agent.expires_at_ms).toLocaleDateString()}` : ''}.
              </Muted>
            )}
          </Card>

          {cfg?.fee && (
            <Card n={4} title="Authorize the Pinmaker fee" state={stepState(agentOk && feeOk, agentOk)}>
              {!feeOk && (
                <>
                  <p>
                    PopDEX charges Pinmaker&apos;s fee on each fill: <strong>{percent(rate)}</strong> of the trade&apos;s size, on futures only (spot is set to 0). On a ${min}{' '}
                    trade that is ${(Number.parseFloat(rate) * min).toFixed(3)}.
                  </p>
                  <Button onClick={authorize} disabled={busy || !eth}>
                    Authorize in wallet
                  </Button>
                </>
              )}
            </Card>
          )}

          <Card n={cfg?.fee ? 5 : 4} title="Post your trades on X" state={me?.ready ? 'current' : 'locked'}>
            <ul className="grid gap-2">
              <li>
                <Code>{`@${bot} long btc ${min}$ 10x`}</Code>
              </li>
              <li>
                <Code>{`@${bot} short eth 50$`}</Code>
              </li>
              <li>
                <Code>{`@${bot} close btc`}</Code>
              </li>
            </ul>
            <Muted>
              Smallest trade ${min}, largest ${cfg?.max_trade_usd ?? 100}, leverage up to {cfg?.max_leverage ?? 20}x. Posts that are not trades get no reply.
            </Muted>
            <Button variant="danger" onClick={leave} disabled={busy || !eth}>
              Remove Pinmaker&apos;s access
            </Button>
          </Card>
        </ol>
      </main>

      <footer className="mx-auto max-w-3xl px-5 pb-8 text-[13px] text-slate-400">
        <p>Pinmaker uses only the official X API. Your agent key is stored encrypted and can only trade your own account.</p>
      </footer>
    </>
  );
}
