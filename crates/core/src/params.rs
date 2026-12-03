//! Strategy parameters (spec v1). Field names and defaults match the Python reference.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StrategyParams {
    // quoting
    pub mult: f64,
    pub half_spread_halflife_s: f64,
    pub min_half_spread_ticks: f64,
    pub order_usd: f64,
    pub requote_ticks: u32,
    // inventory
    pub qmax_usd: f64,
    pub skew_k: f64,
    pub cross_skew_w: f64,
    // toxicity filter
    pub filter_enabled: bool,
    pub tox_window_ms: i64,
    pub tox_mult: f64,
    pub tox_pull_ms: i64,
    pub normal_halflife_s: f64,
    pub activity_floor_bps: f64,
    pub warmup_s: f64,
    pub highvol_window_ms: i64,
    pub highvol_mult: f64,
    pub highvol_widen: f64,
    // lead-lag
    pub leadlag_enabled: bool,
    pub leadlag_window_ms: i64,
    pub leadlag_bps: f64,
    // exits
    pub taker_exit: bool,
    // RWA sessions
    pub session_buffer_s: f64,
}

impl Default for StrategyParams {
    fn default() -> Self {
        Self {
            mult: 1.0,
            half_spread_halflife_s: 10.0,
            min_half_spread_ticks: 0.5,
            order_usd: 250.0,
            requote_ticks: 1,
            qmax_usd: 2_000.0,
            skew_k: 0.8,
            cross_skew_w: 0.0,
            filter_enabled: true,
            tox_window_ms: 2_000,
            tox_mult: 2.5,
            tox_pull_ms: 3_000,
            normal_halflife_s: 300.0,
            activity_floor_bps: 0.5,
            warmup_s: 60.0,
            highvol_window_ms: 30_000,
            highvol_mult: 1.5,
            highvol_widen: 1.6,
            leadlag_enabled: false,
            leadlag_window_ms: 1_000,
            leadlag_bps: 1.5,
            taker_exit: false,
            session_buffer_s: 300.0,
        }
    }
}

impl StrategyParams {
    /// Baseline from the spec: quote at the touch, dump inventory with a taker.
    pub fn naive() -> Self {
        Self { mult: 1.0, skew_k: 0.0, filter_enabled: false, taker_exit: true, ..Self::default() }
    }
    pub fn skew() -> Self {
        Self { skew_k: 0.8, filter_enabled: false, ..Self::default() }
    }
    pub fn skew_filter() -> Self {
        Self { skew_k: 0.8, filter_enabled: true, ..Self::default() }
    }
    pub fn skew_filter_leadlag() -> Self {
        Self { skew_k: 0.8, filter_enabled: true, leadlag_enabled: true, ..Self::default() }
    }
    /// What Pinmaker v1 ships with, from the Phase 2 backtests: skew, 3-tick requote
    /// hysteresis, no own-mid filter (it cut volume without lowering cost), lead-lag
    /// pull on, $25 quotes.
    pub fn pinmaker_v1() -> Self {
        Self {
            skew_k: 0.8,
            requote_ticks: 3,
            filter_enabled: false,
            leadlag_enabled: true,
            order_usd: 25.0,
            ..Self::default()
        }
    }
}
