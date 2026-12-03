'use client';

import { clsx } from 'clsx';
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';

import { Modal } from '@/components/client/Modal';
import { Button, ButtonLink, Caption, Card, EmptyState, FieldError, Pill, Progress, SectionHead, StatRow, type PillVariant } from '@/components/ui';
import {
  api,
  ApiError,
  isFinal,
  type AuditEntry,
  type Fill,
  type Health,
  type MarketView,
  type MegaPop,
  type SessionRecord,
  type SessionState,
  type Snapshot,
} from '@/lib/api';
import { walletErrorMessage } from '@/lib/client/wallet/errors';
import { sendSetupCall } from '@/lib/client/wallet/popdex-tx';
import { useSession } from '@/lib/client/wallet/session';
import { duration, marketName, shortMoment, usd, usdWhole } from '@/lib/format';

import { WalletBar } from './WalletBar';
import { XPanel } from './XPanel';

const STATE: Record<SessionState, { label: string; variant: PillVariant | undefined }> = {
  starting: { label: 'Starting', variant: 'muted' },
  quoting: { label: 'Quoting', variant: 'success' },
  stopping: { label: 'Stopping', variant: 'warning' },
  flattening: { label: 'Closing positions', variant: 'warning' },
  verifying: { label: 'Checking PopDEX', variant: 'warning' },
  stopped: { label: 'Stopped', variant: 'muted' },
  needs_attention: { label: 'Needs attention', variant: 'error' },
};

const MARKET_STATUS: Record<MarketView['status'], string> = {
  quoting: 'Quoting',
  manual: 'Trades by post',
  closed_session: 'Closed session',
  reference_down: 'Paused: no reference price',
  feed_down: 'Paused: no market data',
  waiting_for_book: 'Waiting for prices',
  stopped: 'Stopped',
};

/** A signed figure; `f` formats the absolute value. Rounded first, so -0.003 is "$0.00". */
function signedText(n: number, f: (abs: number) => string, digits = 2): { text: string; sign: number } {
  const r = Math.round(n * 10 ** digits) / 10 ** digits;
  const sign = Math.sign(r);
  return { text: `${sign > 0 ? '+' : sign < 0 ? '-' : ''}${f(Math.abs(r))}`, sign };
}

/** Coloured: success above zero, error below (P&L, markouts). */
function signed(n: number, f: (abs: number) => string, digits = 2): ReactNode {
  const { text, sign } = signedText(n, f, digits);
  return <span className={clsx(sign > 0 && 'pos', sign < 0 && 'neg')}>{text}</span>;
}

/** Results need enough fills to mean anything. */
const MIN_FILLS_FOR_COST = 10;

/** The session, live: the API's stream when the proxy carries WebSockets, else polling. */
function useLiveSession(enabled: boolean): { current: Snapshot | null; history: SessionRecord[]; refresh: () => Promise<void>; error: string | null } {
  const [current, setCurrent] = useState<Snapshot | null>(null);
  const [history, setHistory] = useState<SessionRecord[]>([]);
  const [error, setError] = useState<string | null>(null);
  const streaming = useRef(false);

  const refresh = useCallback(async () => {
    try {
      const r = await api<{ current: Snapshot | null; history: SessionRecord[] }>('/session');
      setCurrent(r.current);
      setHistory(r.history);
      setError(null);
    } catch (e) {
      setError(e instanceof ApiError ? e.message : 'The session could not be read.');
    }
  }, []);

  useEffect(() => {
    if (!enabled) return;
    void refresh();
    let ws: WebSocket | null = null;
    try {
      ws = new WebSocket(`${window.location.protocol === 'https:' ? 'wss' : 'ws'}://${window.location.host}/api/stream`);
      ws.onmessage = (ev) => {
        streaming.current = true;
        const msg = JSON.parse(String(ev.data)) as { type: string; data: Snapshot };
        if (msg.type === 'snapshot') setCurrent(msg.data);
      };
      ws.onclose = () => {
        streaming.current = false;
      };
    } catch {
      streaming.current = false;
    }
    const poll = setInterval(() => {
      if (!streaming.current && !document.hidden) void refresh();
    }, 1500);
    return () => {
      clearInterval(poll);
      ws?.close();
    };
  }, [enabled, refresh]);

  return { current, history, refresh, error };
}

