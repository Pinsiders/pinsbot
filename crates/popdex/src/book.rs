//! L2 book rebuilt from PopDEX's conflated `books` deltas, cross-checked against
//! independent `books5` snapshots (no sequence numbers exist; validated in Phase 1).
//! Prices are exact integer keys (1e-8 units), so levels never drift through floats.

use std::collections::BTreeMap;

const PX_SCALE: f64 = 1e8;

/// "7256.9" -> 725_690_000_000. Exact for up to 8 decimals.
pub fn price_key(s: &str) -> Option<i64> {
    let s = s.trim();
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    if frac.len() > 8 || int.is_empty() && frac.is_empty() {
        return None;
    }
    let int: i64 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let frac_val: i64 = if frac.is_empty() { 0 } else { format!("{frac:0<8}").parse().ok()? };
    int.checked_mul(100_000_000)?.checked_add(frac_val)
}

pub fn key_to_px(k: i64) -> f64 {
    k as f64 / PX_SCALE
}

pub type Level = (i64, f64);

#[derive(Debug, Default, Clone)]
pub struct L2Book {
    bids: BTreeMap<i64, f64>,
    asks: BTreeMap<i64, f64>,
    pub block: Option<u64>,
    pub valid: bool,
}

impl L2Book {
    pub fn reset(&mut self) {
        self.bids.clear();
        self.asks.clear();
        self.block = None;
        self.valid = false;
    }

    pub fn apply_snapshot(&mut self, bids: &[Level], asks: &[Level], block: Option<u64>) {
        self.bids = bids.iter().filter(|(_, s)| *s > 0.0).copied().collect();
        self.asks = asks.iter().filter(|(_, s)| *s > 0.0).copied().collect();
        self.block = block;
        self.valid = true;
    }

    /// Upsert levels; size 0 removes. Ignored until a snapshot arrives.
    pub fn apply_delta(&mut self, bids: &[Level], asks: &[Level], block: Option<u64>) {
        if !self.valid {
            return;
        }
        for (side, levels) in [(&mut self.bids, bids), (&mut self.asks, asks)] {
            for &(p, s) in levels {
                if s > 0.0 {
                    side.insert(p, s);
                } else {
                    side.remove(&p);
                }
            }
        }
        if block.is_some() {
            self.block = block;
        }
    }

    pub fn best_bid(&self) -> Option<(f64, f64)> {
        self.bids.iter().next_back().map(|(&k, &s)| (key_to_px(k), s))
    }

    pub fn best_ask(&self) -> Option<(f64, f64)> {
        self.asks.iter().next().map(|(&k, &s)| (key_to_px(k), s))
    }

    pub fn is_crossed(&self) -> bool {
        matches!((self.bids.keys().next_back(), self.asks.keys().next()), (Some(b), Some(a)) if b >= a)
    }

    pub fn top(&self, n: usize) -> (Vec<Level>, Vec<Level>) {
        (
            self.bids.iter().rev().take(n).map(|(&k, &s)| (k, s)).collect(),
            self.asks.iter().take(n).map(|(&k, &s)| (k, s)).collect(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Match,
    Skipped,
    Transient,
    Desync,
}

/// A desync is confirmed only if mismatches persist for N checks and T ms (deltas and
/// books5 travel on separate channels, so one-off timing skew is harmless).
#[derive(Debug, Clone)]
pub struct BookConsistency {
    confirm_checks: u32,
    confirm_ms: i64,
    mismatches: u32,
    first_mismatch_ms: Option<i64>,
}

impl Default for BookConsistency {
    fn default() -> Self {
        Self { confirm_checks: 2, confirm_ms: 1000, mismatches: 0, first_mismatch_ms: None }
    }
}

impl BookConsistency {
    pub fn reset(&mut self) {
        self.mismatches = 0;
        self.first_mismatch_ms = None;
    }

    pub fn check(&mut self, book: &L2Book, snap_bids: &[Level], snap_asks: &[Level], snap_block: Option<u64>, now_ms: i64) -> Verdict {
        if !book.valid {
            return Verdict::Skipped;
        }
        if let (Some(sb), Some(bb)) = (snap_block, book.block)
            && sb < bb
        {
            return Verdict::Skipped;
        }
        let n = snap_bids.len().max(snap_asks.len());
        let (bids, asks) = book.top(n);
        let same = |a: &[Level], b: &[Level]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0 && (x.1 - y.1).abs() <= 1e-12 + 1e-9 * x.1.abs());
        if same(&bids, snap_bids) && same(&asks, snap_asks) {
            self.reset();
            return Verdict::Match;
        }
        self.mismatches += 1;
        let first = *self.first_mismatch_ms.get_or_insert(now_ms);
        if self.mismatches >= self.confirm_checks && now_ms - first >= self.confirm_ms {
            self.reset();
            return Verdict::Desync;
        }
        Verdict::Transient
    }
}
