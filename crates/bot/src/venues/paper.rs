//! Paper execution for any venue: simulated fills at that venue's live touch, with margin
//! taken from a simulated balance. Nothing is signed or sent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::{Fill, Pnl, Spec, Specs, Venue, check_notional, size};
use crate::command::Exchange;
use crate::markets::Market;
use crate::prices::PriceBook;

#[derive(Debug, Clone, Copy, Default)]
struct PaperPos {
    qty: f64,
    entry: f64,
    margin: f64,
}

#[derive(Debug)]
struct PaperBook {
    available: f64,
    positions: HashMap<Market, PaperPos>,
}

pub struct Paper {
    label: &'static str,
    exchange: Exchange,
    specs: Arc<dyn Specs>,
    prices: PriceBook,
    book: Mutex<PaperBook>,
}

impl Paper {
    pub fn new(label: &'static str, exchange: Exchange, specs: Arc<dyn Specs>, prices: PriceBook, balance_usd: f64) -> Self {
        Self { label, exchange, specs, prices, book: Mutex::new(PaperBook { available: balance_usd, positions: HashMap::new() }) }
    }

    fn touch(&self, spec: &Spec, side: i8) -> Result<f64, String> {
        Ok(self.prices.quote(&spec.quote_key, bot_popdex::ws::now_ms())?.touch(side))
    }
}

#[async_trait]
impl Venue for Paper {
    fn label(&self) -> &'static str {
        self.label
    }

    fn exchange(&self) -> Exchange {
        self.exchange
    }

    fn spec(&self, m: &Market) -> Result<Spec, String> {
        self.specs.spec(m)
    }

    async fn available_usd(&self) -> Result<f64, String> {
        Ok(self.book.lock().expect("paper lock").available)
    }

    async fn open(&self, m: &Market, side: i8, usd: f64, leverage: u32) -> Result<Fill, String> {
        let spec = self.specs.spec(m)?;
        let px = self.touch(&spec, side)?;
        let (qty, notional) = size(usd, px, spec.lot);
        check_notional(notional, &spec, px, m.name())?;
        let mut b = self.book.lock().expect("paper lock");
        let available = b.available;
        let pos = b.positions.entry(m.clone()).or_default();
        let s = f64::from(side);
        let (mut released, mut pnl, mut new_margin) = (0.0, 0.0, 0.0);
        if pos.qty.abs() < spec.lot / 2.0 || pos.qty.signum() == s {
            new_margin = notional / f64::from(leverage);
            if new_margin > available + 1e-9 {
                return Err(format!("${new_margin:.2} of margin is needed and ${available:.2} is available"));
            }
            let total = pos.qty.abs() + qty;
            pos.entry = (pos.qty.abs() * pos.entry + qty * px) / total;
            pos.qty += s * qty;
            pos.margin += new_margin;
        } else {
            // an opposite order reduces the position first, then opens the rest
            let closing = qty.min(pos.qty.abs());
            pnl = closing * (px - pos.entry) * pos.qty.signum();
            released = pos.margin * closing / pos.qty.abs();
            pos.margin -= released;
            pos.qty += s * closing;
            let rest = qty - closing;
            if rest > spec.lot / 2.0 {
                new_margin = rest * px / f64::from(leverage);
                if new_margin > available + released + pnl + 1e-9 {
                    return Err("not enough available balance for the rest of the order".into());
                }
                *pos = PaperPos { qty: s * rest, entry: px, margin: new_margin };
            }
        }
        b.available += released + pnl - new_margin;
        Ok(Fill { qty: s * qty, px, confirmed: true, filled_at_ms: Some(bot_popdex::ws::now_ms()), ..Fill::default() })
    }

    async fn close(&self, m: &Market) -> Result<Fill, String> {
        let spec = self.specs.spec(m)?;
        let mut b = self.book.lock().expect("paper lock");
        let pos = b.positions.get(m).copied().unwrap_or_default();
        if pos.qty.abs() < spec.lot / 2.0 {
            return Err(format!("there is no open {} position", m.name()));
        }
        let side: i8 = if pos.qty > 0.0 { -1 } else { 1 };
        let px = self.touch(&spec, side)?;
        let made = pos.qty * (px - pos.entry);
        b.available += pos.margin + made;
        b.positions.remove(m);
        let pnl = Pnl { usd: made, roe_pct: (pos.margin > 0.0).then(|| made / pos.margin * 100.0) };
        Ok(Fill { qty: -pos.qty, px, confirmed: true, filled_at_ms: Some(bot_popdex::ws::now_ms()), pnl: Some(pnl), ..Fill::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bot_popdex::ws::now_ms;

    fn markets() -> Arc<dyn Specs> {
        // PopDEX's own $10 minimum
        Arc::new(crate::markets::tests::fixture(0.0))
    }

    #[tokio::test]
    async fn paper_opens_nets_and_closes_against_its_balance() {
        let prices = PriceBook::default();
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now_ms());
        let v = Paper::new("PopDEX paper", Exchange::PopDex, markets(), prices.clone(), 100.0);
        let f = v.open(&Market::new("BTC"), 1, 300.0, 5).await.unwrap();
        assert!((f.qty - 0.0049).abs() < 1e-12 && f.px == 60_010.0, "{f:?}");
        let avail = v.available_usd().await.unwrap();
        assert!((avail - (100.0 - 0.0049 * 60_010.0 / 5.0)).abs() < 1e-6, "{avail}");
        assert!(v.open(&Market::new("BTC"), 1, 5.0, 1).await.unwrap_err().contains("the smallest BTC trade is $10"));
        prices.set("BTCUSDT", 61_000.0, 61_010.0, now_ms());
        let c = v.close(&Market::new("BTC")).await.unwrap();
        assert!((c.qty + 0.0049).abs() < 1e-12 && c.px == 61_000.0);
        let after = v.available_usd().await.unwrap();
        assert!((after - (100.0 + 0.0049 * (61_000.0 - 60_010.0))).abs() < 1e-6, "{after}");
        assert!(v.close(&Market::new("BTC")).await.unwrap_err().contains("no open BTC position"));
        assert!(v.open(&Market::new("BTC"), -1, 10_000.0, 2).await.unwrap_err().contains("margin is needed"));
    }

    #[tokio::test]
    async fn a_stale_price_refuses_the_order() {
        let prices = PriceBook::default();
        prices.set("ETHUSDT", 3_000.0, 3_001.0, now_ms() - 60_000);
        let v = Paper::new("PopDEX paper", Exchange::PopDex, markets(), prices, 100.0);
        assert!(v.open(&Market::new("ETH"), 1, 50.0, 1).await.unwrap_err().contains("stale"));
    }
}
