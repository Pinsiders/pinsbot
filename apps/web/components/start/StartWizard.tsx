'use client';

import { clsx } from 'clsx';
import { Check, RefreshCw } from 'lucide-react';
import { useRouter } from 'next/navigation';
import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';

import { WalletBar } from '@/components/app/WalletBar';
import { XLink } from '@/components/app/XPanel';
import { Segmented } from '@/components/client/Segmented';
import { Button, ButtonLink, Caption, Card, FieldError, Pill } from '@/components/ui';
import { api, ApiError, type Account, type Estimate, type Health, type MarketsResponse, type Mode, type PreparedAgent } from '@/lib/api';
import { walletErrorMessage } from '@/lib/client/wallet/errors';
import { sendSetupCall, type SetupPhase } from '@/lib/client/wallet/popdex-tx';
import { useSession } from '@/lib/client/wallet/session';
import { count, percent, usd, usdWhole } from '@/lib/format';

const PHASE_WORDS: Record<SetupPhase, string> = {
  preparing: 'Preparing',
  signing: 'Waiting for your signature',
  submitting: 'Sending to PopDEX',
  confirming: 'Waiting for PopDEX',
};

const LEVERAGES = [1, 2, 3, 5, 10] as const;
const LOSS_LIMITS = [2, 5, 10] as const;

function StepCard({ n, title, state, children }: { n: number; title: string; state: 'current' | 'done' | 'todo'; children?: ReactNode }): ReactNode {
  return (
    <Card variant={state === 'current' ? 'focus' : undefined} bokeh={state === 'current'}>
      <div className={clsx('relative z-[1]', state === 'todo' && 'opacity-60')}>
        <div className="flex items-center gap-3">
          <span className={clsx('step-key', state === 'current' && 'step-key--current', state === 'done' && 'step-key--done')} aria-hidden="true">
            {state === 'done' ? <Check size={14} strokeWidth={2.6} /> : n}
          </span>
          <h2 className="pd-subtitle">{title}</h2>
          {state === 'done' ? <Pill variant="success">Done</Pill> : null}
        </div>
        {state !== 'todo' && children ? <div className="mt-4">{children}</div> : null}
      </div>
    </Card>
  );
}

function sentence(m: string): string {
  const t = m.charAt(0).toUpperCase() + m.slice(1);
  return /[.?]$/.test(t) ? t : `${t}.`;
}

function errText(e: unknown): string {
  return walletErrorMessage(e) ?? (e instanceof ApiError || e instanceof Error ? sentence(e.message) : 'Something went wrong. Try again.');
}

