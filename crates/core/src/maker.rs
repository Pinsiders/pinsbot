//! Maker strategy: venue-agnostic, deterministic. Shared by backtest, paper and live.
//!
//! The host feeds observations in time order through the `on_*` methods and asks for
//! `desired(t, market)`. The strategy never sees venue truth, only what the host has
//! observed, including its own fills (delayed).

use std::collections::{BTreeMap, HashMap};

use crate::params::StrategyParams;
use crate::quoting::{QuoteInputs, Quotes, compute_quotes};
use crate::signals::{LeadLag, TimeEwma, ToxicityFilter};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarketSpec {
    pub tick: f64,
    pub lot: f64,
    pub min_notional: f64,
}

/// Whether a market may be quoted at a time (sessions). Absent = always open.
pub type Tradeable = Box<dyn Fn(i64) -> bool + Send + Sync>;

#[derive(Debug, Clone)]
struct MarketState {
    spec: MarketSpec,
    filt: ToxicityFilter,
    half_spread: TimeEwma,
    leadlag: Option<LeadLag>,
    best_bid: Option<f64>,
    best_ask: Option<f64>,
    last_book_ms: Option<i64>,
    position: f64,
}

pub struct MakerStrategy {
    pub params: StrategyParams,
    pairs: HashMap<String, String>,
    refs: HashMap<String, String>,
    tradeable: HashMap<String, Tradeable>,
    markets: BTreeMap<String, MarketState>,
    ref_subscribers: HashMap<String, Vec<String>>,
}

impl MakerStrategy {
    pub fn new(
        params: StrategyParams,
        specs: &[(&str, MarketSpec)],
        tradeable: HashMap<String, Tradeable>,
        pairs: HashMap<String, String>,
        refs: HashMap<String, String>,
    ) -> Self {
        let markets = specs
            .iter()
            .map(|&(mk, spec)| {
                let leadlag = (params.leadlag_enabled && refs.contains_key(mk)).then(|| LeadLag::new(params.leadlag_window_ms));
                let st = MarketState {
                    spec,
                    filt: ToxicityFilter::new(&params),
                    half_spread: TimeEwma::new(params.half_spread_halflife_s),
                    leadlag,
                    best_bid: None,
                    best_ask: None,
                    last_book_ms: None,
                    position: 0.0,
                };
                (mk.to_string(), st)
            })
            .collect::<BTreeMap<_, _>>();
        let mut ref_subscribers: HashMap<String, Vec<String>> = HashMap::new();
        for (mk, key) in &refs {
            if markets.contains_key(mk) {
                ref_subscribers.entry(key.clone()).or_default().push(mk.clone());
            }
        }
        Self { params, pairs, refs, tradeable, markets, ref_subscribers }
    }

    // -- observations -----------------------------------------------------------------

    pub fn on_book(&mut self, market: &str, t_ms: i64, best_bid: f64, best_ask: f64) {
        let Some(s) = self.markets.get_mut(market) else { return };
        if best_bid >= best_ask {
            return; // crossed or locked view: ignore, keep the previous one
        }
        let changed = Some(best_bid) != s.best_bid || Some(best_ask) != s.best_ask;
        s.best_bid = Some(best_bid);
        s.best_ask = Some(best_ask);
        s.last_book_ms = Some(t_ms);
        s.half_spread.update(t_ms, (best_ask - best_bid) / 2.0);
        if changed {
            let mid = (best_bid + best_ask) / 2.0;
            s.filt.on_mid(t_ms, mid);
            if let Some(ll) = s.leadlag.as_mut() {
                ll.on_own(t_ms, mid);
            }
        }
    }

    pub fn on_ref(&mut self, key: &str, t_ms: i64, mid: f64) {
        let Some(subs) = self.ref_subscribers.get(key) else { return };
        for mk in subs {
            if let Some(ll) = self.markets.get_mut(mk).and_then(|s| s.leadlag.as_mut()) {
                ll.on_ref(t_ms, mid);
            }
        }
    }

    /// `side`: +1 bought, -1 sold.
    pub fn on_fill(&mut self, market: &str, side: i8, size: f64) {
        if let Some(s) = self.markets.get_mut(market) {
            s.position += f64::from(side) * size;
        }
    }

    // -- views -------------------------------------------------------------------------

    pub fn position(&self, market: &str) -> f64 {
        self.markets.get(market).map_or(0.0, |s| s.position)
    }

    pub fn mid(&self, market: &str) -> Option<f64> {
        let s = self.markets.get(market)?;
        Some((s.best_bid? + s.best_ask?) / 2.0)
    }

    pub fn position_usd(&self, market: &str) -> f64 {
        match (self.markets.get(market), self.mid(market)) {
            (Some(s), Some(mid)) => s.position * mid,
            _ => 0.0,
        }
    }

    pub fn last_book_ms(&self, market: &str) -> Option<i64> {
        self.markets.get(market)?.last_book_ms
    }

    pub fn filter_triggers(&self, market: &str) -> u64 {
        self.markets.get(market).map_or(0, |s| s.filt.triggers)
    }

    pub fn markets(&self) -> impl Iterator<Item = &str> {
        self.markets.keys().map(String::as_str)
    }

    pub fn reference_of(&self, market: &str) -> Option<&str> {
        self.refs.get(market).map(String::as_str)
    }

    // -- decisions ---------------------------------------------------------------------

    pub fn desired(&mut self, t_ms: i64, market: &str) -> Quotes {
        let q_usd = self.position_usd(market);
        let other_usd = self
            .pairs
            .get(market)
            .filter(|o| self.markets.contains_key(*o))
            .map(|o| self.position_usd(o));
        let open = self.tradeable.get(market).is_none_or(|f| f(t_ms));
        let p = &self.params;
        let Some(s) = self.markets.get_mut(market) else { return Quotes::none() };
        let (Some(bb), Some(ba)) = (s.best_bid, s.best_ask) else { return Quotes::none() };
        if !open {
            return Quotes::none();
        }
        let fs = s.filt.state(t_ms);
        if fs.pulled {
            return Quotes::none();
        }
        let (mut pull_bid, mut pull_ask) = (false, false);
        if let Some(gap) = s.leadlag.as_ref().and_then(|ll| ll.gap_bps(t_ms)) {
            pull_ask = gap > p.leadlag_bps; // reference rallied: our ask is stale
            pull_bid = gap < -p.leadlag_bps;
        }
        let q_eff = q_usd + other_usd.map_or(0.0, |o| p.cross_skew_w * o);
        let half_spread = s.half_spread.value.filter(|v| *v != 0.0).unwrap_or((ba - bb) / 2.0);
        compute_quotes(
            p,
            &QuoteInputs {
                best_bid: bb,
                best_ask: ba,
                tick: s.spec.tick,
                lot: s.spec.lot,
                min_notional: s.spec.min_notional,
                half_spread,
                position: s.position,
                q_eff_usd: q_eff,
                high_vol: fs.high_vol,
                pull_bid,
                pull_ask,
            },
        )
    }

    /// Naive baseline only: signed size to dump with a taker when |q| >= qmax.
    pub fn taker_exit_size(&self, market: &str) -> f64 {
        if !self.params.taker_exit {
            return 0.0;
        }
        if self.position_usd(market).abs() >= self.params.qmax_usd {
            return -self.position(market);
        }
        0.0
    }
}
