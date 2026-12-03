//! Parity with the Python reference (popdex-maker/strategy), via golden vectors written
//! by tools/gen_vectors.py. Prices, sizes, levels, states and transactions must match
//! exactly; values that pass through ln/exp may differ by at most 1e-12 relative.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use pinmaker_core::fees::{self, VipTracker};
use pinmaker_core::maker::{MakerStrategy, MarketSpec};
use pinmaker_core::num::{ceil_to, floor_to};
use pinmaker_core::oms::{OrderManager, Tx, TxBudget};
use pinmaker_core::params::StrategyParams;
use pinmaker_core::quoting::{Quote, QuoteInputs, Quotes, compute_quotes};
use pinmaker_core::risk::{RiskGuard, RiskLimits};
use pinmaker_core::sessions::us_index_2026;
use pinmaker_core::signals::{LeadLag, ToxicityFilter};
use pinmaker_core::tickets::TicketModel;
use serde_json::Value;

fn load(name: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors").join(format!("{name}.json"));
    serde_json::from_str(&fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p:?}: {e}"))).unwrap()
}

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

fn i(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("not an integer: {v}"))
}

fn close(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= 1e-12 * a.abs().max(b.abs()).max(1.0)
}

fn opt_close(a: Option<f64>, b: &Value) -> bool {
    match (a, b.as_f64()) {
        (None, None) => b.is_null(),
        (Some(x), Some(y)) => close(x, y),
        _ => false,
    }
}

fn quote_json(q: Option<Quote>) -> Value {
    q.map_or(Value::Null, |q| serde_json::json!([q.px, q.sz]))
}

fn quotes_eq(q: &Quotes, v: &Value) -> bool {
    quote_json(q.bid) == v[0] && quote_json(q.ask) == v[1]
}

/// Collects mismatches and fails with the first few, so one run shows the pattern.
struct Check {
    name: &'static str,
    total: usize,
    bad: Vec<String>,
}

impl Check {
    fn new(name: &'static str) -> Self {
        Self { name, total: 0, bad: vec![] }
    }
    fn eq(&mut self, ok: bool, what: impl FnOnce() -> String) {
        self.total += 1;
        if !ok {
            self.bad.push(what());
        }
    }
    fn done(self) {
        assert!(self.total > 0, "{}: no cases checked", self.name);
        assert!(
            self.bad.is_empty(),
            "{}: {} of {} mismatches, first: {:#?}",
            self.name,
            self.bad.len(),
            self.total,
            &self.bad[..self.bad.len().min(5)]
        );
        println!("{}: {} checks identical", self.name, self.total);
    }
}

#[test]
fn quoting_matches_python() {
    let v = load("quoting");
    let mut c = Check::new("quoting");
    for case in v["cases"].as_array().unwrap() {
        let p: StrategyParams = serde_json::from_value(case["params"].clone()).unwrap();
        let x: QuoteInputs = serde_json::from_value(case["inputs"].clone()).unwrap();
        let q = compute_quotes(&p, &x);
        c.eq(quotes_eq(&q, &case["out"]), || format!("{x:?} {p:?}: got {q:?}, want {}", case["out"]));
    }
    for r in v["rounding"].as_array().unwrap() {
        let (x, s) = (f(&r[0]), f(&r[1]));
        c.eq(floor_to(x, s) == f(&r[2]) && ceil_to(x, s) == f(&r[3]), || format!("round {x} step {s}: {r}"));
    }
    c.done();
}

#[test]
fn fees_and_tickets_match_python() {
    let v = load("fees");
    let mut c = Check::new("fees");
    for r in v["vip"].as_array().unwrap() {
        c.eq(fees::vip_for_volume(f(&r[0])) as i64 == i(&r[1]), || format!("vip {r}"));
    }
    for r in v["fee"].as_array().unwrap() {
        let got = fees::fee(f(&r[0]), r[1].as_bool().unwrap(), i(&r[2]) as usize);
        c.eq(got == f(&r[3]), || format!("fee {r}: got {got}"));
    }
    for tr in v["trackers"].as_array().unwrap() {
        let fixed = tr["fixed_level"].as_u64().map(|l| l as usize);
        let mut t = VipTracker::new(f(&tr["seed_daily_volume"]), fixed);
        for op in tr["ops"].as_array().unwrap() {
            match op[0].as_str().unwrap() {
                "add" => t.add_volume(i(&op[1]), f(&op[2])),
                _ => {
                    let got = t.level(i(&op[1]));
                    c.eq(got as i64 == i(&op[2]), || format!("tracker level {op}: got {got}"));
                }
            }
        }
    }
    for r in v["tickets"].as_array().unwrap() {
        let m = TicketModel { zero_fee_counts: r[0].as_bool().unwrap(), ..TicketModel::default() };
        let got = m.weekly_tickets(f(&r[1]), f(&r[2]));
        c.eq(got == f(&r[3]), || format!("tickets {r}: got {got}"));
    }
    c.eq(TicketModel::default().breakeven_cost_per_million() == f(&v["breakeven"]), || "breakeven".into());
    c.done();
}

