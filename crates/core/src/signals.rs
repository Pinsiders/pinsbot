//! Causal signal estimators. Every value at time t uses only inputs with time <= t.

use std::collections::VecDeque;

use crate::params::StrategyParams;

/// Sum of absolute mid moves (bps) over a trailing window.
#[derive(Debug, Clone)]
pub struct ActivityTracker {
    window_ms: i64,
    moves: VecDeque<(i64, f64)>,
    sum: f64,
    last_mid: Option<f64>,
}

impl ActivityTracker {
    pub fn new(window_ms: i64) -> Self {
        Self { window_ms, moves: VecDeque::new(), sum: 0.0, last_mid: None }
    }

    pub fn on_mid(&mut self, t_ms: i64, mid: f64) {
        if let Some(last) = self.last_mid
            && mid != last
        {
            let mv = (mid / last).ln().abs() * 1e4;
            self.moves.push_back((t_ms, mv));
            self.sum += mv;
        }
        self.last_mid = Some(mid);
        self.evict(t_ms);
    }

    fn evict(&mut self, t_ms: i64) {
        let cutoff = t_ms - self.window_ms;
        while let Some(&(t, mv)) = self.moves.front() {
            if t > cutoff {
                break;
            }
            self.sum -= mv;
            self.moves.pop_front();
        }
        if self.moves.is_empty() {
            self.sum = 0.0; // avoid float drift
        }
    }

    pub fn value(&mut self, t_ms: i64) -> f64 {
        self.evict(t_ms);
        self.sum.max(0.0)
    }
}

/// EWMA with time-based decay (half-life in seconds).
#[derive(Debug, Clone)]
pub struct TimeEwma {
    tau_ms: f64,
    pub value: Option<f64>,
    t: Option<i64>,
}

impl TimeEwma {
    pub fn new(halflife_s: f64) -> Self {
        Self { tau_ms: halflife_s * 1000.0 / std::f64::consts::LN_2, value: None, t: None }
    }

