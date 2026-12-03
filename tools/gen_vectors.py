"""Golden vectors for the Rust strategy core.

Runs the reference Python strategy from popdex-maker (imported read-only) on seeded
random inputs and writes the inputs together with the decisions it made. The Rust
port in crates/core must reproduce every one of them.

    POPDEX_MAKER=~/Desktop/popdex-maker \
      ~/Desktop/popdex-maker/.venv/bin/python tools/gen_vectors.py
"""

from __future__ import annotations

import json
import math
import os
import random
import sys
from dataclasses import replace
from datetime import UTC, datetime
from pathlib import Path

SRC = Path(os.environ.get("POPDEX_MAKER", Path.home() / "Desktop" / "popdex-maker")).expanduser()
sys.path.insert(0, str(SRC))

from backtest.synthetic import POPDEX_BTC_LIKE, generate  # noqa: E402
from strategy import fees as F  # noqa: E402
from strategy.maker import MakerStrategy, MarketSpec  # noqa: E402
from strategy.oms import OrderManager, TxBudget  # noqa: E402
from strategy.params import SKEW, SKEW_FILTER, SKEW_FILTER_LEADLAG, NAIVE, StrategyParams  # noqa: E402
from strategy.quoting import QuoteInputs, Quote, Quotes, compute_quotes, floor_to, ceil_to  # noqa: E402
from strategy.risk import RiskGuard, RiskLimits  # noqa: E402
from strategy.sessions import load_calendars, tradeable  # noqa: E402
from strategy.signals import LeadLag, ToxicityFilter  # noqa: E402
from strategy.tickets import TicketModel  # noqa: E402

OUT = Path(__file__).resolve().parents[1] / "crates" / "core" / "tests" / "vectors"
OUT.mkdir(parents=True, exist_ok=True)

# The preset Pinmaker v1 ships with (see the plan): Phase 2 data, $25 quotes.
PINMAKER_V1 = StrategyParams(skew_k=0.8, requote_ticks=3, filter_enabled=False, leadlag_enabled=True, order_usd=25.0)
PRESETS = {"naive": NAIVE, "skew": SKEW, "skew_filter": SKEW_FILTER, "skew_filter_leadlag": SKEW_FILTER_LEADLAG, "pinmaker_v1": PINMAKER_V1}


def q_json(q: Quote | None):
    return None if q is None else [q.px, q.sz]


def quotes_json(qs: Quotes):
    return [q_json(qs.bid), q_json(qs.ask)]


def dump(name: str, obj) -> None:
    path = OUT / f"{name}.json"
    path.write_text(json.dumps(obj, separators=(",", ":")))
    print(f"{path.name}: {path.stat().st_size / 1024:.0f} KB")


# -- quoting ------------------------------------------------------------------------


def gen_quoting(rng: random.Random, n: int = 3000):
    cases = []
    for _ in range(n):
        tick = rng.choice([1.0, 0.1, 0.01, 0.5])
        lot = rng.choice([0.0001, 0.001, 0.01, 1.0])
        mid_ticks = rng.randint(100, 700_000 if tick == 1.0 else 70_000)
        spread = rng.randint(1, 10)
        bb = round(mid_ticks * tick, 6)
        ba = round((mid_ticks + spread) * tick, 6)
        mid = (bb + ba) / 2
        p = StrategyParams(
            mult=rng.choice([0.5, 1.0, 1.5, 2.0, 3.0, 5.0]),
            skew_k=rng.choice([0.0, 0.4, 0.8, 1.2, 5.0]),
            qmax_usd=rng.choice([500.0, 1000.0, 2000.0, 10000.0]),
            order_usd=rng.choice([5.0, 25.0, 100.0, 250.0, 1000.0]),
            highvol_widen=rng.choice([1.0, 1.6]),
            min_half_spread_ticks=rng.choice([0.5, 1.0]),
        )
        pos = rng.uniform(-1.3, 1.3) * p.qmax_usd / mid
        pos = 0.0 if rng.random() < 0.15 else round(pos, 6)
        x = QuoteInputs(
            best_bid=bb, best_ask=ba, tick=tick, lot=lot, min_notional=10.0,
            half_spread=round(spread * tick / 2 * rng.uniform(0.5, 1.5), 9),
            position=pos, q_eff_usd=round(pos * mid + rng.uniform(-0.3, 0.3) * p.qmax_usd, 6),
            high_vol=rng.random() < 0.2, pull_bid=rng.random() < 0.1, pull_ask=rng.random() < 0.1,
        )
        cases.append({
            "params": {k: getattr(p, k) for k in ("mult", "skew_k", "qmax_usd", "order_usd", "highvol_widen", "min_half_spread_ticks")},
            "inputs": x.__dict__,
            "out": quotes_json(compute_quotes(p, x)),
        })
    rounding = [[v, s, floor_to(v, s), ceil_to(v, s)] for v, s in
                [(rng.uniform(0, 1e5), rng.choice([1.0, 0.1, 0.01, 0.0001, 0.5])) for _ in range(2000)]]
    dump("quoting", {"cases": cases, "rounding": rounding})


