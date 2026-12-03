'use client';

import { clsx } from 'clsx';
import { ArrowUpRight, RefreshCw } from 'lucide-react';
import { useCallback, useEffect, useState, type ReactNode } from 'react';

import { CopyButton } from '@/components/client/CopyButton';
import { Segmented } from '@/components/client/Segmented';
import { Button, Caption, Code, FieldError, Pill, type PillVariant } from '@/components/ui';
import { api, ApiError, type XCommand, type XLinkCode, type XLinkStatus, type XSettings } from '@/lib/api';
import { usdWhole } from '@/lib/format';

/**
 * Linking an X account, and what posts may do. The user posts a one-time code from their
 * own X account; nothing on X is granted to Pinmaker. Caps set here bound every command a
 * post can run. Used as a wizard step (`compact`) and as the cabinet's "On X" card.
 */

const OUTCOME: Record<XCommand['outcome'], { label: string; variant: PillVariant | undefined }> = {
  done: { label: 'Done', variant: 'success' },
  refused: { label: 'Refused', variant: 'warning' },
  error: { label: 'Error', variant: 'error' },
  ignored: { label: 'Ignored', variant: 'muted' },
  not_linked: { label: 'Not linked', variant: 'muted' },
  muted: { label: 'Muted', variant: 'muted' },
  rate_limited: { label: 'Too many', variant: 'muted' },
  processing: { label: 'Working', variant: 'muted' },
  stale: { label: 'Too old', variant: 'muted' },
  dry_run: { label: 'Dry run', variant: 'muted' },
};

function errText(e: unknown): string {
  return e instanceof ApiError || e instanceof Error ? e.message : 'Something went wrong. Try again.';
}

function useLink(): { status: XLinkStatus | null; off: boolean; refresh: () => Promise<void> } {
  const [status, setStatus] = useState<XLinkStatus | null>(null);
  const [off, setOff] = useState(false);
  const refresh = useCallback(async () => {
    try {
      setStatus(await api<XLinkStatus>('/x/link'));
      setOff(false);
    } catch (e) {
      if (e instanceof ApiError && e.status === 503) setOff(true);
    }
  }, []);
  useEffect(() => {
    void refresh();
  }, [refresh]);
  return { status, off, refresh };
}

export function XLink({ onLinked }: { onLinked?: () => void }): ReactNode {
  const { status, off, refresh } = useLink();
  const [code, setCode] = useState<XLinkCode | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const linked = status?.link ?? null;

  // while a code is out, check every 3 s whether the post has arrived
  useEffect(() => {
    if (!code || linked) return;
    const t = setInterval(() => {
      setNow(Date.now());
      void refresh();
    }, 3000);
    return () => clearInterval(t);
  }, [code, linked, refresh]);

  useEffect(() => {
    if (linked) onLinked?.();
  }, [linked, onLinked]);

  if (off) return <p className="pd-body">Pinmaker on X is not enabled on this server yet.</p>;
  if (!status) return <Caption>Checking your X link</Caption>;
  if (linked) {
    return (
      <div className="flex flex-wrap items-center gap-3">
        <Pill variant="success">Linked</Pill>
        <span className="pd-mono text-[15px] text-text">@{linked.handle}</span>
        <span className="pd-body text-[13px]">Posts from this account now run commands for your wallet, within your limits.</span>
      </div>
    );
  }

  const expired = code !== null && now > code.expires_ms;
  return (
    <div className="flex flex-col gap-3">
      <p className="pd-body">
        Post a one-time code from your X account to link it. Nothing on X is shared with Pinmaker, and you can unlink at any time.
      </p>
      {code && !expired ? (
        <div className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center gap-3">
            <Code>{code.post}</Code>
            <CopyButton value={code.post} label="Copy" />
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <a className="pd-btn justify-center" href={code.intent_url} target="_blank" rel="noreferrer">
              Open X to post it
              <ArrowUpRight size={14} strokeWidth={2.6} aria-hidden="true" />
            </a>
            <Caption>Waiting for your post · code works for 15 minutes</Caption>
          </div>
        </div>
      ) : (
        <div>
          <Button
            onClick={async () => {
              setErr(null);
              try {
                setCode(await api<XLinkCode>('/x/link-code', { method: 'POST' }));
                setNow(Date.now());
              } catch (e) {
                setErr(errText(e));
              }
            }}
          >
            {expired ? 'Get a new code' : 'Get my link code'}
          </Button>
        </div>
      )}
      {err ? <FieldError>{err}</FieldError> : null}
    </div>
  );
}

