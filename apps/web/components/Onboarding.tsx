'use client';

import { type CSSProperties, type ReactNode, useCallback, useEffect, useRef, useState } from 'react';

import { ApiError, api, type Me, type SiteConfig, type Step, type VenueStatus } from '@/lib/api';
import { confirmUntil, declined, provider, sendSetupCall, signIn } from '@/lib/wallet';

import { Commands } from './Commands';
import { Faq } from './Faq';
import PinsHero from './hero/PinsHero';
import { Speed } from './Speed';
import { Template } from './Template';
import { Avatar, Button, Check, Code, Eyebrow, LinkButton, Pill, SectionTitle } from './ui';

/** Replies people post under market-moving posts, sliding by under the hero. */
function Marquee({ bot }: { bot: string }) {
  const lines = ['l10b50', 'long btc 50$ 10x', 'se30', 's5na250', 'cb', 'lsui1k', 'long gold 40$ 3x', 'l20e60', 'close eth'];
  const row = (copy: boolean) =>
    lines.map((l) => (
      <span
        key={`${l}-${copy}`}
        aria-hidden={copy || undefined}
        className="inline-flex shrink-0 items-center gap-2 rounded-full border border-line bg-surface px-4 py-2 font-mono text-[14px] text-bone"
      >
        <span className="text-[#1d9bf0]">@{bot}</span> {l}
      </span>
    ));
  return (
    <div className="rh-marquee overflow-hidden" aria-label="Example replies">
      <div className="rh-marquee__track flex w-max gap-3">
        {row(false)}
        {row(true)}
      </div>
    </div>
  );
}

type StepState = 'done' | 'current' | 'locked';
type Notice = { text: string; kind: 'info' | 'error' | 'good' } | null;

/** What X's redirect back to the page reports in `?x=`. */
const X_OUTCOMES: Record<string, Notice> = {
  linked: { text: 'Your X account is connected.', kind: 'good' },
  denied: { text: 'X connection cancelled. Nothing was shared.', kind: 'info' },
  not_allowed: { text: 'This X account is not on the list of accounts that may use PINS yet.', kind: 'error' },
  failed: { text: 'The X connection did not go through. Try again.', kind: 'error' },
};

/** An agent this close to expiring is offered a renewal (the server's rule too). */
const RENEW_BEFORE_MS = 7 * 86_400_000;

function percent(rate: string): string {
  return `${Number.parseFloat((Number.parseFloat(rate) * 100).toFixed(4))}%`;
}

function short(addr: string): string {
  return `${addr.slice(0, 6)}...${addr.slice(-4)}`;
}

const renewSoon = (status: VenueStatus | null | undefined) =>
  status?.agent?.status === 'active' && status.agent.expires_at_ms - Date.now() < RENEW_BEFORE_MS;

function agentLine(status: VenueStatus | null | undefined): ReactNode {
  const a = status?.agent;
  if (!a) return null;
  return (
    <p className="text-[13px] text-muted">
      Access key {a.address.slice(0, 10)}... is {a.status}
      {a.status === 'active' ? `, valid until ${new Date(a.expires_at_ms).toLocaleDateString()}` : ''}.
    </p>
  );
}

// -- layout pieces -----------------------------------------------------------------------------

function SetupStep({
  n,
  title,
  state,
  summary,
  action,
  expanded,
  children,
}: {
  n: number;
  title: string;
  state: StepState;
  summary?: ReactNode;
  action?: ReactNode;
  /** Shows a done step's content too (to manage it). */
  expanded?: boolean;
  children?: ReactNode;
}) {
  const ring = state === 'current' ? 'border-brand/60 bg-surface-2 shadow-glow' : 'border-line bg-surface';
  return (
    <li className={`rounded-2xl border p-4 transition sm:p-5 ${ring} ${state === 'locked' ? 'opacity-50' : ''}`} aria-current={state === 'current' ? 'step' : undefined}>
      <div className="flex items-center gap-3">
        {state === 'done' ? (
          <Check done />
        ) : (
          <span className={`grid size-6 shrink-0 place-items-center rounded-full text-[12px] font-bold ${state === 'current' ? 'bg-brand text-white' : 'border border-line text-muted'}`}>{n || '↗'}</span>
        )}
        <div className="min-w-0 flex-1">
          <h3 className="font-bold text-fg">{title}</h3>
          {state === 'done' && summary && <div className="truncate text-[13px] text-muted">{summary}</div>}
          {state === 'locked' && <p className="text-[13px] text-muted">Finish the step above first.</p>}
        </div>
        {action}
      </div>
      {(state === 'current' || (state === 'done' && expanded)) && children && <div className="mt-4 space-y-4 sm:pl-9">{children}</div>}
    </li>
  );
}