#[test]
fn toxicity_filter_and_leadlag_match_python() {
    let v = load("signals");
    let mut c = Check::new("signals");
    for run in v["filter"].as_array().unwrap() {
        let p: StrategyParams = serde_json::from_value(run["params"].clone()).unwrap();
        let mut filt = ToxicityFilter::new(&p);
        for e in run["events"].as_array().unwrap() {
            filt.on_mid(i(&e[0]), f(&e[1]));
            let s = filt.state(i(&e[2]));
            let ok = s.pulled == e[3].as_bool().unwrap()
                && s.high_vol == e[4].as_bool().unwrap()
                && close(s.activity_bps, f(&e[5]))
                && opt_close(s.normal_bps, &e[6]);
            c.eq(ok, || format!("filter {e}: got {s:?}"));
        }
        c.eq(filt.triggers as i64 == i(&run["triggers"]), || format!("triggers {} vs {}", filt.triggers, run["triggers"]));
    }
    for run in v["leadlag"].as_array().unwrap() {
        let mut ll = LeadLag::new(i(&run["window_ms"]));
        for e in run["events"].as_array().unwrap() {
            match e[0].as_str().unwrap() {
                "ref" => ll.on_ref(i(&e[1]), f(&e[2])),
                "own" => ll.on_own(i(&e[1]), f(&e[2])),
                _ => {
                    let got = ll.gap_bps(i(&e[1]));
                    c.eq(opt_close(got, &e[2]), || format!("gap {e}: got {got:?}"));
                }
            }
        }
    }
    c.done();
}

fn tx_json(tx: &Tx) -> Value {
    serde_json::json!([
        tx.kind.as_str(),
        tx.market,
        tx.send_ms,
        tx.places.iter().map(|&(o, s, p, z)| serde_json::json!([o, s, p, z])).collect::<Vec<_>>(),
        tx.cancels,
        tx.taker.map(|(s, z)| serde_json::json!([s, z])),
    ])
}

#[test]
fn order_manager_matches_python() {
    let v = load("oms");
    let mut c = Check::new("oms");
    for run in v["runs"].as_array().unwrap() {
        let ticks: HashMap<String, f64> =
            run["ticks"].as_object().unwrap().iter().map(|(k, t)| (k.clone(), f(t))).collect();
        let mut oms = OrderManager::new(TxBudget::new(i(&run["per_min"]) as usize), ticks, i(&run["requote_ticks"]) as u32);
        for step in run["steps"].as_array().unwrap() {
            let s = step.as_array().unwrap();
            let state = s.last().unwrap();
            let txs = match s[0].as_str().unwrap() {
                "reconcile" => {
                    let q = Quotes {
                        bid: s[3][0].as_array().map(|a| Quote { px: f(&a[0]), sz: f(&a[1]) }),
                        ask: s[3][1].as_array().map(|a| Quote { px: f(&a[0]), sz: f(&a[1]) }),
                    };
                    Some((oms.reconcile(i(&s[1]), s[2].as_str().unwrap(), &q), &s[4]))
                }
                "cancel_all" => Some((oms.cancel_all(i(&s[1])), &s[2])),
                "taker" => {
                    // the reference recorded side and size only inside the transaction
                    let want = &s[3];
                    let (side, size) = want
                        .as_array()
                        .and_then(|a| a.first())
                        .map_or((1, 0.0), |tx| (i(&tx[5][0]) as i8, f(&tx[5][1])));
                    Some((oms.taker(i(&s[1]), s[2].as_str().unwrap(), side, size), want))
                }
                "ack" => {
                    oms.on_ack(s[1].as_u64().unwrap());
                    None
                }
                "fill" => {
                    oms.on_fill(s[1].as_u64().unwrap(), f(&s[2]));
                    None
                }
                _ => {
                    oms.on_done(s[1].as_u64().unwrap());
                    None
                }
            };
            if let Some((txs, want)) = txs {
                let got = Value::Array(txs.iter().map(tx_json).collect());
                c.eq(&got == want, || format!("step {step}: got {got}"));
            }
            c.eq(oms.tx_count as i64 == i(&state[0]) && oms.budget_blocked as i64 == i(&state[1]), || {
                format!("counters after {step}: {} {}", oms.tx_count, oms.budget_blocked)
            });
            if let Some(live) = state[2].as_array() {
                let got: Vec<Value> = oms
                    .open_orders()
                    .map(|o| serde_json::json!([o.oid, o.state.as_str(), o.remaining]))
                    .collect();
                c.eq(&got == live, || format!("orders after {step}: got {got:?}"));
            }
        }
    }
    c.done();
}

