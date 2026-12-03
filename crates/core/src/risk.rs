//! Kill-switch logic (pure). Feed loss, venue disconnect, loss limit, mark/oracle
//! divergence or a position over the hard cap: cancel everything and flatten. Once
//! tripped it stays tripped until a human resets it.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RiskLimits {
    pub max_loss_usd: f64,
    pub max_feed_silence_ms: i64,
    pub max_mark_index_bps: f64,
    pub max_position_usd: f64,
}

impl Default for RiskLimits {
    fn default() -> Self {
        Self { max_loss_usd: 200.0, max_feed_silence_ms: 10_000, max_mark_index_bps: 50.0, max_position_usd: 10_000.0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RiskDecision {
    pub halt: bool,
    pub flatten: bool,
    pub reason: String,
}

impl RiskDecision {
    pub fn ok() -> Self {
        Self { halt: false, flatten: false, reason: String::new() }
    }
}

#[derive(Debug, Clone)]
pub struct RiskGuard {
    pub limits: RiskLimits,
    pub tripped: Option<RiskDecision>,
    pub trip_ms: Option<i64>,
}

impl RiskGuard {
    pub fn new(limits: RiskLimits) -> Self {
        Self { limits, tripped: None, trip_ms: None }
    }

    /// Inputs are ordered (market, value) pairs; checks run in that order.
    pub fn check(
        &mut self,
        t_ms: i64,
        pnl_usd: f64,
        last_feed_ms: &[(&str, Option<i64>)],
        mark_index_bps: &[(&str, Option<f64>)],
        positions_usd: &[(&str, f64)],
        venue_connected: bool,
    ) -> RiskDecision {
        if let Some(d) = &self.tripped {
            return d.clone();
        }
        let l = self.limits;
        let mut reason: Option<String> = None;
        if pnl_usd <= -l.max_loss_usd {
            reason = Some(format!("loss limit: pnl {pnl_usd:.2}"));
        } else if !venue_connected {
            reason = Some("venue disconnected".to_string());
        } else {
            for &(mk, t_last) in last_feed_ms {
                if let Some(t_last) = t_last
                    && t_ms - t_last > l.max_feed_silence_ms
                {
                    reason = Some(format!("feed silent: {mk} {} ms", t_ms - t_last));
                    break;
                }
            }
            for &(mk, div) in mark_index_bps {
                if reason.is_none()
                    && let Some(div) = div
                    && div.abs() > l.max_mark_index_bps
                {
                    reason = Some(format!("mark/index divergence: {mk} {div:.1} bps"));
                }
            }
            for &(mk, q) in positions_usd {
                if reason.is_none() && q.abs() > l.max_position_usd {
                    reason = Some(format!("position limit: {mk} {q:.0} USD"));
                }
            }
        }
        match reason {
            None => RiskDecision::ok(),
            Some(r) => {
                let d = RiskDecision { halt: true, flatten: true, reason: r };
                self.tripped = Some(d.clone());
                self.trip_ms = Some(t_ms);
                d
            }
        }
    }

    pub fn reset(&mut self) {
        self.tripped = None;
        self.trip_ms = None;
    }
}