function Task({ done, title, children }: { done: boolean; title: string; children?: ReactNode }) {
  return (
    <div className="flex gap-3">
      <Check done={done} />
      <div className="min-w-0 flex-1 space-y-2.5">
        <p className={done ? 'text-muted line-through decoration-line' : 'font-semibold text-fg'}>{title}</p>
        {!done && children}
      </div>
    </div>
  );
}

function VenueCard({ name, tag, status, children }: { name: string; tag?: ReactNode; status: VenueStatus | null | undefined; children: ReactNode }) {
  return (
    <section className={`flex flex-col rounded-2xl border p-4 ${status?.ready ? 'border-good/40 bg-good/[0.04]' : 'border-line bg-ink/60'}`}>
      <div className="mb-4 flex flex-wrap items-center gap-2">
        <h4 className="text-[17px] font-extrabold text-white">{name}</h4>
        {tag}
        <span className="ml-auto">{status?.ready ? <Pill tone="good">Ready</Pill> : <Pill>Not set up</Pill>}</span>
      </div>
      <div className="flex flex-1 flex-col gap-4">{children}</div>
    </section>
  );
}

function NoticeBar({ notice, onClose }: { notice: Notice; onClose: () => void }) {
  if (!notice) return null;
  const look = {
    info: 'border-line bg-surface-2 text-fg',
    good: 'border-good/40 bg-good/10 text-fg',
    error: 'border-bad/50 bg-bad/10 text-[#ffd6d6]',
  }[notice.kind];
  return (
    <div role={notice.kind === 'error' ? 'alert' : 'status'} className={`mb-4 flex items-start gap-3 rounded-2xl border px-4 py-3 ${look}`}>
      <p className="flex-1">{notice.text}</p>
      <button type="button" onClick={onClose} className="text-muted hover:text-fg" aria-label="Dismiss">
        ✕
      </button>
    </div>
  );
}

/** After a command PINS could not read: a warning; after the last one allowed: the block, why,
 * and who to message. */
function StrikeNotice({ me, admin, max }: { me: Me | null; admin: string; max: number }) {
  if (!me || me.strikes.length === 0) return null;
  const blocked = me.blocked_ms !== null;
  const left = Math.max(max - me.strikes.length, 0);
  return (
    <div role={blocked ? 'alert' : 'status'} className={`mb-4 rounded-2xl border px-4 py-4 ${blocked ? 'border-bad/50 bg-bad/10' : 'border-line bg-surface-2'}`}>
      <p className="font-bold text-white">
        {blocked ? 'Your account is blocked.' : `PINS could not read a command of yours. ${left === 1 ? 'One more' : `${left} more`} and your account is blocked.`}
      </p>
      <p className="mt-1 text-[14px] text-muted">
        {blocked ? `PINS no longer reads your posts, after ${me.strikes.length} commands it could not read:` : 'It was not traded and got no reply:'}
      </p>
      <ul className="mt-3 space-y-2">
        {me.strikes.map((st) => (
          <li key={`${st.at_ms}-${st.text}`} className="rounded-xl border border-line bg-ink/60 px-3 py-2 text-[13px]">
            <span className="break-all font-mono text-bone">{st.text}</span>
            <span className="block text-muted">
              {st.reason} · {new Date(st.at_ms).toLocaleString()}
            </span>
          </li>
        ))}
      </ul>
      {blocked && (
        <p className="mt-3 text-[14px] text-fg">
          To be unblocked, send a direct message to{' '}
          <a href={`https://x.com/${admin}`} target="_blank" rel="noopener noreferrer" className="font-semibold text-[#1d9bf0] hover:underline">
            @{admin}
          </a>{' '}
          on X.
        </p>
      )}
    </div>
  );
}