    pub fn update(&mut self, t_ms: i64, x: f64) {
        let (Some(v), Some(t0)) = (self.value, self.t) else {
            self.value = Some(x);
            self.t = Some(t_ms);
            return;
        };
        let dt = t_ms - t0;
        if dt <= 0 {
            return;
        }
        let a = 1.0 - (-(dt as f64) / self.tau_ms).exp();
        self.value = Some(v + a * (x - v));
        self.t = Some(t_ms);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FilterState {
    pub pulled: bool,
    pub high_vol: bool,
    pub activity_bps: f64,
    pub normal_bps: Option<f64>,
}

/// v1 filter: pull all quotes for `tox_pull_ms` when 2 s activity exceeds `tox_mult` x
/// normal; flag the high-vol regime from 30 s activity.
#[derive(Debug, Clone)]
pub struct ToxicityFilter {
    filter_enabled: bool,
    tox_mult: f64,
    tox_pull_ms: i64,
    activity_floor_bps: f64,
    warmup_ms: f64,
    highvol_mult: f64,
    short: ActivityTracker,
    long: ActivityTracker,
    normal_short: TimeEwma,
    normal_long: TimeEwma,
    first_t: Option<i64>,
    pub pull_until: i64,
    next_sample: i64,
    pub triggers: u64,
}

const SAMPLE_MS: i64 = 1_000;

impl ToxicityFilter {
    pub fn new(p: &StrategyParams) -> Self {
        Self {
            filter_enabled: p.filter_enabled,
            tox_mult: p.tox_mult,
            tox_pull_ms: p.tox_pull_ms,
            activity_floor_bps: p.activity_floor_bps,
            warmup_ms: p.warmup_s * 1000.0,
            highvol_mult: p.highvol_mult,
            short: ActivityTracker::new(p.tox_window_ms),
            long: ActivityTracker::new(p.highvol_window_ms),
            normal_short: TimeEwma::new(p.normal_halflife_s),
            normal_long: TimeEwma::new(p.normal_halflife_s),
            first_t: None,
            pull_until: -1,
            next_sample: 0,
            triggers: 0,
        }
    }

    fn normal(&self, long: bool) -> Option<f64> {
        let e = if long { &self.normal_long } else { &self.normal_short };
        e.value.map(|v| v.max(self.activity_floor_bps))
    }

    fn warm(&self, t_ms: i64) -> bool {
        self.first_t.is_some_and(|f| ((t_ms - f) as f64) >= self.warmup_ms)
    }

    pub fn on_mid(&mut self, t_ms: i64, mid: f64) {
        if self.first_t.is_none() {
            self.first_t = Some(t_ms);
            self.next_sample = t_ms + SAMPLE_MS;
        }
        // Feed "normal" with activity *before* this move, sampled once per second.
        if t_ms >= self.next_sample {
            let s = self.short.value(t_ms);
            let l = self.long.value(t_ms);
            self.normal_short.update(t_ms, s);
            self.normal_long.update(t_ms, l);
            self.next_sample = t_ms + SAMPLE_MS;
        }
        self.short.on_mid(t_ms, mid);
        self.long.on_mid(t_ms, mid);
        if !self.filter_enabled || !self.warm(t_ms) {
            return;
        }
        if let Some(n) = self.normal(false)
            && self.short.value(t_ms) > self.tox_mult * n
        {
            if t_ms >= self.pull_until {
                self.triggers += 1;
            }
            self.pull_until = t_ms + self.tox_pull_ms;
        }
    }

    pub fn state(&mut self, t_ms: i64) -> FilterState {
        let a = self.short.value(t_ms);
        let n = self.normal(false);
        if !self.filter_enabled || !self.warm(t_ms) {
            return FilterState { pulled: false, high_vol: false, activity_bps: a, normal_bps: n };
        }
        let high_vol = match self.normal(true) {
            Some(nl) => self.long.value(t_ms) > self.highvol_mult * nl,
            None => false,
        };
        FilterState { pulled: t_ms < self.pull_until, high_vol, activity_bps: a, normal_bps: n }
    }
}

/// Reference-venue return minus own-venue return over a trailing window (bps).
/// Positive: the reference rose and PopDEX has not caught up, so our ask is stale.
#[derive(Debug, Clone)]
pub struct LeadLag {
    window_ms: i64,
    reference: VecDeque<(i64, f64)>,
    own: VecDeque<(i64, f64)>,
}

impl LeadLag {
    pub fn new(window_ms: i64) -> Self {
        Self { window_ms, reference: VecDeque::new(), own: VecDeque::new() }
    }

    fn push(dq: &mut VecDeque<(i64, f64)>, t_ms: i64, mid: f64, window_ms: i64) {
        dq.push_back((t_ms, mid));
        // keep one point at or before the window start as the anchor
        while dq.len() >= 2 && dq[1].0 <= t_ms - window_ms {
            dq.pop_front();
        }
    }

    pub fn on_ref(&mut self, t_ms: i64, mid: f64) {
        Self::push(&mut self.reference, t_ms, mid, self.window_ms);
    }

    pub fn on_own(&mut self, t_ms: i64, mid: f64) {
        Self::push(&mut self.own, t_ms, mid, self.window_ms);
    }

    fn ret(dq: &VecDeque<(i64, f64)>, t_ms: i64, window_ms: i64) -> Option<f64> {
        let first = dq.front()?;
        if first.0 > t_ms - window_ms {
            return None; // not enough history yet
        }
        let mut anchor = first.1;
        for &(ts, m) in dq {
            if ts <= t_ms - window_ms {
                anchor = m;
            } else {
                break;
            }
        }
        let latest = dq.back()?.1;
        Some((latest / anchor - 1.0) * 1e4)
    }

    pub fn gap_bps(&self, t_ms: i64) -> Option<f64> {
        let r = Self::ret(&self.reference, t_ms, self.window_ms)?;
        let o = Self::ret(&self.own, t_ms, self.window_ms)?;
        Some(r - o)
    }
}