#[test]
fn kill_switch_matches_python() {
    let v = load("risk");
    let mut c = Check::new("risk");
    for case in v["cases"].as_array().unwrap() {
        let l = &case["limits"];
        let mut g = RiskGuard::new(RiskLimits {
            max_loss_usd: f(&l["max_loss_usd"]),
            max_feed_silence_ms: i(&l["max_feed_silence_ms"]),
            max_mark_index_bps: f(&l["max_mark_index_bps"]),
            max_position_usd: f(&l["max_position_usd"]),
        });
        for step in case["seq"].as_array().unwrap() {
            let a = &step[1];
            let feeds: Vec<(&str, Option<i64>)> =
                a["last_feed_ms"].as_object().unwrap().iter().map(|(k, v)| (k.as_str(), v.as_i64())).collect();
            let divs: Vec<(&str, Option<f64>)> =
                a["mark_index_bps"].as_object().unwrap().iter().map(|(k, v)| (k.as_str(), v.as_f64())).collect();
            let pos: Vec<(&str, f64)> =
                a["positions_usd"].as_object().unwrap().iter().map(|(k, v)| (k.as_str(), f(v))).collect();
            let d = g.check(i(&step[0]), f(&a["pnl_usd"]), &feeds, &divs, &pos, a["venue_connected"].as_bool().unwrap());
            let want = &step[2];
            let ok = d.halt == want[0].as_bool().unwrap()
                && d.flatten == want[1].as_bool().unwrap()
                && d.reason == want[2].as_str().unwrap();
            c.eq(ok, || format!("{step}: got {d:?}"));
        }
    }
    c.done();
}

#[test]
fn sessions_match_python() {
    let v = load("sessions");
    let cal = us_index_2026();
    let mut c = Check::new("sessions");
    for p in v["points"].as_array().unwrap() {
        let t = i(&p[0]);
        let ok = cal.is_open(t) == p[1].as_bool().unwrap() && cal.tradeable(t, 300_000) == p[2].as_bool().unwrap();
        c.eq(ok, || format!("{p}: open {} tradeable {}", cal.is_open(t), cal.tradeable(t, 300_000)));
    }
    c.done();
}

#[test]
fn full_strategy_replay_matches_python() {
    let v = load("maker");
    let spec = MarketSpec { tick: f(&v["spec"][0]), lot: f(&v["spec"][1]), min_notional: f(&v["spec"][2]) };
    let stream = v["stream"].as_array().unwrap();
    let mut c = Check::new("maker");
    for (name, res) in v["results"].as_object().unwrap() {
        let p: StrategyParams = serde_json::from_value(res["params"].clone()).unwrap();
        let refs = HashMap::from([("SYNTH".to_string(), "ref:SYNTH".to_string())]);
        let mut s = MakerStrategy::new(p.clone(), &[("SYNTH", spec)], HashMap::new(), HashMap::new(), refs);
        for (ev, want) in stream.iter().zip(res["out"].as_array().unwrap()) {
            let t = i(&ev[1]);
            match ev[0].as_str().unwrap() {
                "book" => s.on_book("SYNTH", t, f(&ev[2]), f(&ev[3])),
                "ref" => s.on_ref("ref:SYNTH", t, f(&ev[2])),
                _ => s.on_fill("SYNTH", i(&ev[2]) as i8, f(&ev[3])),
            }
            if want.is_null() {
                continue;
            }
            let q = s.desired(t, "SYNTH");
            let ok = quotes_eq(&q, want)
                && close(s.position("SYNTH"), f(&want[2]))
                && close(s.taker_exit_size("SYNTH"), f(&want[3]));
            c.eq(ok, || format!("{name} at {ev}: got {q:?} pos {}, want {want}", s.position("SYNTH")));
        }
    }
    c.done();
}
