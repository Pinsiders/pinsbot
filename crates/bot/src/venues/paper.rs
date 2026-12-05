//! Paper execution for any venue: simulated fills at that venue's live touch, with margin
//! taken from a simulated balance. Nothing is signed or sent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::{Entry, Fill, LimitState, Placed, Pnl, Resting, Spec, Specs, Venue, check_notional, size};
use crate::command::Exchange;
use crate::markets::Market;
use crate::prices::PriceBook;

#[derive(Debug, Clone, Copy, Default)]
struct PaperPos {
    qty: f64,
    entry: f64,
    margin: f64,
}

/// A paper limit order on the book.
#[derive(Debug, Clone)]
struct PaperOrder {
    id: u128,
    market: Market,
    side: i8,
    usd: f64,
    leverage: u32,
    price: f64,
    closing: bool,
}

#[derive(Debug)]
struct PaperBook {
    available: f64,
    positions: HashMap<Market, PaperPos>,
    /// Limit orders on the book, and how the finished ones ended.
    resting: Vec<PaperOrder>,
    finished: HashMap<u128, LimitState>,
    next_id: u128,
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
        let book = PaperBook { available: balance_usd, positions: HashMap::new(), resting: Vec::new(), finished: HashMap::new(), next_id: 1 };
        Self { label, exchange, specs, prices, book: Mutex::new(book) }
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
        self.open_at(m, side, usd, leverage, px)
    }

    async fn close(&self, m: &Market) -> Result<Fill, String> {
        let spec = self.specs.spec(m)?;
        let side = {
            let b = self.book.lock().expect("paper lock");
            if b.positions.get(m).is_some_and(|p| p.qty > 0.0) { -1 } else { 1 }
        };
        let px = self.touch(&spec, side)?;
        self.close_at(m, px)
    }

    fn price(&self, m: &Market) -> Option<(f64, f64)> {
        let spec = self.specs.spec(m).ok()?;
        Some((self.touch(&spec, -1).ok()?, self.touch(&spec, 1).ok()?))
    }

    async fn open_limit(&self, m: &Market, side: i8, usd: f64, leverage: u32, price: f64) -> Result<Placed, String> {
        let spec = self.specs.spec(m)?;
        let touch = self.touch(&spec, side)?;
        // a limit through the price fills at once, at the better price
        if (side > 0 && price >= touch) || (side < 0 && price <= touch) {
            return self.open_at(m, side, usd, leverage, touch).map(Placed::Filled);
        }
        let (qty, notional) = size(usd, price, spec.lot);
        check_notional(notional, &spec, price, m.name())?;
        let mut b = self.book.lock().expect("paper lock");
        let id = b.next_id;
        b.next_id += 1;
        b.resting.push(PaperOrder { id, market: m.clone(), side, usd, leverage, price, closing: false });
        let placed_at_ms = bot_popdex::ws::now_ms();
        Ok(Placed::Resting(Resting { order_id: id, qty: f64::from(side) * qty, price, placed_at_ms, closing: false, leverage: Some(leverage), entry: None }))
    }

    async fn close_limit(&self, m: &Market, price: f64) -> Result<Placed, String> {
        let spec = self.specs.spec(m)?;
        let mut b = self.book.lock().expect("paper lock");
        let pos = b.positions.get(m).copied().unwrap_or_default();
        if pos.qty.abs() < spec.lot / 2.0 {
            return Err(format!("there is no open {} position", m.name()));
        }
        let side: i8 = if pos.qty > 0.0 { -1 } else { 1 };
        let touch = self.touch(&spec, side)?;
        if (side > 0 && price >= touch) || (side < 0 && price <= touch) {
            drop(b);
            return self.close_at(m, touch).map(Placed::Filled);
        }
        let id = b.next_id;
        b.next_id += 1;
        b.resting.push(PaperOrder { id, market: m.clone(), side, usd: 0.0, leverage: 1, price, closing: true });
        let entry = Entry { qty: pos.qty, avg_open: pos.entry, open_fee: 0.0, leverage: 0.0, margin: pos.margin };
        let placed_at_ms = bot_popdex::ws::now_ms();
        Ok(Placed::Resting(Resting { order_id: id, qty: -pos.qty, price, placed_at_ms, closing: true, leverage: None, entry: Some(entry) }))
    }

    async fn cancel_all(&self, m: &Market) -> Result<(), String> {
        let mut b = self.book.lock().expect("paper lock");
        let (gone, kept): (Vec<PaperOrder>, Vec<PaperOrder>) = std::mem::take(&mut b.resting).into_iter().partition(|o| o.market == *m);
        b.resting = kept;
        for o in gone {
            b.finished.insert(o.id, LimitState::Cancelled { reason: "UserRequest".into(), filled: None });
        }
        Ok(())
    }

    /// Fills the resting orders the price has reached, then lists the rest.
    async fn open_order_ids(&self) -> Result<Vec<u128>, String> {
        let resting = self.book.lock().expect("paper lock").resting.clone();
        let mut open = Vec::new();
        for o in resting {
            let Ok(spec) = self.specs.spec(&o.market) else { continue };
            let Ok(touch) = self.touch(&spec, o.side) else {
                open.push(o.id);
                continue;
            };
            if !((o.side > 0 && touch <= o.price) || (o.side < 0 && touch >= o.price)) {
                open.push(o.id);
                continue;
            }
            let done = if o.closing { self.close_at(&o.market, o.price) } else { self.open_at(&o.market, o.side, o.usd, o.leverage, o.price) };
            let mut b = self.book.lock().expect("paper lock");
            b.resting.retain(|r| r.id != o.id);
            let state = match done {
                Ok(f) => LimitState::Filled(f),
                Err(e) => LimitState::Cancelled { reason: e, filled: None },
            };
            b.finished.insert(o.id, state);
        }
        Ok(open)
    }

    async fn limit_outcome(&self, _m: &Market, r: &Resting) -> Result<LimitState, String> {
        let b = self.book.lock().expect("paper lock");
        if b.resting.iter().any(|o| o.id == r.order_id) {
            return Ok(LimitState::Open);
        }
        b.finished.get(&r.order_id).cloned().ok_or_else(|| "no such paper order".into())
    }
}

impl Paper {
    /// An open filled at `px`.
    fn open_at(&self, m: &Market, side: i8, usd: f64, leverage: u32, px: f64) -> Result<Fill, String> {
        let spec = self.specs.spec(m)?;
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

    /// A close of the whole position filled at `px`.
    fn close_at(&self, m: &Market, px: f64) -> Result<Fill, String> {
        let spec = self.specs.spec(m)?;
        let mut b = self.book.lock().expect("paper lock");
        let pos = b.positions.get(m).copied().unwrap_or_default();
        if pos.qty.abs() < spec.lot / 2.0 {
            return Err(format!("there is no open {} position", m.name()));
        }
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