// -- the page ----------------------------------------------------------------------------------

export function Onboarding() {
  const [cfg, setCfg] = useState<SiteConfig | null>(null);
  const [me, setMe] = useState<Me | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [notice, setNotice] = useState<Notice>(null);
  const [active, setActive] = useState<string | null>(null);
  const [hasWallet, setHasWallet] = useState(true);
  const [manage, setManage] = useState(false);
  const meRef = useRef<Me | null>(null);
  meRef.current = me;

  const run = useCallback(async (key: string, fn: () => Promise<void>) => {
    setActive(key);
    try {
      await fn();
    } catch (e) {
      if (declined(e)) setNotice({ text: 'Cancelled in your wallet.', kind: 'info' });
      else setNotice({ text: e instanceof Error ? e.message : 'Something went wrong.', kind: 'error' });
    } finally {
      setActive(null);
    }
  }, []);

  useEffect(() => {
    setHasWallet(Boolean(provider()));
    // back from X's consent page: show the outcome once, then tidy the address bar
    const outcome = new URLSearchParams(window.location.search).get('x');
    if (outcome) {
      setNotice(X_OUTCOMES[outcome] ?? X_OUTCOMES.failed ?? null);
      window.history.replaceState(null, '', `${window.location.pathname}#setup`);
    }
    run('load', async () => {
      try {
        setCfg(await api<SiteConfig>('/config'));
        try {
          setMe(await api<Me>('/me'));
        } catch (e) {
          if (!(e instanceof ApiError && e.status === 401)) throw e;
        }
      } finally {
        setLoaded(true);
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
        api('/auth/sign-out', {}).finally(() => setMe(null));
      }
    };
    eth.on('accountsChanged', onAccounts);
    return () => eth.removeListener?.('accountsChanged', onAccounts);
  }, []);

  const eth = provider();
  const busy = active !== null;
  const signed = Boolean(me?.wallet);
  const linked = Boolean(me?.x);
  const ready = Boolean(me?.ready);
  // PopDEX is the only venue: nothing here depends on the config to say so, so nothing else
  // can show while it loads
  const pd = me?.popdex;
  const pdAgentOk = pd?.agent?.status === 'active';
  const pdFeeOk = Boolean(pd && (!pd.fee || pd.fee.authorized));
  const bot = cfg?.bot ?? 'pinsbot';
  const min = cfg?.min_trade_usd ?? 15;
  // before the config arrives, the usual 0.1%, so the hero's text (and the demo under it) never reflows
  const feeRate = cfg ? (cfg.fee?.rate ?? null) : '0.001';
  const say = (label: string) => (p: string) => setNotice({ text: `${label}: ${p}...`, kind: 'info' });
  const firstTrade = `@${bot} l10b${min * 2}`;
  const networks = cfg?.network;
  const stepsDone = [signed, linked, ready].filter(Boolean).length;

  const connect = () =>
    run('connect', async () => {
      if (!eth) {
        setHasWallet(false);
        document.getElementById('setup')?.scrollIntoView();
        return;
      }
      setMe(await signIn(eth));
      setNotice(null);
    });

  const signOut = () =>
    run('signout', async () => {
      await api('/auth/sign-out', {});
      setMe(null);
      setNotice(null);
    });

  // -- PopDEX: EIP-712 UserAction transactions this page sends to PopDEX's RPC ----------------

  const pdSetup = async (step: Step | null, label: string) => {
    if (!step || !eth || !me) return;
    await sendSetupCall(eth, cfg?.rpc ?? '', me.wallet, step.call, say(label));
  };

  const pdApprove = () =>
    run('pd-agent', async () => {
      const { step } = await api<{ step: Step | null }>('/agent/prepare', {});
      await pdSetup(step, step?.kind === 'renew_agent' ? 'Renewing PopDEX access' : 'PopDEX access');
      const { me: next, ok } = await confirmUntil((m) => m.popdex.agent?.status === 'active');
      setMe(next);
      setNotice(ok ? null : { text: 'PopDEX does not show the access yet. If your PopDEX account has no deposit, deposit first, then try again.', kind: 'error' });
    });

  const pdAuthorize = () =>
    run('pd-fee', async () => {
      const { step } = await api<{ step: Step | null }>('/fee/prepare', {});
      await pdSetup(step, 'PopDEX fee');
      const { me: next, ok } = await confirmUntil((m) => !m.popdex.fee || m.popdex.fee.authorized);
      setMe(next);
      setNotice(ok ? { text: 'PopDEX is ready. Post a trade on X.', kind: 'good' } : { text: 'PopDEX does not show the fee authorization yet. Try again in a minute.', kind: 'error' });
    });

  const pdLeave = () =>
    run('pd-leave', async () => {
      if (!window.confirm("Remove PINS's PopDEX trading access and fee authorization?")) return;
      const { calls } = await api<{ calls: Step[] }>('/leave/prepare', {});
      for (const c of calls) await pdSetup(c, c.kind === 'revoke_agent' ? 'Removing PopDEX access' : 'Removing the PopDEX fee');
      setMe((await confirmUntil((m) => m.popdex.agent?.status !== 'active')).me);
      setNotice({ text: "PINS's PopDEX access is removed.", kind: 'info' });
    });

  const stepState = (done: boolean, open: boolean): StepState => (done ? 'done' : open ? 'current' : 'locked');

  const heroCta = !signed ? (
    <Button size="lg" onClick={connect} loading={active === 'connect'} disabled={busy}>
      Get started
    </Button>
  ) : ready ? (
    <a
      href={`https://x.com/intent/post?text=${encodeURIComponent(firstTrade)}`}
      target="_blank"
      rel="noopener noreferrer"
      className="inline-flex h-12 items-center justify-center rounded-full bg-brand px-6 text-base font-bold text-white shadow-glow transition hover:bg-brand-bright"
    >
      Post a trade on X
    </a>
  ) : (
    <a href="#setup" className="inline-flex h-12 items-center justify-center rounded-full bg-brand px-6 text-base font-bold text-white shadow-glow transition hover:bg-brand-bright">
      Continue setup
    </a>
  );

  return (
    <>
      <header className="sticky top-0 z-30 border-b border-line/70 bg-ink/70 backdrop-blur-xl">
        <div className="mx-auto flex h-16 max-w-6xl items-center justify-between gap-3 px-5">
          <a href="#top" className="flex items-center gap-2.5">
            <Avatar size={32} />
            <span className="text-[17px] font-extrabold tracking-tight text-white">PINS</span>
          </a>
          <nav className="hidden items-center gap-6 text-[14px] font-semibold text-muted md:flex" aria-label="Sections">
            <a href="#template" className="hover:text-fg">
              Template
            </a>
            <a href="#why" className="hover:text-fg">
              Why reply
            </a>
            <a href="#setup" className="hover:text-fg">
              Set up
            </a>
            <a href="#commands" className="hover:text-fg">
              Commands
            </a>
            <a href="#faq" className="hover:text-fg">
              FAQ
            </a>
          </nav>
          <div className="flex items-center gap-2">
            {cfg && (
              <span className="hidden rounded-full border border-line px-2.5 py-1 text-xs text-muted sm:inline">{cfg.exec === 'paper' ? `${networks}, paper` : networks}</span>
            )}
            {signed && me ? (
              <>
                <span className="rounded-full border border-line bg-surface px-3 py-1 font-mono text-xs text-fg">{short(me.wallet)}</span>
                <Button variant="outline" size="sm" onClick={signOut} loading={active === 'signout'} disabled={busy}>
                  Sign out
                </Button>
              </>
            ) : (
              <Button size="sm" onClick={connect} loading={active === 'connect'} disabled={busy || !loaded}>
                Connect wallet
              </Button>
            )}
          </div>
        </div>
      </header>

      <main id="top" className="mx-auto max-w-6xl px-5">
        {/* -- hero ---------------------------------------------------------------------- */}
        <section className="relative pb-16 pt-16 text-center sm:pt-24">
          <div className="pointer-events-none absolute inset-x-0 top-0 -z-10 flex h-[520px] justify-center" aria-hidden>
            <div className="rh-glow h-full w-[820px] max-w-full rounded-full bg-[radial-gradient(closest-side,rgba(255,26,31,0.28),transparent)] blur-2xl" />
          </div>
          <div className="rh-rise mx-auto flex w-fit" style={{ '--d': 0 } as CSSProperties}>
            <Eyebrow>Traders bot on X</Eyebrow>
          </div>
          <h1 className="rh-rise mx-auto max-w-4xl text-[56px] font-extrabold leading-[0.98] tracking-[-0.035em] text-white sm:text-[88px]" style={{ '--d': 1 } as CSSProperties}>
            Trade the <span className="bg-gradient-to-r from-brand-bright to-[#ff6a5c] bg-clip-text text-transparent">tweet.</span>
          </h1>
          <p className="rh-rise mx-auto mt-6 max-w-2xl text-[17px] leading-relaxed text-muted sm:text-[19px]" style={{ '--d': 2 } as CSSProperties}>
            When a big account posts and the market moves, reply right under it with{' '}
            <span className="whitespace-nowrap font-mono text-[0.9em] text-bone">
              <span className="text-[#1d9bf0]">@{bot}</span> l10b50
            </span>
            . PINS places it on your own PopDEX account. No app, no site, no seconds lost.
          </p>
          <div className="rh-rise mt-9 flex flex-wrap justify-center gap-3" style={{ '--d': 3 } as CSSProperties}>
            {heroCta}
            <LinkButton href={`https://x.com/${bot}`} size="lg">
              Follow @{bot}
            </LinkButton>
          </div>
          <ul className="rh-rise mt-7 flex flex-wrap justify-center gap-x-6 gap-y-2.5 text-[14px] text-muted" style={{ '--d': 4 } as CSSProperties}>
            <li className="flex items-center gap-2 whitespace-nowrap">
              <Check done /> Your account, your funds
            </li>
            <li className="flex items-center gap-2 whitespace-nowrap">
              <Check done /> Trades, never withdraws
            </li>
            <li className="flex items-center gap-2 whitespace-nowrap">
              <Check done /> {feeRate ? `${percent(feeRate)} per fill, nothing else` : 'No subscription'}
            </li>
          </ul>
          <div className="rh-fade mx-auto mt-12 max-w-[960px] text-left" style={{ '--d': 5, '--rh-ground': 'transparent' } as CSSProperties}>
            <PinsHero bot={bot} />
          </div>
        </section>

        <div className="-mx-5 pb-20">
          <Marquee bot={bot} />
        </div>

        <div className="pb-24">
          <Template bot={bot} min={min} />
        </div>

        <div className="pb-24">
          <Speed bot={bot} />
        </div>

        {/* -- how it works -------------------------------------------------------------- */}
        <section id="how" className="scroll-mt-24 pb-20">
          <SectionTitle eyebrow="How it works" title="Set up once. Trade from your timeline." />
          <ol className="grid gap-4 sm:grid-cols-3">
            {[
              { t: 'Connect', d: 'Sign in with your wallet and connect X on its own page. PINS only learns which account is yours.' },
              { t: 'Approve', d: `Two signatures on PopDEX: a trading key for your account only${feeRate ? `, and the ${percent(feeRate)} fee` : ''}. Nothing can be withdrawn.` },
              { t: 'Post', d: `Write @${bot} l10b${min * 2}. PINS places it on your account and replies with the fill.` },
            ].map((s, i) => (
              <li key={s.t} className="rounded-2xl border border-line bg-surface p-5">
                <span className="mb-4 grid size-9 place-items-center rounded-full bg-brand/15 font-extrabold text-brand-bright">{i + 1}</span>
                <h3 className="mb-1.5 text-[17px] font-bold text-white">{s.t}</h3>
                <p className="text-[14px] text-muted">{s.d}</p>
              </li>
            ))}
          </ol>
        </section>

        {/* -- setup --------------------------------------------------------------------- */}
        <section id="setup" className="scroll-mt-24 pb-20">
          <div className="mb-6 flex flex-wrap items-end justify-between gap-4">
            <SectionTitle eyebrow="Set up" title={ready ? 'You are ready to trade.' : 'Get set up in a few minutes.'} />
            <div className="mb-8 w-full max-w-xs">
              <div className="mb-1.5 flex justify-between text-[13px] text-muted">
                <span>Setup</span>
                <span>{stepsDone === 3 ? 'Done' : `${stepsDone} of 3 steps`}</span>
              </div>
              <div className="h-1.5 overflow-hidden rounded-full bg-surface-3" role="progressbar" aria-valuemin={0} aria-valuemax={3} aria-valuenow={stepsDone}>
                <div className="h-full rounded-full bg-brand transition-all duration-500" style={{ width: `${(stepsDone / 3) * 100}%` }} />
              </div>
            </div>
          </div>

          <NoticeBar notice={notice} onClose={() => setNotice(null)} />
          <StrikeNotice me={me} admin={cfg?.admin ?? 'pinsiderorg'} max={cfg?.strikes_to_block ?? 2} />

          <ol className="grid gap-3">
            <SetupStep n={1} title="Sign in with your wallet" state={stepState(signed, loaded)} summary={me && <span className="font-mono">{short(me.wallet)}</span>}>
              <p className="text-muted">Your wallet signs a sign-in message. It costs nothing and sends no transaction.</p>
              <Button onClick={connect} loading={active === 'connect'} disabled={busy}>
                Connect wallet
              </Button>
              {!hasWallet && (
                <p className="text-[13px] text-muted">
                  No wallet found in this browser. Install{' '}
                  <a className="text-fg underline decoration-line underline-offset-4 hover:decoration-fg" href="https://rabby.io" target="_blank" rel="noopener noreferrer">
                    Rabby
                  </a>{' '}
                  or{' '}
                  <a className="text-fg underline decoration-line underline-offset-4 hover:decoration-fg" href="https://metamask.io" target="_blank" rel="noopener noreferrer">
                    MetaMask
                  </a>
                  , then reload this page.
                </p>
              )}
            </SetupStep>

            <SetupStep
              n={2}
              title="Connect your X account"
              state={stepState(linked, signed)}
              summary={me?.x && `@${me.x.handle}`}
              action={
                linked && (
                  <Button variant="outline" size="sm" disabled={busy} loading={active === 'unlink'} onClick={() => run('unlink', async () => setMe(await api<Me>('/link/remove', {})))}>
                    Unlink
                  </Button>
                )
              }
            >
              <p className="text-muted">X shows its own page to confirm the account. PINS reads only its name; it cannot post, follow or read your messages, and keeps no access afterwards.</p>
              <Button
                variant="light"
                loading={active === 'xconnect'}
                disabled={busy}
                onClick={() =>
                  run('xconnect', async () => {
                    const { url } = await api<{ url: string }>('/x/connect', {});
                    window.location.assign(url);
                  })
                }
              >
                Connect X
              </Button>
            </SetupStep>

            <SetupStep
              n={3}
              title="Give PINS trading access"
              state={stepState(ready, linked)}
              summary={ready ? `PopDEX ready${renewSoon(pd) ? ', renewal due' : ''}` : undefined}
              expanded={manage || renewSoon(pd)}
              action={
                ready && (
                  <Button variant="outline" size="sm" onClick={() => setManage((m) => !m)}>
                    {manage ? 'Done' : 'Manage'}
                  </Button>
                )
              }
            >
              <p className="text-muted">
                Two wallet signatures. The access places and cancels orders and sets leverage on your PopDEX account only. It cannot withdraw or move funds, and it
                expires in {cfg?.agent_days ?? 30} days.
              </p>
              <VenueCard name="PopDEX" status={pd}>
                <Task done={pdAgentOk && !renewSoon(pd)} title={renewSoon(pd) ? 'Renew trading access' : 'Approve trading access'}>
                  <p className="text-[13px] text-muted">A PopDEX agent for your account only. Your PopDEX account needs a deposit first.</p>
                  <Button size="sm" onClick={pdApprove} loading={active === 'pd-agent'} disabled={busy || !eth}>
                    {renewSoon(pd) ? 'Renew in wallet' : 'Approve in wallet'}
                  </Button>
                </Task>
                {cfg?.fee && (
                  <Task done={pdAgentOk && pdFeeOk} title="Authorize the PINS fee">
                    {pdAgentOk ? (
                      <>
                        <p className="text-[13px] text-muted">
                          {percent(cfg.fee.rate)} of each trade&apos;s size, futures only (spot is 0): ${(Number.parseFloat(cfg.fee.rate) * min).toFixed(3)} on a ${min} trade.
                        </p>
                        <Button size="sm" onClick={pdAuthorize} loading={active === 'pd-fee'} disabled={busy || !eth}>
                          Authorize in wallet
                        </Button>
                      </>
                    ) : (
                      <p className="text-[13px] text-muted">After the access.</p>
                    )}
                  </Task>
                )}
                <div className="mt-auto space-y-2">
                  {agentLine(pd)}
                  {(pd?.agent || pd?.fee?.authorized) && (
                    <button type="button" onClick={pdLeave} disabled={busy || !eth} className="text-[13px] font-semibold text-bad hover:underline disabled:opacity-50">
                      Remove PopDEX access
                    </button>
                  )}
                </div>
              </VenueCard>
            </SetupStep>

            <SetupStep n={0} title="Post your first trade" state={ready ? 'current' : 'locked'}>
              <p className="text-muted">
                Mention the bot from <span className="font-semibold text-fg">@{me?.x?.handle ?? 'your account'}</span>, under any post or on its own.
              </p>
              <div className="flex flex-wrap items-center gap-3">
                <a
                  href={`https://x.com/intent/post?text=${encodeURIComponent(firstTrade)}`}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex h-10 items-center rounded-full bg-brand px-5 font-bold text-white shadow-glow transition hover:bg-brand-bright"
                >
                  Post on X
                </a>
                <Code>{firstTrade}</Code>
              </div>
            </SetupStep>
          </ol>
        </section>

        <div className="pb-20">
          <Commands bot={bot} min={min} codes={cfg?.codes ?? null} />
        </div>

        <div className="pb-24">
          <Faq fee={feeRate ? percent(feeRate) : null} min={min} />
        </div>
      </main>

      <footer className="border-t border-line">
        <div className="mx-auto flex max-w-6xl flex-col gap-6 px-5 py-10 sm:flex-row sm:items-center sm:justify-between">
          <div className="flex items-center gap-3">
            <Avatar size={36} />
            <div>
              <p className="text-[12px] font-semibold uppercase tracking-brand text-fg">PINS</p>
              <p className="text-[13px] text-muted">Trade the tweet on PopDEX. Official X API only; access keys stored encrypted, for your own account only.</p>
            </div>
          </div>
          <nav className="flex gap-5 text-[14px] font-semibold text-muted" aria-label="Footer">
            <a href={`https://x.com/${bot}`} target="_blank" rel="noopener noreferrer" className="hover:text-fg">
              @{bot} on X
            </a>
            <a href="#commands" className="hover:text-fg">
              Commands
            </a>
            <a href="#faq" className="hover:text-fg">
              FAQ
            </a>
          </nav>
        </div>
      </footer>
    </>
  );
}