export function StartWizard(): ReactNode {
  const router = useRouter();
  const { me, provider } = useSession();
  const [mode, setMode] = useState<Mode>('paper');
  const [xLinked, setXLinked] = useState(false);
  const [health, setHealth] = useState<Health | null>(null);
  const [mk, setMk] = useState<MarketsResponse | null>(null);
  const [account, setAccount] = useState<Account | null>(null);
  const [accountErr, setAccountErr] = useState<string | null>(null);
  const [agents, setAgents] = useState<PreparedAgent[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [phase, setPhase] = useState<SetupPhase | null>(null);
  const [stepErr, setStepErr] = useState<string | null>(null);

  const [markets, setMarkets] = useState<string[]>(['BTCUSDT', 'ETHUSDT']);
  const [margin, setMargin] = useState('1000');
  const [orderUsd, setOrderUsd] = useState('25');
  const [leverage, setLeverage] = useState(3);
  const [lossPct, setLossPct] = useState(5);
  const [estimate, setEstimate] = useState<Estimate | null>(null);
  const [estimateErr, setEstimateErr] = useState<string | null>(null);
  const [startErr, setStartErr] = useState<string | null>(null);
  const [alreadyRunning, setAlreadyRunning] = useState(false);

  useEffect(() => {
    api<Health>('/health').then(setHealth).catch(() => setHealth(null));
    api<MarketsResponse>('/markets').then(setMk).catch(() => setMk(null));
  }, []);

  const loadAccount = useCallback(async () => {
    setAccountErr(null);
    try {
      setAccount(await api<Account>('/account'));
    } catch (e) {
      setAccountErr(errText(e));
    }
  }, []);

  useEffect(() => {
    if (me && mode === 'live') void loadAccount();
  }, [me, mode, loadAccount]);

  // the estimate follows the plan, a moment after the last change
  const plan = useMemo(
    () => ({ markets, margin_usd: Number(margin), leverage, order_usd: Number(orderUsd), daily_loss_limit_pct: lossPct, mode }),
    [markets, margin, leverage, orderUsd, lossPct, mode],
  );
  const vip = Number(account?.settings.vip_level ?? 0) || 0;
  useEffect(() => {
    if (!plan.markets.length) {
      setEstimate(null);
      return;
    }
    const ctl = new AbortController();
    const t = setTimeout(() => {
      const q = new URLSearchParams({ markets: plan.markets.join(','), order_usd: String(plan.order_usd), margin_usd: String(plan.margin_usd), leverage: String(plan.leverage), vip: String(vip) });
      api<Estimate>(`/estimate?${q.toString()}`, { signal: ctl.signal })
        .then((e) => {
          setEstimate(e);
          setEstimateErr(null);
        })
        .catch((e) => {
          if (!ctl.signal.aborted) {
            setEstimate(null);
            setEstimateErr(errText(e));
          }
        });
    }, 300);
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  }, [plan, vip]);

  const network = health?.network ?? 'testnet';
  const liveOpen = Boolean(health?.engine.live_enabled && health.engine.send_unlocked);

  async function runSetup(key: string, call: { to: string; data: string }, after: () => Promise<void>): Promise<void> {
    if (!me) return;
    setBusy(key);
    setStepErr(null);
    try {
      const r = await sendSetupCall(await provider(), me, call, network, setPhase);
      if (!r.executed) setStepErr('PopDEX did not confirm the transaction yet. Check again in a moment.');
      await after();
    } catch (e) {
      setStepErr(errText(e));
    } finally {
      setBusy(null);
      setPhase(null);
    }
  }

  async function applyReferral(): Promise<void> {
    setStepErr(null);
    try {
      const { call } = await api<{ call: { to: string; data: string } }>('/onboard/referral', { method: 'POST' });
      await runSetup('referral', call, loadAccount);
    } catch (e) {
      setStepErr(errText(e));
    }
  }

  async function prepareAgents(): Promise<void> {
    setStepErr(null);
    setBusy('prepare');
    try {
      setAgents((await api<{ agents: PreparedAgent[] }>('/agents/prepare', { method: 'POST' })).agents);
    } catch (e) {
      setStepErr(errText(e));
    } finally {
      setBusy(null);
    }
  }

  async function confirmAgents(): Promise<void> {
    await api('/agents/confirm', { method: 'POST' }).catch(() => undefined);
    await loadAccount();
    setAgents((await api<{ agents: PreparedAgent[] }>('/agents/prepare', { method: 'POST' }).catch(() => ({ agents: [] }))).agents);
  }

  async function start(): Promise<void> {
    setStartErr(null);
    setAlreadyRunning(false);
    setBusy('start');
    try {
      await api('/session/start', { method: 'POST', body: plan });
      router.push('/app');
    } catch (e) {
      if (e instanceof ApiError && e.status === 409) {
        setAlreadyRunning(true);
        setStartErr('A session is already running for this wallet. Stop it in the cabinet before starting another.');
      } else {
        setStartErr(errText(e));
      }
      setBusy(null);
    }
  }

  const signedIn = Boolean(me);
  const deposit = account?.ready.deposit ?? false;
  const referralDone = account ? account.referral.status === 'pinsider' || account.referral.status === 'other' : false;
  const agentsDone = account ? account.ready.trading_agent && account.ready.safety_agent : false;
  const liveReady = signedIn && deposit && referralDone && agentsDone;
  const canStart = signedIn && markets.length > 0 && (mode === 'paper' || (liveReady && liveOpen));

  const setupState = (done: boolean, prevDone: boolean): 'current' | 'done' | 'todo' => (done ? 'done' : prevDone ? 'current' : 'todo');
  let n = 1;

  return (
    <div className="mx-auto flex w-full max-w-form flex-col gap-[22px] pt-8">
      <div>
        <Pill>Start</Pill>
        <h1 className="pd-display mt-3">
          Set up a <em>session</em>
        </h1>
        <p className="pd-body mt-2">Try it on paper first: the same engine on live PopDEX prices, with simulated fills. Live sessions trade on your own PopDEX account.</p>
      </div>

      <Segmented
        label="Session mode"
        active={mode}
        onChange={(id) => setMode(id as Mode)}
        options={[
          { id: 'paper', label: 'Paper', value: 'Simulated fills' },
          { id: 'live', label: 'Live', value: `PopDEX ${network}` },
        ]}
      />

      <StepCard n={n++} title="Sign in with your wallet" state={signedIn ? 'done' : 'current'}>
        <WalletBar />
      </StepCard>

      <StepCard n={n++} title="Link your X account (optional)" state={xLinked ? 'done' : signedIn ? 'current' : 'todo'}>
        <XLink onLinked={() => setXLinked(true)} />
      </StepCard>

      {mode === 'live' ? (
        <>
          <StepCard n={n++} title="Your PopDEX account" state={setupState(deposit, signedIn)}>
            {account ? (
              <div>
                <div className="pd-kv">
                  <Caption>Available</Caption>
                  <span className="pd-mono text-[14px] text-text">{account.balance.available ? usd(Number(account.balance.available)) : 'Not readable'}</span>
                </div>
                <div className="pd-kv">
                  <Caption>VIP level</Caption>
                  <span className="pd-mono text-[14px] text-text">{account.settings.vip_level ?? 'Not readable'}</span>
                </div>
                {!deposit ? (
                  <p className="pd-body mt-3">
                    Deposit USDT on PopDEX first. A session uses the margin you set below, never more.{' '}
                    <a className="pd-link" href="https://app.popdex.xyz" target="_blank" rel="noreferrer">
                      Open PopDEX
                    </a>
                  </p>
                ) : null}
                <div className="mt-3">
                  <Button variant="ghost" size="sm" onClick={() => void loadAccount()}>
                    Check again
                    <RefreshCw size={14} strokeWidth={2.6} aria-hidden="true" />
                  </Button>
                </div>
              </div>
            ) : accountErr ? (
              <FieldError>{accountErr}</FieldError>
            ) : (
              <Caption>Reading your account</Caption>
            )}
          </StepCard>

          <StepCard n={n++} title="Cashback through Pinsider" state={setupState(referralDone, deposit)}>
            {account?.referral.status === 'pinsider' ? (
              <p className="pd-body">Your account uses Pinsider&apos;s code. You get {percent(account.referral.cashback_rate ?? 0)} of your PopDEX fees back.</p>
            ) : account?.referral.status === 'other' ? (
              <p className="pd-body">
                Your account already uses the code <span className="pd-mono text-text">{account.referral.bound_code}</span>, and PopDEX does not allow changing it. You can
                still use Pinmaker, without Pinsider&apos;s cashback.
              </p>
            ) : (
              <div className="flex flex-col gap-3">
                <p className="pd-body">
                  Use Pinsider&apos;s referral code <span className="pd-mono text-text">{account?.referral.code ?? 'PINSIDER'}</span> on your PopDEX account to get part of
                  your fees back. Your wallet signs it once; it is permanent and cannot be changed later.
                </p>
                <div className="flex flex-wrap items-center gap-3">
                  <Button onClick={() => void applyReferral()} disabled={busy !== null}>
                    {busy === 'referral' && phase ? PHASE_WORDS[phase] : `Use code ${account?.referral.code ?? 'PINSIDER'}`}
                  </Button>
                </div>
              </div>
            )}
          </StepCard>

          <StepCard n={n++} title="Approve Pinmaker's two agents" state={setupState(agentsDone, deposit && referralDone)}>
            <div className="flex flex-col gap-3">
              <p className="pd-body">
                The trading agent places and cancels orders; the safety agent only cancels. Neither can withdraw, and both expire in 30 days. Each is one signature in
                your wallet.
              </p>
              {agents ? (
                <div className="flex flex-col gap-2.5">
                  {agents.map((a) => {
                    const active = account?.agents.some((x) => x.address === a.agent && x.status === 'active' && x.on_popdex) ?? false;
                    return (
                      <div key={a.agent} className="pd-choice cursor-default justify-between">
                        <span className="flex flex-col">
                          <span className="text-[15px]">{a.role === 'trading' ? 'Trading agent' : 'Safety agent'}</span>
                          <span className="pd-mono text-[12px] font-normal text-dim">{a.name}</span>
                        </span>
                        {active ? (
                          <Pill variant="success">Approved</Pill>
                        ) : a.call ? (
                          <Button size="sm" disabled={busy !== null} onClick={() => void runSetup(a.role, a.call!, confirmAgents)}>
                            {busy === a.role && phase ? PHASE_WORDS[phase] : 'Approve'}
                          </Button>
                        ) : (
                          <Pill variant="muted">{a.status}</Pill>
                        )}
                      </div>
                    );
                  })}
                  <div>
                    <Button variant="ghost" size="sm" onClick={() => void confirmAgents()}>
                      Check again
                      <RefreshCw size={14} strokeWidth={2.6} aria-hidden="true" />
                    </Button>
                  </div>
                </div>
              ) : (
                <div>
                  <Button onClick={() => void prepareAgents()} disabled={busy !== null}>
                    {busy === 'prepare' ? 'Preparing' : 'Prepare agents'}
                  </Button>
                </div>
              )}
            </div>
          </StepCard>
        </>
      ) : null}

      <StepCard n={n++} title="Plan the session" state={signedIn && (mode === 'paper' || liveReady) ? 'current' : 'todo'}>
        <div className="flex flex-col gap-5">
          <div>
            <Caption>Markets</Caption>
            <div className="mt-2 grid grid-cols-2 gap-2.5 sm:grid-cols-4">
              {(mk?.markets ?? []).map((m) => {
                const on = markets.includes(m.symbol);
                return (
                  <button
                    key={m.symbol}
                    type="button"
                    className="market-tile"
                    aria-pressed={on}
                    onClick={() => setMarkets((cur) => (on ? cur.filter((x) => x !== m.symbol) : [...cur, m.symbol]))}
                  >
                    <span className="text-[15px] font-bold text-text">{m.display}</span>
                    <span className="pd-mono text-[12px] text-dim">{m.open_now ? (m.mid ? count(m.mid) : 'Open') : 'Closed now'}</span>
                  </button>
                );
              })}
            </div>
          </div>

          <div className="grid gap-4 sm:grid-cols-2">
            <label className="flex flex-col gap-2">
              <Caption>Margin, USD</Caption>
              <input className="pd-input pd-input--mono" inputMode="decimal" value={margin} onChange={(e) => setMargin(e.target.value.replace(/[^0-9.]/g, ''))} />
            </label>
            <label className="flex flex-col gap-2">
              <Caption>Order size, USD</Caption>
              <input className="pd-input pd-input--mono" inputMode="decimal" value={orderUsd} onChange={(e) => setOrderUsd(e.target.value.replace(/[^0-9.]/g, ''))} />
            </label>
          </div>

          <div className="grid gap-4 sm:grid-cols-2">
            <div className="flex flex-col gap-2">
              <Caption>Leverage</Caption>
              <Segmented label="Leverage" active={String(leverage)} onChange={(id) => setLeverage(Number(id))} options={LEVERAGES.map((l) => ({ id: String(l), label: `${l}x` }))} />
            </div>
            <div className="flex flex-col gap-2">
              <Caption>Daily loss limit</Caption>
              <Segmented label="Daily loss limit" active={String(lossPct)} onChange={(id) => setLossPct(Number(id))} options={LOSS_LIMITS.map((l) => ({ id: String(l), label: `${l}%` }))} />
            </div>
          </div>
          <p className="pd-body text-[13px]">
            The session stops and closes its positions if it loses {usd((Number(margin) || 0) * (lossPct / 100))} ({lossPct}% of its margin).
          </p>

          <EstimatePanel estimate={estimate} error={estimateErr} />

          {mode === 'live' && !liveOpen ? (
            <p className="pd-body text-[13px]">Live sessions are not open on this server yet. Paper sessions work now.</p>
          ) : null}
          <div className="flex flex-wrap items-center gap-3">
            <Button onClick={() => void start()} disabled={!canStart || busy !== null}>
              {busy === 'start' ? 'Starting' : mode === 'paper' ? 'Start paper session' : 'Start live session'}
            </Button>
          </div>
          {startErr ? <FieldError>{startErr}</FieldError> : null}
          {alreadyRunning ? (
            <div>
              <ButtonLink href="/app" variant="ghost" size="sm">
                Open the cabinet
              </ButtonLink>
            </div>
          ) : null}
          {stepErr ? <FieldError>{stepErr}</FieldError> : null}
        </div>
      </StepCard>
    </div>
  );
}

function EstimatePanel({ estimate: e, error }: { estimate: Estimate | null; error: string | null }): ReactNode {
  if (error) return <FieldError>{error}</FieldError>;
  if (!e) return null;
  const range = (r: [number, number], f: (n: number) => string) => `${f(r[0])} to ${f(r[1])}`;
  return (
    <div className="rounded-control border border-white/10 bg-[rgba(14,14,18,0.45)] p-4">
      <div className="flex items-center justify-between gap-3">
        <Pill variant="muted">Estimate</Pill>
        <Caption>VIP {e.vip_level}</Caption>
      </div>
      <div className="mt-3">
        <div className="pd-kv">
          <Caption>Volume per day</Caption>
          <span className="pd-mono text-[14px] text-text">{usdWhole(e.volume_per_day_usd)}</span>
        </div>
        <div className="pd-kv">
          <Caption>Fees per day, after cashback</Caption>
          <span className="pd-mono text-[14px] text-text">{usd(e.net_fees_per_day_usd)}</span>
        </div>
        <div className="pd-kv">
          <Caption>Full cost per day</Caption>
          <span className="pd-mono text-[14px] text-text">{range(e.total_cost_per_day_usd, usd)}</span>
        </div>
        <div className="pd-kv">
          <Caption>Full cost per $1M</Caption>
          <span className="pd-mono text-[14px] text-text">{range(e.cost_per_million_usd, usdWhole)}</span>
        </div>
        <div className="pd-kv">
          <Caption>Pop Tickets per week</Caption>
          <span className="pd-mono text-[14px] text-brand-tint">{e.tickets_per_week.toFixed(1)}</span>
        </div>
        <div className="pd-kv">
          <Caption>Cost per ticket</Caption>
          <span className="pd-mono text-[14px] text-text">{range(e.cost_per_ticket_usd, usd)}</span>
        </div>
      </div>
      <p className="mt-3 text-[12px] text-dim">
        From {e.source}. Full cost includes fills that come just before the price moves against them. Expected value of a ticket: about {usd(e.ticket_ev_usd)}.
      </p>
    </div>
  );
}