export function Cabinet(): ReactNode {
  const { me, provider } = useSession();
  const { current, history, refresh, error } = useLiveSession(Boolean(me));
  const [fills, setFills] = useState<Fill[]>([]);
  const [audit, setAudit] = useState<AuditEntry[]>([]);
  const [megapop, setMegapop] = useState<MegaPop | null>(null);
  const [health, setHealth] = useState<Health | null>(null);
  const [confirmStop, setConfirmStop] = useState(false);
  const [stopErr, setStopErr] = useState<string | null>(null);
  const [revokeMsg, setRevokeMsg] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const running = current !== null && !isFinal(current.state);
  const fillCount = current?.totals.fills ?? 0;

  useEffect(() => {
    api<Health>('/health').then(setHealth).catch(() => setHealth(null));
  }, []);

  useEffect(() => {
    if (!me) return;
    const load = (): void => {
      api<{ fills: Fill[] }>('/fills?limit=50')
        .then((r) => setFills(r.fills))
        .catch(() => undefined);
      api<{ entries: AuditEntry[] }>('/audit?limit=40')
        .then((r) => setAudit(r.entries))
        .catch(() => undefined);
      api<MegaPop>('/megapop')
        .then(setMegapop)
        .catch(() => setMegapop(null));
    };
    load();
    const t = setInterval(load, running ? 5000 : 30000);
    return () => clearInterval(t);
  }, [me, running]);

  // a new fill shows in the list straight away
  useEffect(() => {
    if (!me || fillCount === 0) return;
    api<{ fills: Fill[] }>('/fills?limit=50')
      .then((r) => setFills(r.fills))
      .catch(() => undefined);
  }, [me, fillCount]);

  async function stop(): Promise<void> {
    setStopErr(null);
    setBusy('stop');
    try {
      await api('/session/stop', { method: 'POST', body: { flatten: true } });
      setConfirmStop(false);
      await refresh();
    } catch (e) {
      setStopErr(e instanceof ApiError ? e.message : 'The stop could not be sent. Try again.');
    } finally {
      setBusy(null);
    }
  }

  async function revoke(): Promise<void> {
    if (!me || !health) return;
    setRevokeMsg(null);
    setBusy('revoke');
    try {
      const { revoke: calls } = await api<{ revoke: { role: string; call: { to: string; data: string } }[] }>('/agents/revoke', { method: 'POST' });
      if (!calls.length) {
        setRevokeMsg('No approved agents to revoke.');
        return;
      }
      for (const c of calls) await sendSetupCall(await provider(), me, c.call, health.network);
      await api('/agents/confirm', { method: 'POST' });
      setRevokeMsg('Both agents are revoked. Pinmaker can no longer trade on your account.');
    } catch (e) {
      setRevokeMsg(walletErrorMessage(e) ?? (e instanceof Error ? e.message : 'Revoking did not finish. Try again.'));
    } finally {
      setBusy(null);
    }
  }

  if (me === undefined) return <Caption>Checking your session</Caption>;
  if (!me) {
    return (
      <div className="mx-auto w-full max-w-form pt-8">
        <Card variant="focus">
          <div className="relative z-[1]">
            <Pill>Cabinet</Pill>
            <h1 className="pd-title mt-3">Sign in to see your sessions</h1>
            <p className="pd-body mt-2">Your wallet signs a message to prove it is yours. Nothing is approved or sent.</p>
            <div className="mt-5">
              <WalletBar />
            </div>
          </div>
        </Card>
      </div>
    );
  }

  const t = current?.totals;
  // a trades session is "open", not quoting: it places nothing until a post asks
  const st = current ? (current.state === 'quoting' && current.config.kind === 'trades' ? { label: 'Open', variant: 'success' as const } : STATE[current.state]) : null;

  return (
    <div className="flex flex-col gap-[22px] pt-8">
      <div className="flex flex-wrap items-end justify-between gap-4">
        <div>
          <div className="flex flex-wrap items-center gap-2">
            <Pill variant="muted">{current?.mode === 'live' ? 'Live' : 'Paper'}</Pill>
            {current?.config.kind === 'trades' ? <Pill variant="muted">Trades by post</Pill> : null}
            {st ? (
              <Pill variant={st.variant}>
                {current?.state === 'quoting' ? (
                  <span className="live-dot mr-1.5 align-middle" aria-hidden="true">
                    <span className="live-dot__ping motion-safe:animate-ping" />
                    <span className="live-dot__core" />
                  </span>
                ) : null}
                {st.label}
              </Pill>
            ) : null}
          </div>
          <h1 className="pd-title mt-3">{current ? `Session ${current.id}` : 'Cabinet'}</h1>
          {current ? (
            <p className="pd-body mt-1.5">
              Started {shortMoment(current.started_ms)}, running {duration((isFinal(current.state) ? current.updated_ms : Date.now()) - current.started_ms)}
              {current.reason && isFinal(current.state) ? `. Stopped: ${current.reason}` : ''}
            </p>
          ) : null}
        </div>
        <div className="flex flex-wrap items-center gap-3">
          {running ? (
            <Button variant="ghost" onClick={() => setConfirmStop(true)}>
              Stop session
            </Button>
          ) : (
            <ButtonLink href="/start">{current ? 'New session' : 'Start a session'}</ButtonLink>
          )}
          <WalletBar compact />
        </div>
      </div>

      {error ? <FieldError>{error}</FieldError> : null}

      {!current ? (
        <Card>
          <EmptyState title="No session yet" detail="Start on paper to see the engine work on live PopDEX prices, with nothing at stake." action={<ButtonLink href="/start">Start a session</ButtonLink>} />
        </Card>
      ) : (
        <>
          {current.state === 'needs_attention' ? (
            <Card variant="error">
              <div className="relative z-[1]">
                <Pill variant="error">Needs attention</Pill>
                <p className="pd-body mt-2.5">
                  PopDEX still shows open orders or a position after the stop. Open PopDEX, cancel and close what is left, then check again here. {current.reason}
                </p>
              </div>
            </Card>
          ) : null}

          <StatRow
            items={[
              { label: 'Volume', value: usdWhole(t!.volume_usd), sub: `${t!.fills} ${t!.fills === 1 ? 'fill' : 'fills'}, ${Math.round(t!.maker_share * 100)}% maker` },
              { label: 'Fees after cashback', value: usd(t!.net_fees_usd), sub: `${usd(t!.cashback_usd)} back (estimate)` },
              { label: 'P&L with cashback', value: signed(t!.pnl_with_cashback_usd, (n) => usd(n)), sub: 'marked to the mid' },
              {
                label: 'Cost per $1M',
                value: t!.markout_cost_per_million_usd === null || t!.fills < MIN_FILLS_FOR_COST ? 'Measuring' : usdWhole(t!.markout_cost_per_million_usd),
                sub: 'fees plus 5 s markouts',
                tone: 'brand',
              },
            ]}
          />

          <Card padding="22px 24px">
            <div className="relative z-[1]">
              <h2 className="pd-subtitle">Markets</h2>
              <div className="pm-scroll mt-3">
                <table className="pm-table">
                  <thead>
                    <tr>
                      <th>Market</th>
                      <th>Status</th>
                      <th className="num">Bid</th>
                      <th className="num">Ask</th>
                      <th className="num">Position</th>
                      <th className="num">Fills</th>
                      <th className="num">Volume</th>
                    </tr>
                  </thead>
                  <tbody>
                    {current.markets.map((m) => (
                      <tr key={m.market}>
                        <td className="font-bold">{marketName(m.market)}</td>
                        <td className={clsx('text-[13px]', m.status === 'quoting' ? 'text-success' : 'text-muted')}>{MARKET_STATUS[m.status]}</td>
                        <td className="num">{m.bid ? m.bid[0].toLocaleString('en-US') : '-'}</td>
                        <td className="num">{m.ask ? m.ask[0].toLocaleString('en-US') : '-'}</td>
                        <td className="num">{signedText(m.position_usd, usdWhole, 0).text}</td>
                        <td className="num">{m.fills}</td>
                        <td className="num">{usdWhole(m.volume_usd)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          </Card>

          <div className="grid gap-[22px] lg:grid-cols-2">
            <Card>
              <div className="relative z-[1]">
                <h2 className="pd-subtitle">Limits</h2>
                <div className="mt-4 flex items-baseline justify-between gap-3">
                  <Caption>Daily loss limit</Caption>
                  <span className="pd-mono text-[13px] text-muted">
                    {usd(Math.max(0, -t!.pnl_usd))} of {usd(current.risk.max_loss_usd)}
                  </span>
                </div>
                <div className="mt-2.5">
                  <Progress value={current.risk.loss_used_pct / 100} label="Daily loss limit used" />
                </div>
                <div className="mt-4">
                  {current.config.kind === 'trades' ? (
                    <div className="pd-kv">
                      <Caption>Most open, all markets</Caption>
                      <span className="pd-mono text-[14px] text-text">{usdWhole(current.config.margin_usd * current.config.leverage)}</span>
                    </div>
                  ) : (
                    <>
                      <div className="pd-kv">
                        <Caption>Position cap per market</Caption>
                        <span className="pd-mono text-[14px] text-text">{usdWhole(current.risk.max_position_usd)}</span>
                      </div>
                      <div className="pd-kv">
                        <Caption>Order size</Caption>
                        <span className="pd-mono text-[14px] text-text">{usdWhole(current.config.order_usd)}</span>
                      </div>
                    </>
                  )}
                  <div className="pd-kv">
                    <Caption>Leverage</Caption>
                    <span className="pd-mono text-[14px] text-text">{current.config.leverage}x</span>
                  </div>
                </div>
                {current.risk.tripped ? <p className="pd-body mt-3 text-[13px]">Stopped by: {current.risk.tripped}</p> : null}
              </div>
            </Card>
            <Card>
              <div className="relative z-[1]">
                <h2 className="pd-subtitle">Pop Tickets</h2>
                <div className="mt-4 flex items-end justify-between gap-3">
                  <div>
                    <Caption>{current.mode === 'live' && megapop?.tickets !== undefined ? 'Your tickets this epoch' : 'This session, estimated'}</Caption>
                    <div className="pd-stat mt-1.5 text-brand-tint">{current.mode === 'live' && megapop?.tickets !== undefined ? megapop.tickets : t!.tickets_est.toFixed(2)}</div>
                  </div>
                  <div className="text-right">
                    <Caption>Cost per ticket</Caption>
                    <div className="pd-stat mt-1.5">
                      {t!.markout_cost_per_million_usd === null || t!.fills < MIN_FILLS_FOR_COST
                        ? 'Measuring'
                        : usd((t!.markout_cost_per_million_usd * (megapop?.ticket_threshold_usd || 30_000)) / 1e6)}
                    </div>
                  </div>
                </div>
                {megapop ? (
                  <div className="mt-4">
                    <div className="pd-kv">
                      <Caption>Epoch</Caption>
                      <span className="pd-mono text-[14px] text-text">{megapop.epoch}</span>
                    </div>
                    <div className="pd-kv">
                      <Caption>Prize pool</Caption>
                      <span className="pd-mono text-[14px] text-text">{usdWhole(megapop.pool_usd)}</span>
                    </div>
                    <div className="pd-kv">
                      <Caption>{megapop.draw_ms ? 'Draw' : 'Epoch ends'}</Caption>
                      <span className="pd-mono text-[14px] text-text">{shortMoment(megapop.draw_ms || megapop.end_ms)}</span>
                    </div>
                    <div className="pd-kv">
                      <Caption>One ticket per</Caption>
                      <span className="pd-mono text-[14px] text-text">{usdWhole(megapop.ticket_threshold_usd)}</span>
                    </div>
                  </div>
                ) : (
                  <p className="pd-body mt-3 text-[13px]">One ticket for every $30,000 of volume, counted by PopDEX.</p>
                )}
              </div>
            </Card>
          </div>
        </>
      )}

      <section>
        <SectionHead pill="Fills" title="Latest fills" lead="From PopDEX in live sessions, simulated in paper ones. Markout is the move 5 seconds later, in your favour when positive." />
        <Card padding="20px 24px">
          {fills.length ? (
            <div className="pm-scroll relative z-[1]">
              <table className="pm-table">
                <thead>
                  <tr>
                    <th>Time</th>
                    <th>Market</th>
                    <th>Side</th>
                    <th className="num">Price</th>
                    <th className="num">Size</th>
                    <th className="num">Fee</th>
                    <th className="num">Markout 5 s</th>
                  </tr>
                </thead>
                <tbody>
                  {fills.map((f) => (
                    <tr key={`${f.session_id}-${f.exec_id}`}>
                      <td className="pd-mono text-[13px] text-muted">{new Date(f.ts_ms).toISOString().slice(11, 19)}</td>
                      <td className="font-semibold">{marketName(f.market)}</td>
                      <td>
                        {f.side > 0 ? 'Buy' : 'Sell'} <span className="text-[12px] text-dim">{f.maker ? 'maker' : 'taker'}</span>
                      </td>
                      <td className="num">{f.px.toLocaleString('en-US')}</td>
                      <td className="num">{f.qty}</td>
                      <td className="num">{usd(f.fee, 4)}</td>
                      <td className="num">{f.markout_5s === null ? '-' : signed(f.markout_5s, (n) => usd(n, 4), 4)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          ) : (
            <EmptyState title="No fills yet" detail="Fills appear here as soon as a quote trades." />
          )}
        </Card>
      </section>

      <div className="grid gap-[22px] lg:grid-cols-2">
        <Card>
          <div className="relative z-[1]">
            <h2 className="pd-subtitle">Past sessions</h2>
            {history.some((h) => h.stopped_ms !== null) ? (
              <div className="mt-3">
                {history.filter((h) => h.stopped_ms !== null).map((h) => (
                  <div key={h.id} className="pd-kv">
                    <span className="text-[14px] text-text">
                      Session {h.id} <span className="text-[12px] text-dim">{h.mode}</span>
                    </span>
                    <span className="pd-mono text-[13px] text-muted">
                      {h.stats ? usdWhole(h.stats.totals.volume_usd) : '-'} · {h.state}
                    </span>
                  </div>
                ))}
              </div>
            ) : (
              <p className="pd-body mt-2">None yet.</p>
            )}
          </div>
        </Card>
        <Card>
          <div className="relative z-[1]">
            <h2 className="pd-subtitle">Access</h2>
            <p className="pd-body mt-1.5">
              Revoke Pinmaker&apos;s agents at any time. Your wallet signs one revoke per agent and each takes effect at once. Stop the session first.
            </p>
            <div className="mt-4 flex flex-wrap items-center gap-3">
              <Button variant="ghost" size="sm" disabled={running || busy !== null || !health} onClick={() => void revoke()}>
                {busy === 'revoke' ? 'Revoking' : 'Revoke agents'}
              </Button>
              <ButtonLink href="/safety" variant="ghost" size="sm">
                How safety works
              </ButtonLink>
            </div>
            {revokeMsg ? <p className="pd-body mt-3 text-[13px]">{revokeMsg}</p> : null}
          </div>
        </Card>
      </div>

      <section>
        <SectionHead pill="On X" title="Volume by post" lead="Link your X account once, then post commands to the bot. Your limits here bound every post." />
        <Card>
          <div className="relative z-[1]">
            <XPanel />
          </div>
        </Card>
      </section>

      <section>
        <SectionHead pill="Audit" title="Your audit trail" lead="Every sign-in, approval, start, stop and check, in a log where each entry seals the one before it." />
        <Card padding="20px 24px">
          {audit.length ? (
            <div className="relative z-[1]">
              {audit.map((a) => (
                <div key={a.seq} className="pd-kv">
                  <span className="pd-mono text-[13px] text-text">{a.kind}</span>
                  <span className="pd-mono text-[12px] text-dim">
                    #{a.seq} · {new Date(a.ts_ms).toISOString().slice(5, 19).replace('T', ' ')}
                  </span>
                </div>
              ))}
            </div>
          ) : (
            <EmptyState title="Nothing recorded yet" />
          )}
        </Card>
      </section>

      <Modal
        open={confirmStop}
        onClose={() => setConfirmStop(false)}
        title="Stop this session?"
        pill={<Pill variant="warning">Stop</Pill>}
        footer={
          <div className="flex flex-wrap gap-3">
            <Button onClick={() => void stop()} disabled={busy === 'stop'}>
              {busy === 'stop' ? 'Stopping' : 'Stop and close positions'}
            </Button>
            <Button variant="ghost" onClick={() => setConfirmStop(false)}>
              Keep running
            </Button>
          </div>
        }
      >
        <p className="pd-body">
          Pinmaker cancels every order, closes open positions with reduce-only market orders, then checks PopDEX until it shows the account flat.
        </p>
        {stopErr ? <FieldError>{stopErr}</FieldError> : null}
      </Modal>
    </div>
  );
}
