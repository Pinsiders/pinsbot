//! MegaPop ticket estimate: one ticket per $30k of notional, 10k per address per week.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TicketModel {
    pub usd_per_ticket: f64,
    pub weekly_cap: u32,
    pub ev_per_ticket_usd: f64,
    /// Whether 0%-fee maker fills (VIP 3 to 5) earn tickets. Unknown, so off by default.
    pub zero_fee_counts: bool,
}

impl Default for TicketModel {
    fn default() -> Self {
        Self { usd_per_ticket: 30_000.0, weekly_cap: 10_000, ev_per_ticket_usd: 1.25, zero_fee_counts: false }
    }
}

impl TicketModel {
    pub fn weekly_tickets(&self, weekly_volume: f64, weekly_zero_fee_volume: f64) -> f64 {
        let counted = if self.zero_fee_counts { weekly_volume } else { weekly_volume - weekly_zero_fee_volume };
        f64::from(self.weekly_cap).min(counted.max(0.0) / self.usd_per_ticket)
    }

    pub fn breakeven_cost_per_million(&self) -> f64 {
        self.ev_per_ticket_usd * 1e6 / self.usd_per_ticket
    }
}
