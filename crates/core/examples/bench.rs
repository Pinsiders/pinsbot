//! Decision latency: replays the parity market stream with the Pinmaker v1 preset and
//! times each observation plus `desired()` call. Run: cargo run --release --example bench
use std::collections::HashMap;
use std::time::Instant;

use pinmaker_core::{MakerStrategy, MarketSpec, StrategyParams};

fn main() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors/maker.json");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let stream = v["stream"].as_array().unwrap();
    let spec = MarketSpec { tick: 1.0, lot: 0.0001, min_notional: 10.0 };
    let refs = HashMap::from([("SYNTH".to_string(), "ref:SYNTH".to_string())]);
    let mut s = MakerStrategy::new(StrategyParams::pinmaker_v1(), &[("SYNTH", spec)], HashMap::new(), HashMap::new(), refs);
    let events: Vec<(&str, i64, f64, f64)> = stream
        .iter()
        .map(|e| (e[0].as_str().unwrap(), e[1].as_i64().unwrap(), e[2].as_f64().unwrap(), e.get(3).and_then(|x| x.as_f64()).unwrap_or(0.0)))
        .collect();
    let mut lat = Vec::with_capacity(events.len());
    let mut quoted = 0usize;
    for _round in 0..20 {
        for &(k, t, a, b) in &events {
            let t0 = Instant::now();
            match k {
                "book" => s.on_book("SYNTH", t, a, b),
                "ref" => s.on_ref("ref:SYNTH", t, a),
                _ => s.on_fill("SYNTH", a as i8, b),
            }
            let q = s.desired(t, "SYNTH");
            lat.push(t0.elapsed().as_nanos() as u64);
            quoted += usize::from(q.bid.is_some() || q.ask.is_some());
        }
    }
    lat.sort_unstable();
    let pct = |p: f64| lat[((lat.len() as f64 * p) as usize).min(lat.len() - 1)];
    println!(
        "{} decisions: p50 {} ns, p99 {} ns, max {} ns ({} quoted)",
        lat.len(),
        pct(0.50),
        pct(0.99),
        lat[lat.len() - 1],
        quoted
    );
}