# -- fees and tickets -------------------------------------------------------------------


def gen_fees(rng: random.Random):
    vols = [0, 1, 2_999_999.99, 3e6, 14_999_999, 15e6, 49_999_999, 50e6, 1e8, 4.99e8, 5e8, 1.99e9, 2e9, 1e12]
    vols += [rng.uniform(0, 3e9) for _ in range(300)]
    vip = [[v, F.vip_for_volume(v)] for v in vols]
    fee = []
    for _ in range(300):
        n, mk, lvl = rng.uniform(0, 1e6), rng.random() < 0.5, rng.randint(0, 6)
        fee.append([n, mk, lvl, F.fee(n, mk, lvl)])
    # VipTracker: a random month of daily volume with level queries at day boundaries
    trackers = []
    for seed_daily, fixed in [(0.0, None), (250_000.0, None), (4e6, None), (0.0, 6)]:
        tr = F.VipTracker(seed_daily, fixed)
        ops = []
        t0 = 1_790_000_000_000 // F.DAY_MS * F.DAY_MS
        for d in range(40):
            for _ in range(rng.randint(0, 4)):
                t = t0 + d * F.DAY_MS + rng.randint(0, F.DAY_MS - 1)
                v = rng.uniform(0, 600_000)
                tr.add_volume(t, v)
                ops.append(["add", t, v])
            q = t0 + d * F.DAY_MS + rng.randint(0, F.DAY_MS - 1)
            ops.append(["level", q, tr.level(q)])
        trackers.append({"seed_daily_volume": seed_daily, "fixed_level": fixed, "ops": ops})
    tk = []
    for _ in range(200):
        m = TicketModel(zero_fee_counts=rng.random() < 0.5)
        wv, wz = rng.uniform(0, 5e8), rng.uniform(0, 1e8)
        tk.append([m.zero_fee_counts, wv, wz, m.weekly_tickets(wv, wz)])
    dump("fees", {"vip": vip, "fee": fee, "trackers": trackers, "tickets": tk, "breakeven": TicketModel().breakeven_cost_per_million()})


# -- signals ----------------------------------------------------------------------------


