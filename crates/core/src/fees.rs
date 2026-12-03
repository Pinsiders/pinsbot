//! PopDEX fee schedule and VIP tier progression (verified live 2026-11-23).

use std::collections::HashMap;

/// (min 14-day volume in USD, maker rate, taker rate)
pub const VIP_TIERS: [(f64, f64, f64); 7] = [
    (0.0, 0.000_10, 0.000_32),
    (3e6, 0.000_08, 0.000_30),
    (15e6, 0.000_04, 0.000_28),
    (50e6, 0.0, 0.000_24),
    (100e6, 0.0, 0.000_22),
    (500e6, 0.0, 0.000_20),
    (2e9, -0.000_01, 0.000_18),
];

pub const DAY_MS: i64 = 86_400_000;

pub fn vip_for_volume(volume_14d: f64) -> usize {
    let mut level = 0;
    for (i, (threshold, _, _)) in VIP_TIERS.iter().enumerate() {
        if volume_14d >= *threshold {
            level = i;
        }
    }
    level
}

pub fn maker_rate(level: usize) -> f64 {
    VIP_TIERS[level].1
}

pub fn taker_rate(level: usize) -> f64 {
    VIP_TIERS[level].2
}

/// Fee in USD for one fill (negative = rebate).
pub fn fee(notional: f64, is_maker: bool, level: usize) -> f64 {
    notional * if is_maker { maker_rate(level) } else { taker_rate(level) }
}

/// Rolling 14-day volume to VIP level, frozen for each UTC day.
#[derive(Debug, Clone)]
pub struct VipTracker {
    pub seed_daily_volume: f64,
    pub fixed_level: Option<usize>,
    daily: HashMap<i64, f64>,
    level_day: Option<i64>,
    level: usize,
}

impl VipTracker {
    pub fn new(seed_daily_volume: f64, fixed_level: Option<usize>) -> Self {
        Self { seed_daily_volume, fixed_level, daily: HashMap::new(), level_day: None, level: 0 }
    }

    pub fn add_volume(&mut self, t_ms: i64, notional: f64) {
        *self.daily.entry(t_ms.div_euclid(DAY_MS)).or_insert(0.0) += notional;
    }

    pub fn volume_14d(&self, day: i64) -> f64 {
        (day - 14..day).fold(0.0, |acc, d| acc + self.daily.get(&d).copied().unwrap_or(self.seed_daily_volume))
    }

    pub fn level(&mut self, t_ms: i64) -> usize {
        if let Some(l) = self.fixed_level {
            return l;
        }
        let day = t_ms.div_euclid(DAY_MS);
        if self.level_day != Some(day) {
            self.level = vip_for_volume(self.volume_14d(day));
            self.level_day = Some(day);
        }
        self.level
    }
}