function NumberField({ label, value, onChange, suffix }: { label: string; value: number; onChange: (n: number) => void; suffix?: string }): ReactNode {
  return (
    <label className="flex flex-col gap-2">
      <Caption>{label}</Caption>
      <span className="relative">
        <input
          className="pd-input pd-input--mono w-full"
          inputMode="decimal"
          value={Number.isFinite(value) ? String(value) : ''}
          onChange={(e) => onChange(Number(e.target.value.replace(/[^0-9.]/g, '')))}
        />
        {suffix ? <span className="pointer-events-none absolute right-4 top-1/2 -translate-y-1/2 text-[13px] text-dim">{suffix}</span> : null}
      </span>
    </label>
  );
}

/** The cabinet's "On X" card: link, limits, mute, unlink and the recent commands. */
export function XPanel(): ReactNode {
  const { status, off, refresh } = useLink();
  const [settings, setSettings] = useState<XSettings | null>(null);
  const [saved, setSaved] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [cmds, setCmds] = useState<XCommand[]>([]);
  const linked = status?.link ?? null;

  const load = useCallback(async () => {
    try {
      setSettings(await api<XSettings>('/x/settings'));
      setCmds((await api<{ commands: XCommand[] }>('/x/commands')).commands);
    } catch {
      /* the link step shows what is wrong */
    }
  }, []);

  // stable, or the link widget's effect would fire on every render and reload over edits;
  // a new link updates our status, and the effect below then loads the settings
  const onLinked = useCallback(() => void refresh(), [refresh]);

  // keyed on the handle, not the status object: the link status is polled, and reloading
  // the settings on every poll would wipe edits not saved yet
  const linkedHandle = linked?.handle ?? null;
  useEffect(() => {
    if (linkedHandle) void load();
  }, [linkedHandle, load]);

  if (off) return null;

  const save = async (next: XSettings): Promise<void> => {
    setErr(null);
    setSaved(null);
    try {
      setSettings(await api<XSettings>('/x/settings', { method: 'POST', body: next }));
      setSaved('Saved');
    } catch (e) {
      setErr(errText(e));
    }
  };

  return (
    <div className="flex flex-col gap-5">
      <XLink onLinked={onLinked} />
      {linked && settings ? (
        <>
          <div>
            <Caption>Posts start sessions in</Caption>
            <div className="mt-2 max-w-[420px]">
              <Segmented
                label="Mode for posts"
                active={settings.mode}
                onChange={(id) => setSettings({ ...settings, mode: id as XSettings['mode'] })}
                options={[
                  { id: 'paper', label: 'Paper', value: 'Simulated fills' },
                  { id: 'live', label: 'Live', value: 'Your PopDEX account' },
                ]}
              />
            </div>
          </div>
          <div>
            <Caption>Trades by post (long, short, close)</Caption>
            <div className="mt-2 max-w-[420px]">
              <Segmented
                label="Trades by post"
                active={settings.trades_enabled ? 'on' : 'off'}
                onChange={(id) => setSettings({ ...settings, trades_enabled: id === 'on' })}
                options={[
                  { id: 'off', label: 'Off', value: 'Volume only' },
                  { id: 'on', label: 'On', value: 'Market orders' },
                ]}
              />
            </div>
          </div>
          <div>
            <Caption>Session report by DM</Caption>
            <div className="mt-2 max-w-[420px]">
              <Segmented
                label="Session report by DM"
                active={settings.dm_reports ? 'on' : 'off'}
                onChange={(id) => setSettings({ ...settings, dm_reports: id === 'on' })}
                options={[
                  { id: 'off', label: 'Off', value: 'Post report' },
                  { id: 'on', label: 'On', value: 'When it ends' },
                ]}
              />
            </div>
            {settings.dm_reports ? <p className="pd-body mt-2 text-[13px]">Follow @{status?.bot_handle} or open your DMs, or the report cannot reach you.</p> : null}
          </div>
          <div className="grid gap-4 sm:grid-cols-3">
            <NumberField label="Largest target per post" value={settings.max_target_usd} onChange={(n) => setSettings({ ...settings, max_target_usd: n })} suffix="USD" />
            <NumberField label="Daily volume cap" value={settings.daily_cap_usd} onChange={(n) => setSettings({ ...settings, daily_cap_usd: n })} suffix="USD" />
            <NumberField label="Margin per session" value={settings.margin_usd} onChange={(n) => setSettings({ ...settings, margin_usd: n })} suffix="USD" />
            <NumberField label="Order size" value={settings.order_usd} onChange={(n) => setSettings({ ...settings, order_usd: n })} suffix="USD" />
            <NumberField label="Leverage" value={settings.leverage} onChange={(n) => setSettings({ ...settings, leverage: Math.round(n) })} suffix="x" />
            <NumberField label="Daily loss limit" value={settings.loss_limit_pct} onChange={(n) => setSettings({ ...settings, loss_limit_pct: n })} suffix="%" />
            {settings.trades_enabled ? (
              <NumberField label="Largest trade" value={settings.max_trade_usd} onChange={(n) => setSettings({ ...settings, max_trade_usd: n })} suffix="USD" />
            ) : null}
          </div>
          <div className="flex flex-wrap items-center gap-3">
            <Button onClick={() => void save(settings)}>Save limits</Button>
            <Button variant="ghost" onClick={() => void save({ ...settings, muted: !settings.muted })}>
              {settings.muted ? 'Unmute replies' : 'Mute replies'}
            </Button>
            <Button
              variant="ghost"
              onClick={async () => {
                await api('/x/unlink', { method: 'POST' }).catch(() => undefined);
                await refresh();
              }}
            >
              Unlink X
            </Button>
            {saved ? <Pill variant="success">{saved}</Pill> : null}
          </div>
          {err ? <FieldError>{err}</FieldError> : null}
          <p className="pd-body text-[13px]">
            A post can ask for at most {usdWhole(settings.max_target_usd)} and all posts together {usdWhole(settings.daily_cap_usd)} a day. Sessions use{' '}
            {usdWhole(settings.margin_usd)} margin at {settings.leverage}x and stop if they lose {settings.loss_limit_pct}% of it.
            {settings.trades_enabled
              ? ` Trades by post are on: up to ${usdWhole(settings.max_trade_usd)} each, at most ${settings.leverage}x, and ${usdWhole(settings.margin_usd * settings.leverage)} open in all. Close all ends them.`
              : ' Trades by post are off.'}
          </p>

          <div>
            <div className="flex items-center justify-between gap-3">
              <h3 className="pd-subtitle">Recent posts</h3>
              <Button variant="ghost" size="sm" onClick={() => void load()}>
                Refresh
                <RefreshCw size={14} strokeWidth={2.6} aria-hidden="true" />
              </Button>
            </div>
            {cmds.length ? (
              <div className="mt-3 flex flex-col gap-2.5">
                {cmds.map((c) => (
                  <div key={c.tweet_id} className="rounded-control border border-white/[0.07] bg-[rgba(14,14,18,0.45)] p-3.5">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="pd-mono text-[13px] text-text">{c.text}</span>
                      <Pill variant={OUTCOME[c.outcome].variant}>{OUTCOME[c.outcome].label}</Pill>
                    </div>
                    {c.reply ? <p className={clsx('pd-body mt-1.5 text-[13px]')}>{c.reply}</p> : null}
                    {c.card ? (
                      // eslint-disable-next-line @next/next/no-img-element
                      <img className="mt-2.5 w-full max-w-[480px] rounded-control border border-white/[0.07]" src={`/api/x/cards/${c.card}.png`} alt={c.reply ?? 'Card'} loading="lazy" />
                    ) : null}
                  </div>
                ))}
              </div>
            ) : (
              <p className="pd-body mt-2 text-[13px]">No posts yet. Try posting help to the bot.</p>
            )}
          </div>
        </>
      ) : null}
    </div>
  );
}