def gen_signals(rng: random.Random):
    filt = []
    for variant in range(6):
        p = StrategyParams(
            tox_mult=rng.choice([2.0, 2.5, 3.5]), tox_pull_ms=rng.choice([1000, 3000]),
            warmup_s=rng.choice([10.0, 60.0]), normal_halflife_s=rng.choice([30.0, 300.0]),
            highvol_mult=rng.choice([1.5, 2.0]), filter_enabled=variant != 5,
        )
        f = ToxicityFilter(p)
        t, mid, events = 1_800_000_000_000, 60_000.0, []
        for k in range(4000):
            t += rng.choice([50, 114, 228, 500, 1000, 3000])
            burst = (k // 400) % 3 == 2
            step = rng.gauss(0, 3e-5 if not burst else 2e-4)
            mid = round(mid * (1 + step), 1) if rng.random() < 0.7 else mid
            f.on_mid(t, mid)
            q = t + rng.choice([0, 1, 500, 2999, 3001])
            s = f.state(q)
            events.append([t, mid, q, s.pulled, s.high_vol, s.activity_bps, s.normal_bps])
        filt.append({"params": {k: getattr(p, k) for k in (
            "tox_window_ms", "tox_mult", "tox_pull_ms", "normal_halflife_s", "activity_floor_bps", "warmup_s",
            "highvol_window_ms", "highvol_mult", "filter_enabled")}, "events": events, "triggers": f.triggers})
    lead = []
    for _ in range(4):
        w = rng.choice([500, 1000, 2000])
        ll = LeadLag(w)
        t, ref, own, ev = 1_800_000_000_000, 100.0, 100.0, []
        for _k in range(3000):
            t += rng.choice([10, 50, 100, 250, 1500])
            if rng.random() < 0.6:
                ref *= 1 + rng.gauss(0, 1e-4)
                ll.on_ref(t, ref)
                ev.append(["ref", t, ref])
            else:
                own += (ref - own) * 0.3
                ll.on_own(t, round(own, 4))
                ev.append(["own", t, round(own, 4)])
            q = t + rng.choice([0, 5, 400])
            ev.append(["gap", q, ll.gap_bps(q)])
        lead.append({"window_ms": w, "events": ev})
    dump("signals", {"filter": filt, "leadlag": lead})


# -- OMS ------------------------------------------------------------------------------------


def tx_json(tx):
    return [tx.kind, tx.market, tx.send_ms, [list(p) for p in tx.places], list(tx.cancels), list(tx.taker) if tx.taker else None]


def gen_oms(rng: random.Random):
    runs = []
    for run in range(5):
        per_min = rng.choice([4, 20, 120])
        rq = rng.choice([1, 2, 3])
        ticks = {"BTC": 1.0, "ETH": 0.1}
        oms = OrderManager(TxBudget(per_min), ticks, rq)
        steps = []
        now = 1_800_000_000_000
        base = {"BTC": 60_000.0, "ETH": 1_700.0}
        for step_i in range(800):
            now += rng.choice([20, 100, 500, 3000, 20_000])
            r = rng.random()
            if r < 0.6:
                mk = rng.choice(["BTC", "ETH"])
                tick = ticks[mk]
                base[mk] = round(base[mk] + rng.choice([-2, -1, 0, 0, 1, 2]) * tick, 1)
                def qt():
                    return None if rng.random() < 0.15 else Quote(round(base[mk] + rng.randint(-4, 4) * tick, 1), rng.choice([0.01, 0.5, 1.0]))
                qs = Quotes(qt(), qt())
                txs = oms.reconcile(now, mk, qs)
                steps.append(["reconcile", now, mk, quotes_json(qs), [tx_json(t) for t in txs]])
            elif r < 0.85 and oms.orders:
                oid = rng.choice(list(oms.orders))
                kind = rng.choice(["ack", "fill", "done"])
                sz = rng.choice([0.005, 0.25, 1.0])
                getattr(oms, f"on_{kind}")(oid, *( [sz] if kind == "fill" else []))
                steps.append([kind, oid, sz if kind == "fill" else None])
            elif r < 0.93:
                txs = oms.cancel_all(now)
                steps.append(["cancel_all", now, [tx_json(t) for t in txs]])
            else:
                mk = rng.choice(["BTC", "ETH"])
                txs = oms.taker(now, mk, rng.choice([1, -1]), rng.choice([0.0, 0.3]))
                steps.append(["taker", now, mk, [tx_json(t) for t in txs]])
            live = sorted([o.oid, o.state, o.remaining] for o in oms.orders.values() if o.state != "done")
            steps[-1].append([oms.tx_count, oms.budget_blocked, live if step_i % 10 == 0 else None])
        runs.append({"per_min": per_min, "requote_ticks": rq, "ticks": ticks, "steps": steps})
    dump("oms", {"runs": runs})


# -- risk ---------------------------------------------------------------------------------


def gen_risk(rng: random.Random):
    cases = []
    for _ in range(400):
        lim = RiskLimits(max_loss_usd=rng.choice([50.0, 200.0]), max_feed_silence_ms=rng.choice([5000, 10_000]),
                         max_mark_index_bps=rng.choice([20.0, 50.0]), max_position_usd=rng.choice([1000.0, 10_000.0]))
        g = RiskGuard(lim)
        seq = []
        t = 1_800_000_000_000
        for _ in range(rng.randint(1, 6)):
            t += rng.randint(100, 20_000)
            args = dict(
                pnl_usd=rng.uniform(-300, 100),
                last_feed_ms={"BTC": t - rng.choice([0, 1000, 9000, 12_000]), "ETH": None if rng.random() < 0.3 else t - rng.randint(0, 6000)},
                mark_index_bps={"BTC": rng.choice([None, rng.uniform(-80, 80)])},
                positions_usd={"BTC": rng.uniform(-12_000, 12_000)},
                venue_connected=rng.random() > 0.05,
            )
            d = g.check(t, **args)
            seq.append([t, args, [d.halt, d.flatten, d.reason]])
        cases.append({"limits": lim.__dict__, "seq": seq})
    dump("risk", {"cases": cases})


# -- sessions -----------------------------------------------------------------------------


def gen_sessions(rng: random.Random):
    cal = load_calendars()["US500USDT"]
    t0 = int(datetime(2026, 1, 1, tzinfo=UTC).timestamp() * 1000)
    t1 = int(datetime(2027, 1, 1, tzinfo=UTC).timestamp() * 1000)
    pts = [rng.randint(t0, t1) for _ in range(6000)]
    # dense around closes, reopens, DST switches and the holiday table
    for day in ("2026-03-08", "2026-11-01", "2026-11-26", "2026-11-27", "2026-12-24", "2026-12-25", "2026-12-31", "2026-11-24"):
        d0 = int(datetime.fromisoformat(day).replace(tzinfo=UTC).timestamp() * 1000)
        pts += [d0 + m * 60_000 + rng.choice([0, 1, 59_999]) for m in range(0, 48 * 60, 7)]
    out = [[t, cal.is_open(t), tradeable(cal, t, 300_000)] for t in sorted(pts)]
    dump("sessions", {"points": out})


# -- full strategy replay -------------------------------------------------------------------


def gen_maker(rng: random.Random):
    ds = generate(replace(POPDEX_BTC_LIKE, duration_s=1500, seed=5))
    md = ds.markets["SYNTH"]
    ref = ds.refs["ref:SYNTH"]
    events = []
    for b in md.books:
        bb = max(p for p, _ in b.bids)
        ba = min(p for p, _ in b.asks)
        events.append([b.obs_ms, 0, "book", bb, ba])
    for t, m in zip(ref.obs_ms.tolist()[::2], ref.mid.tolist()[::2]):
        events.append([t, 1, "ref", m])
    events.sort(key=lambda e: (e[0], e[1]))
    # injected fills (as if notified) so inventory and skew move
    fills = sorted((rng.randint(events[0][0], events[-1][0]), rng.choice([1, -1]), rng.choice([0.0004, 0.002, 0.01])) for _ in range(400))
    stream, fi = [], 0
    for e in events:
        while fi < len(fills) and fills[fi][0] <= e[0]:
            stream.append(["fill", fills[fi][0], fills[fi][1], fills[fi][2]])
            fi += 1
        stream.append([e[2], e[0], *e[3:]])
    results = {}
    for name, p in PRESETS.items():
        s = MakerStrategy(p, {"SYNTH": MarketSpec(1.0, 0.0001, 10.0)}, refs={"SYNTH": "ref:SYNTH"})
        out = []
        for ev in stream:
            kind, t = ev[0], ev[1]
            if kind == "book":
                s.on_book("SYNTH", t, ev[2], ev[3])
            elif kind == "ref":
                s.on_ref("ref:SYNTH", t, ev[2])
            else:
                s.on_fill("SYNTH", ev[2], ev[3])
            if kind != "ref" or p.leadlag_enabled:
                out.append(quotes_json(s.desired(t, "SYNTH")) + [round(s.position("SYNTH"), 12), s.taker_exit_size("SYNTH")])
            else:
                out.append(None)
        results[name] = {"params": p.to_dict(), "out": out}
    dump("maker", {"spec": [1.0, 0.0001, 10.0], "stream": stream, "results": results})


if __name__ == "__main__":
    rng = random.Random(20261124)
    gen_quoting(rng)
    gen_fees(rng)
    gen_signals(rng)
    gen_oms(rng)
    gen_risk(rng)
    gen_sessions(rng)
    gen_maker(rng)
    print("python reference:", SRC, "| max float check:", math.ulp(1.0))
