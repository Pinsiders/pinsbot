//! Market making (`make start btc 10x`, `make stop`): PINS quotes both sides of one market on
//! the user's own PopDEX account, with their balance, until they stop it or it can no longer
//! quote. A service of its own beside the two queues and the limit watcher (`lanes.rs`,
//! `watch.rs`): the command's reply goes through the queues like any trade, the run is handed
//! here, and nothing here ever holds up a trade.
//!
//! How a run quotes:
//! - **Maker only.** Every quote is post-only: it rests on the book and fills only when someone
//!   else trades against it. A run never takes while it quotes, so its quotes can never meet
//!   each other or another PINS user's; PopDEX cancels a post-only order that would trade at
//!   once.
//! - **Small quotes, again and again.** Each quote is `quote_usd` ($100 unless set; the
//!   owner's call on 2026-12-05), or what the balance carries when that is less (the balance
//!   times the leverage over [`MARGIN_ROOM`]: both sides at once). As the balance runs down,
//!   the quotes shrink to fit, down to the market's minimum; the run goes on for as long as
//!   the balance carries one.
//! - **One quote's worth at most.** Flat, it quotes both sides at the touch (a buy at the best
//!   bid, a sell at the best ask). Holding something, it quotes only the side that brings it
//!   back to flat.
//! - **Moves only when behind.** A quote is replaced only when the price has moved away from it
//!   by more than `requote_bps` (a buy under the bid, a sell over the ask), at most once a
//!   check: each move costs PopDEX writes (LIMITS.md).
//! - **Checks** every `check_ms`: the open orders (weight 5), and the history (20) only for
//!   quotes that left them. Background reads and writes, which give way to trades.
//! - **The least risk** (the owner's call on 2026-12-05): when the price jumps more than
//!   `pause_bps` between two checks, it pulls its quotes and waits `pause_ms` (holding
//!   something, it keeps only the way back); what it holds for longer than `max_hold_ms` is
//!   closed at the market, and the run goes on.
//! - **It never stops on its own** (the owner's rule, 2026-12-05): only `make stop` ends a run,
//!   or a balance spent down so far that it can no longer carry one quote (fees and small
//!   losses add up over time; the balance in use at any moment is only its quotes). A refusal
//!   is tried again, later each time. When the user trades the run's market themselves, the
//!   run pulls its quotes for `yield_ms` (their order never meets them) and goes on. Neither
//!   a hold close nor a stop's close trades into the user's own open orders.
//! - **When it ends**, its quotes are cancelled, what it holds is closed with a reduce-only
//!   market order, and a reply says what it did.
//!
//! Runs are kept in a JSON file beside the users store, so a restart or a deploy loses none.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::markets::Market;
use crate::pipeline::{duration_words, price_words, qty_words, signed_usd, with_commas};
use crate::venues::{BUDGET_BUSY, MakerOrder, OrderState, Reduced, Spec, Venue, size};

/// The balance a run needs, in quotes' worth of margin: both sides at once, with room for
/// fees.
pub const MARGIN_ROOM: f64 = 2.2;
/// A refusal puts the next check off by `check_ms` times 2 to the refusals in a row, up to
/// this power (16 checks).
pub const MAX_BACKOFF: u32 = 4;
/// Runs checked at the same time at most.
pub const MAX_PARALLEL: usize = 16;
/// Checks a cancelled quote may stay unseen (PopDEX's history keeps an account's last 50
/// orders in a market) before it is let go.
pub const UNSEEN_CHECKS: u8 = 12;

/// How market making runs (`BOT_MAKER_*`).
#[derive(Debug, Clone)]
pub struct Settings {
    /// `BOT_MAKER`: off until the owner turns it on; `make start` is refused meanwhile.
    pub on: bool,
    /// `BOT_MAKER_MARKET`: the market when the post names none.
    pub market: String,
    /// `BOT_MAKER_QUOTE_USD`: each quote's size in USD (raised to the market's minimum).
    pub quote_usd: f64,
    /// `BOT_MAKER_CHECK_MS`: how often a run looks at its quotes.
    pub check_ms: i64,
    /// `BOT_MAKER_REQUOTE_BPS`: how far behind the price a quote may fall before it moves.
    pub requote_bps: f64,
    /// `BOT_MAKER_PAUSE_BPS`: a move of the price larger than this between two checks pulls
    /// the quotes for `pause_ms`; 0 never.
    pub pause_bps: f64,
    pub pause_ms: i64,
    /// `BOT_MAKER_MAX_HOLD_MIN`: what a run holds longer than this is closed at the market;
    /// 0 never.
    pub max_hold_ms: i64,
    /// How long a run keeps no quotes at all while the user trades its market themselves.
    pub yield_ms: i64,
    /// How often the service looks for runs that are due.
    pub tick: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: false,
            market: "BTC".into(),
            quote_usd: 100.0,
            check_ms: 5_000,
            requote_bps: 5.0,
            pause_bps: 30.0,
            pause_ms: 60_000,
            max_hold_ms: 10 * 60_000,
            yield_ms: 15_000,
            tick: Duration::from_millis(500),
        }
    }
}

/// One quote on the book.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub id: u128,
    /// +1 buy, -1 sell.
    pub side: i8,
    pub qty: f64,
    pub price: f64,
    /// Filled so far, as last read.
    pub filled: f64,
    /// Checks in a row that did not find it (cancelled quotes only).
    #[serde(default)]
    pub unseen: u8,
}

/// One user's market making.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// The post that started it, its author, and who stays out of "Replying to".
    pub post_id: String,
    pub author_id: String,
    pub exclude: Vec<String>,
    pub market: String,
    pub venue: String,
    pub leverage: u32,
    pub started_ms: i64,
    /// The available balance when it started (the loss stop measures against it).
    pub balance_usd: f64,
    /// Each quote's size in USD.
    pub quote_usd: f64,
    /// The market's smallest quote, in USD: the balance must carry at least this.
    #[serde(default)]
    pub min_quote: f64,
    /// The position the account held in the market when it started: what the run holds is the
    /// position less this.
    pub base_qty: f64,
    /// What its fills came to in USD, both sides.
    pub traded_usd: f64,
    /// Orders of its that filled, in full or in part.
    pub fills: u32,
    /// Trading and Builder fees its orders took.
    pub fees_usd: f64,
    /// What it made or lost on the price, on what it bought and sold back (before fees).
    pub price_pnl: f64,
    /// What it holds, signed base quantity, and at what average price.
    pub inventory: f64,
    pub avg_entry: f64,
    pub quotes: Vec<Quote>,
    /// Quotes it cancelled whose last fills are not read yet.
    pub leaving: Vec<Quote>,
    pub next_check_ms: i64,
    /// Refusals in a row, and the last one.
    pub errors: u32,
    pub last_error: Option<String>,
    /// The mid price at the last check, for the jump pause.
    #[serde(default)]
    pub last_mid: f64,
    /// No new quotes before this time (ms since the epoch): the price jumped.
    #[serde(default)]
    pub paused_until_ms: i64,
    /// Since when it holds something (ms since the epoch); None when flat.
    #[serde(default)]
    pub held_since_ms: Option<i64>,
    /// Times it stepped aside and times it closed what it held for too long.
    #[serde(default)]
    pub pauses: u32,
    #[serde(default)]
    pub hold_closes: u32,
    /// No quotes at all before this time: the user is trading the market themselves.
    #[serde(default)]
    pub yield_until_ms: i64,
    /// The user traded the market: what the account held there apart from the run is read
    /// again before it quotes.
    #[serde(default)]
    pub rebase: bool,
}

/// Why a run ended.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    /// `make stop`.
    User,
    /// The balance can no longer carry one quote.
    Spent,
}

/// What one check of a run led to.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Continue,
    End(End),
}

impl Run {
    #[allow(clippy::too_many_arguments)]
    pub fn new(author_id: &str, market: &str, venue: &str, leverage: u32, now_ms: i64, balance_usd: f64, quote_usd: f64, base_qty: f64) -> Self {
        Self {
            post_id: String::new(),
            author_id: author_id.into(),
            exclude: Vec::new(),
            market: market.into(),
            venue: venue.into(),
            leverage,
            started_ms: now_ms,
            balance_usd,
            quote_usd,
            min_quote: 0.0,
            base_qty,
            traded_usd: 0.0,
            fills: 0,
            fees_usd: 0.0,
            price_pnl: 0.0,
            inventory: 0.0,
            avg_entry: 0.0,
            quotes: Vec::new(),
            leaving: Vec::new(),
            next_check_ms: now_ms,
            errors: 0,
            last_error: None,
            last_mid: 0.0,
            paused_until_ms: 0,
            held_since_ms: None,
            pauses: 0,
            hold_closes: 0,
            yield_until_ms: 0,
            rebase: false,
        }
    }

    /// What it made or lost, after fees.
    pub fn net_pnl(&self) -> f64 {
        self.price_pnl - self.fees_usd
    }

    /// A fill of `qty` (unsigned) on `side` at `px`: what it traded, holds, and made.
    pub fn apply_fill(&mut self, side: i8, qty: f64, px: f64) {
        if qty <= 0.0 {
            return;
        }
        let s = f64::from(side);
        self.traded_usd += qty * px;
        if self.inventory == 0.0 || self.inventory.signum() == s {
            let held = self.inventory.abs();
            self.avg_entry = (held * self.avg_entry + qty * px) / (held + qty);
            self.inventory += s * qty;
            return;
        }
        let closing = qty.min(self.inventory.abs());
        self.price_pnl += closing * (px - self.avg_entry) * self.inventory.signum();
        self.inventory += s * closing;
        let rest = qty - closing;
        if rest > 1e-12 {
            self.inventory = s * rest;
            self.avg_entry = px;
        } else if self.inventory.abs() < 1e-12 {
            self.inventory = 0.0;
        }
    }

    /// Lets go of cancelled quotes the venue has not shown for [`UNSEEN_CHECKS`] checks.
    pub fn forget_unseen(&mut self, states: &[OrderState]) {
        for q in &mut self.leaving {
            q.unseen = if states.iter().any(|s| s.id == q.id) { 0 } else { q.unseen.saturating_add(1) };
        }
        let before = self.leaving.len();
        self.leaving.retain(|q| q.unseen <= UNSEEN_CHECKS);
        if self.leaving.len() < before {
            tracing::warn!("market making of {}: {} cancelled quote(s) never showed up again; let go", self.author_id, before - self.leaving.len());
        }
    }

    /// Takes in what the venue says about its quotes: new fills, and the fees of those done.
    pub fn absorb(&mut self, states: &[OrderState]) {
        for st in states {
            let in_quotes = self.quotes.iter().position(|q| q.id == st.id);
            let (list, at) = match (in_quotes, self.leaving.iter().position(|q| q.id == st.id)) {
                (Some(i), _) => (&mut self.quotes, i),
                (None, Some(i)) => (&mut self.leaving, i),
                (None, None) => continue,
            };
            let q = list[at];
            let new = (st.filled - q.filled).max(0.0);
            list[at].filled = st.filled.max(q.filled);
            if !st.live {
                list.remove(at);
            }
            self.apply_fill(q.side, new, q.price);
            if !st.live {
                self.fees_usd += st.fee.unwrap_or(0.0);
                if st.filled > 0.0 {
                    self.fills += 1;
                }
            }
        }
    }

    /// The quotes it should have now, at the touch: both sides when flat, else the side that
    /// brings it back to flat (a full quote when what it holds is under the market's minimum,
    /// which carries it to the other side instead).
    pub fn wanted(&self, bid: f64, ask: f64, spec: &Spec) -> Vec<MakerOrder> {
        if bid <= 0.0 || ask <= 0.0 || bid >= ask {
            return Vec::new();
        }
        let clip = |px: f64| {
            let q = size(self.quote_usd, px, spec.lot).0;
            let least = ((spec.min_notional.max(spec.min_qty * px) / px) / spec.lot - 1e-9).ceil() * spec.lot;
            q.max(least)
        };
        let held = self.inventory;
        if held.abs() < spec.lot / 2.0 {
            return vec![MakerOrder { side: 1, qty: clip(bid), price: bid }, MakerOrder { side: -1, qty: clip(ask), price: ask }];
        }
        let (side, px) = if held > 0.0 { (-1, ask) } else { (1, bid) };
        let back = size(held.abs(), 1.0, spec.lot).0;
        let qty = if back * px + 1e-9 >= spec.min_notional.max(spec.min_qty * px) { back } else { clip(px) };
        vec![MakerOrder { side, qty, price: px }]
    }

    /// What to cancel and what to place to get from its quotes to `wanted`: a quote stays while
    /// it is on the right side, about the right size (exactly, for the way back to flat), and
    /// not behind the price by more than `requote_bps`.
    pub fn plan(&self, wanted: &[MakerOrder], lot: f64, requote_bps: f64) -> (Vec<u128>, Vec<MakerOrder>) {
        let flat = self.inventory.abs() < lot / 2.0;
        let mut left: Vec<MakerOrder> = wanted.to_vec();
        let mut cancel = Vec::new();
        for q in &self.quotes {
            let open = q.qty - q.filled;
            let keep = left.iter().position(|w| {
                let behind = if w.side > 0 { (w.price - q.price) / w.price } else { (q.price - w.price) / w.price };
                let room = if flat { (0.05 * w.qty).max(lot / 2.0) } else { lot / 2.0 };
                w.side == q.side && (w.qty - open).abs() <= room && behind * 10_000.0 <= requote_bps
            });
            match keep {
                Some(i) => {
                    left.remove(i);
                }
                None => cancel.push(q.id),
            }
        }
        (cancel, left)
    }
}

/// One check of a run: what filled, whether it ends, and its quotes moved where they should
/// be. Background work: it waits while trades need the budget, and a read it cannot make now
/// is made on the next check.
pub async fn step(run: &mut Run, venue: &dyn Venue, now_ms: i64, s: &Settings) -> Step {
    let m = Market::new(&run.market);
    run.next_check_ms = now_ms + s.check_ms;
    let spec = match venue.spec(&m) {
        Ok(spec) => spec,
        // the market is not listed right now: looked at again later, never given up
        Err(e) => return refused(run, venue, e, now_ms, s).await,
    };
    if !venue.budget_free() {
        return Step::Continue;
    }
    let ids: Vec<u128> = run.quotes.iter().chain(&run.leaving).map(|q| q.id).collect();
    if !ids.is_empty() {
        match venue.order_states(&m, &ids).await {
            Ok(states) => {
                run.absorb(&states);
                run.forget_unseen(&states);
            }
            Err(e) => {
                tracing::debug!("market making check for {} put off: {e}", run.author_id);
                return Step::Continue;
            }
        }
    }
    // the user traded this market: what the account holds apart from the run, read again
    if run.rebase && now_ms >= run.yield_until_ms {
        match venue.position_qty(&m).await {
            Ok(pos) => {
                run.base_qty = pos - run.inventory;
                run.rebase = false;
            }
            Err(e) => {
                tracing::debug!("market making of {}: position not read yet ({e})", run.author_id);
                return Step::Continue;
            }
        }
    }
    // quotes of the size set now, for a run kept from before a change
    run.quote_usd = run.quote_usd.min(s.quote_usd.max(spec.min_notional));
    run.min_quote = spec.min_notional;
    // no sound price (a crossed or empty book): the quotes stay as they are until there is one
    let Some((bid, ask)) = venue.price(&m).filter(|(b, a)| *b > 0.0 && a > b) else { return Step::Continue };
    let mid = (bid + ask) / 2.0;
    // the price jumped: step aside for a while
    if s.pause_bps > 0.0 && run.last_mid > 0.0 && (mid - run.last_mid).abs() / run.last_mid * 10_000.0 > s.pause_bps {
        run.paused_until_ms = now_ms + s.pause_ms;
        run.pauses += 1;
        tracing::info!(
            "market making of {} on {}: the price jumped {} to {}; quotes pulled for {} s",
            run.author_id,
            run.market,
            run.last_mid,
            mid,
            s.pause_ms / 1000
        );
    }
    run.last_mid = mid;
    let flat = run.inventory.abs() < spec.lot / 2.0;
    run.held_since_ms = if flat { None } else { run.held_since_ms.or(Some(now_ms)) };
    // held too long: closed at the market, so a turn of the price can cost no more
    if s.max_hold_ms > 0 && run.held_since_ms.is_some_and(|since| now_ms - since >= s.max_hold_ms) {
        return close_held(run, venue, &m, now_ms, s).await;
    }
    let mut wanted = run.wanted(bid, ask, &spec);
    // no quotes while the price settles after a jump (holding, the way back stays), and none
    // at all while the user trades this market
    if (flat && now_ms < run.paused_until_ms) || now_ms < run.yield_until_ms {
        wanted.clear();
    }
    let (cancel, place) = run.plan(&wanted, spec.lot, s.requote_bps);
    if cancel.is_empty() && place.is_empty() {
        return Step::Continue;
    }
    match venue.maker_orders(&m, &cancel, &place).await {
        Ok(ids) => {
            let (gone, kept): (Vec<Quote>, Vec<Quote>) = run.quotes.iter().partition(|q| cancel.contains(&q.id));
            run.quotes = kept;
            run.leaving.extend(gone);
            let placed: Vec<Quote> = place
                .iter()
                .zip(ids)
                .filter_map(|(o, id)| id.map(|id| Quote { id, side: o.side, qty: o.qty, price: o.price, filled: 0.0, unseen: 0 }))
                .collect();
            if !place.is_empty() && placed.is_empty() {
                return refused(run, venue, "PopDEX did not take its quotes".into(), now_ms, s).await;
            }
            run.quotes.extend(placed);
            run.errors = 0;
            Step::Continue
        }
        Err(e) if e == BUDGET_BUSY => Step::Continue,
        Err(e) => refused(run, venue, e, now_ms, s).await,
    }
}

/// Closes what a run has held for too long: its quotes cancelled, then a reduce-only market
/// order; the run goes on, flat.
async fn close_held(run: &mut Run, venue: &dyn Venue, m: &Market, now_ms: i64, s: &Settings) -> Step {
    let own: Vec<u128> = run.quotes.iter().chain(&run.leaving).map(|q| q.id).collect();
    // never into the user's own open orders: then the way back stays a quote, and it waits
    match venue.others_open(m, &own).await {
        Ok(false) => {}
        Ok(true) => {
            tracing::info!("market making of {} on {}: held too long, but the user has open orders there; not closed", run.author_id, run.market);
            run.held_since_ms = Some(now_ms);
            return Step::Continue;
        }
        Err(e) => {
            tracing::debug!("market making of {}: open orders not read ({e}); close put off", run.author_id);
            return Step::Continue;
        }
    }
    let ids: Vec<u128> = run.quotes.iter().map(|q| q.id).collect();
    if !ids.is_empty() {
        if let Err(e) = venue.maker_orders(m, &ids, &[]).await {
            return refused(run, venue, e, now_ms, s).await;
        }
        run.leaving.append(&mut run.quotes);
    }
    match venue.reduce_by(m, -run.inventory).await {
        Ok(r) => {
            tracing::info!("market making of {} on {}: held {} too long; closed at {}", run.author_id, run.market, run.inventory, r.px);
            run.apply_fill(if r.qty > 0.0 { 1 } else { -1 }, r.qty.abs(), r.px);
            run.fees_usd += r.fee;
            run.fills += 1;
            run.hold_closes += 1;
            run.held_since_ms = None;
            run.errors = 0;
            Step::Continue
        }
        Err(e) => refused(run, venue, e, now_ms, s).await,
    }
}

/// The largest quote `balance` carries at `leverage`: both sides at once, with room for fees,
/// to the cent.
pub fn quote_fits(balance: f64, leverage: u32) -> f64 {
    (balance * f64::from(leverage.max(1)) / MARGIN_ROOM * 100.0).floor() / 100.0
}

/// A refusal: tried again later each time, never given up. When the balance (its own quotes'
/// margin counted back in) no longer carries the quote, the quote shrinks to what it carries;
/// the run ends only when that is under the market's smallest quote.
async fn refused(run: &mut Run, venue: &dyn Venue, e: String, now_ms: i64, s: &Settings) -> Step {
    run.errors += 1;
    tracing::info!("market making of {} on {}: refused ({} in a row): {e}", run.author_id, run.market, run.errors);
    run.last_error = Some(e);
    let leverage = f64::from(run.leverage.max(1));
    if let Ok(available) = venue.available_usd().await {
        let fits = quote_fits(available + run.quotes.len() as f64 * run.quote_usd / leverage, run.leverage);
        if fits < run.quote_usd {
            if fits < run.min_quote.max(1.0) {
                return Step::End(End::Spent);
            }
            tracing::info!("market making of {} on {}: the balance now carries ${fits} quotes, not ${}", run.author_id, run.market, run.quote_usd);
            run.quote_usd = fits;
            run.next_check_ms = now_ms + s.check_ms;
            return Step::Continue;
        }
    }
    run.next_check_ms = now_ms + s.check_ms * (1 << run.errors.min(MAX_BACKOFF));
    Step::Continue
}

/// Ends a run: its quotes cancelled, their last fills read, what it holds closed with a
/// reduce-only market order. The reply that says what it did.
pub async fn finish(run: &mut Run, venue: &dyn Venue, why: &End, now_ms: i64) -> String {
    let m = Market::new(&run.market);
    let ids: Vec<u128> = run.quotes.iter().map(|q| q.id).collect();
    if !ids.is_empty() {
        // a cancel is never put off for the budget; one more try if it fails
        if let Err(e) = venue.maker_orders(&m, &ids, &[]).await {
            tracing::warn!("market making of {}: cancel failed ({e}); trying again", run.author_id);
            if let Err(e) = venue.maker_orders(&m, &ids, &[]).await {
                tracing::error!("market making of {}: could not cancel its quotes on {}: {e}", run.author_id, run.market);
            }
        }
        run.leaving.append(&mut run.quotes);
    }
    let ids: Vec<u128> = run.leaving.iter().map(|q| q.id).collect();
    if !ids.is_empty()
        && let Ok(states) = venue.order_states(&m, &ids).await
    {
        run.absorb(&states);
    }
    // what it holds, from the position when it can be read (that catches a fill it missed)
    let held = match venue.position_qty(&m).await {
        Ok(pos) => pos - run.base_qty,
        Err(_) => run.inventory,
    };
    let lot = venue.spec(&m).map_or(0.0, |s| s.lot);
    let mut closed = None;
    let mut left = None;
    let own: Vec<u128> = run.leaving.iter().map(|q| q.id).collect();
    // never into the user's own open orders there: then it stays open, and the reply says so
    let theirs = venue.others_open(&m, &own).await.unwrap_or(true);
    if held.abs() >= lot / 2.0 && held != 0.0 && theirs {
        left = Some(held);
    } else if held.abs() >= lot / 2.0 && held != 0.0 {
        match venue.reduce_by(&m, -held).await {
            Ok(r) => {
                run.inventory = held;
                run.apply_fill(if r.qty > 0.0 { 1 } else { -1 }, r.qty.abs(), r.px);
                run.fees_usd += r.fee;
                run.fills += 1;
                closed = Some(r);
                let rest = held + r.qty;
                if rest.abs() >= lot / 2.0 {
                    left = Some(rest);
                }
            }
            Err(e) => {
                tracing::warn!("market making of {}: could not close the {held} {} it holds: {e}", run.author_id, run.market);
                left = Some(held);
            }
        }
    }
    ended_reply(run, why, closed.as_ref(), left, now_ms)
}

/// The reply to `make start`.
pub fn started_reply(run: &Run, notes: &[String], s: &Settings) -> String {
    let mut r = format!(
        "🤖 Market making: {} · {}x\n💵 Quotes: ${} a side, from your ${} balance\n🧾 Maker orders only: buys at the bid, sells at the ask",
        run.market,
        run.leverage,
        with_commas(run.quote_usd, 2),
        with_commas(run.balance_usd, 2)
    );
    let mut guards = vec!["holds one quote at most".to_string()];
    if s.max_hold_ms > 0 {
        guards.push(format!("{} min at most", s.max_hold_ms / 60_000));
    }
    if s.pause_bps > 0.0 {
        guards.push("pauses on jumps".into());
    }
    r.push_str(&format!("\n🛡 {}", sentence_case(&guards.join(", "))));
    for n in notes {
        r.push_str(&format!("\n📝 {n}"));
    }
    r.push_str(&format!("\n🛑 make stop ends it\n🏦 {}", run.venue));
    r
}

/// The first letter in capitals.
fn sentence_case(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The reply when a run ends: why, how long it ran, what it filled, and what it made.
pub fn ended_reply(run: &Run, why: &End, closed: Option<&Reduced>, left: Option<f64>, now_ms: i64) -> String {
    let name = &run.market;
    let mut r = match why {
        End::User => format!("⏹ Market making stopped: {name}"),
        End::Spent => format!("⚪ Market making ended: {name}\n📝 Your balance is spent: it can no longer carry the smallest quote"),
    };
    r.push_str(&format!("\n⏱ Ran {}", duration_words(now_ms - run.started_ms)));
    let fills = if run.fills == 1 { "1 fill".to_string() } else { format!("{} fills", run.fills) };
    r.push_str(&format!("\n🔄 {fills} · ${} traded", with_commas(run.traded_usd, 2)));
    if let Some(c) = closed {
        let verb = if c.qty > 0.0 { "Bought back" } else { "Sold" };
        r.push_str(&format!("\n🎯 {verb} the {} {name} it held at {}", qty_words(c.qty), price_words(c.px)));
    }
    if let Some(q) = left {
        r.push_str(&format!("\n⚠️ {} {name} from it is still open; close {} closes it", qty_words(q), name.to_lowercase()));
    }
    let net = run.net_pnl();
    let trend = if net < 0.0 { "📉" } else { "📈" };
    r.push_str(&format!("\n{trend} PnL: {} after ${} in fees", signed_usd(net), with_commas(run.fees_usd, 2)));
    r.push_str(&format!("\n🏦 {}", run.venue));
    r
}

/// The runs, one per user, kept on disk; and which are being checked now.
pub struct Makers {
    runs: Mutex<HashMap<String, Run>>,
    file: Option<PathBuf>,
    pub settings: Settings,
    /// One turn per user's run: a check, `make stop` and a trade in its market never overlap.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Runs being checked now.
    inflight: Mutex<HashSet<String>>,
    /// Shutting down: no new checks.
    stopping: AtomicBool,
}

impl Makers {
    /// No file: nothing kept (tests).
    pub fn new(settings: Settings) -> Self {
        Self { runs: Mutex::default(), file: None, settings, turns: Mutex::default(), inflight: Mutex::default(), stopping: AtomicBool::new(false) }
    }

    /// The runs kept in `file`, if any (a missing file is none).
    pub fn open(file: &Path, settings: Settings) -> Result<Self, String> {
        let list: Vec<Run> = match std::fs::read(file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let runs = list.into_iter().map(|r| (r.author_id.clone(), r)).collect();
        Ok(Self { runs: Mutex::new(runs), file: Some(file.to_path_buf()), ..Self::new(settings) })
    }

    pub fn len(&self) -> usize {
        self.runs.lock().expect("makers lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, author_id: &str) -> Option<Run> {
        self.runs.lock().expect("makers lock").get(author_id).cloned()
    }

    /// Adds or updates a run.
    pub fn put(&self, run: Run) {
        let mut runs = self.runs.lock().expect("makers lock");
        runs.insert(run.author_id.clone(), run);
        self.save(&runs);
    }

    pub fn remove(&self, author_id: &str) -> Option<Run> {
        let mut runs = self.runs.lock().expect("makers lock");
        let gone = runs.remove(author_id);
        if gone.is_some() {
            self.save(&runs);
        }
        gone
    }

    /// The user's turn: held by a check, a stop, and a trade in the run's market.
    pub fn turn(&self, author_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.turns.lock().expect("turns lock").entry(author_id.to_string()).or_default().clone()
    }

    /// Up to `max` runs due now and not being checked, earliest first, marked as being checked.
    pub fn due(&self, now_ms: i64, max: usize) -> Vec<String> {
        if self.stopping.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let mut inflight = self.inflight.lock().expect("inflight lock");
        let room = max.saturating_sub(inflight.len());
        let mut due: Vec<(i64, String)> = self
            .runs
            .lock()
            .expect("makers lock")
            .values()
            .filter(|r| r.next_check_ms <= now_ms && !inflight.contains(&r.author_id))
            .map(|r| (r.next_check_ms, r.author_id.clone()))
            .collect();
        due.sort();
        let picked: Vec<String> = due.into_iter().take(room).map(|(_, a)| a).collect();
        inflight.extend(picked.iter().cloned());
        picked
    }

    /// A check is over.
    pub fn done(&self, author_id: &str) {
        self.inflight.lock().expect("inflight lock").remove(author_id);
    }

    /// Shutting down: no new checks; whether none is running now.
    pub fn stop_checks(&self) -> bool {
        self.stopping.store(true, Ordering::Relaxed);
        self.inflight.lock().expect("inflight lock").is_empty()
    }

    /// Writes the runs beside the users store, whole, through a temporary file.
    fn save(&self, runs: &HashMap<String, Run>) {
        let Some(file) = &self.file else { return };
        let list: Vec<&Run> = runs.values().collect();
        let tmp = file.with_extension("json.tmp");
        let written = serde_json::to_vec(&list).map_err(|e| e.to_string()).and_then(|b| std::fs::write(&tmp, b).map_err(|e| e.to_string()));
        if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, file).map_err(|e| e.to_string())) {
            tracing::error!("could not save the market making runs ({}): {e}", file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> Spec {
        Spec { quote_key: "BTCUSDT".into(), lot: 0.0001, min_qty: 0.0001, min_notional: 15.0, max_leverage: 100 }
    }

    fn run() -> Run {
        Run::new("ana", "BTC", "PopDEX", 10, 0, 100.0, 450.0, 0.0)
    }

    /// (side, qty, price), to the last place
    fn orders(got: &[MakerOrder], want: &[(i8, f64, f64)]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(g.side == w.0 && (g.qty - w.1).abs() < 1e-9 && (g.price - w.2).abs() < 1e-9, "{got:?} vs {want:?}");
        }
    }

    #[test]
    fn fills_move_what_it_holds_and_what_it_made() {
        let mut r = run();
        r.apply_fill(1, 0.0075, 60_000.0);
        assert_eq!((r.inventory, r.avg_entry, r.traded_usd), (0.0075, 60_000.0, 450.0));
        r.apply_fill(-1, 0.0075, 60_010.0);
        assert!(r.inventory == 0.0 && (r.price_pnl - 0.075).abs() < 1e-9, "{r:?}");
        // through flat to the other side
        r.apply_fill(-1, 0.01, 60_000.0);
        r.apply_fill(1, 0.004, 59_990.0);
        assert!((r.inventory + 0.006).abs() < 1e-12 && r.avg_entry == 60_000.0);
        assert!((r.price_pnl - (0.075 + 0.04)).abs() < 1e-9, "a short gains when the price falls: {}", r.price_pnl);
        r.fees_usd = 0.2;
        assert!((r.net_pnl() - (0.115 - 0.2)).abs() < 1e-9);
    }

    #[test]
    fn flat_it_quotes_both_sides_and_holding_only_the_way_back() {
        let mut r = run();
        orders(&r.wanted(60_000.0, 60_010.0, &spec()), &[(1, 0.0075, 60_000.0), (-1, 0.0074, 60_010.0)]);
        r.inventory = 0.0075;
        orders(&r.wanted(60_000.0, 60_010.0, &spec()), &[(-1, 0.0075, 60_010.0)]);
        // under the minimum: a full quote, through flat
        r.inventory = -0.0002;
        orders(&r.wanted(60_000.0, 60_010.0, &spec()), &[(1, 0.0075, 60_000.0)]);
        assert!(r.wanted(60_000.0, 60_000.0, &spec()).is_empty(), "no quotes on a crossed or empty book");
    }

    #[test]
    fn a_quote_moves_only_when_it_falls_behind() {
        let mut r = run();
        r.quotes = vec![
            Quote { id: 1, side: 1, qty: 0.0075, price: 60_000.0, filled: 0.0, unseen: 0 },
            Quote { id: 2, side: -1, qty: 0.0074, price: 60_010.0, filled: 0.0, unseen: 0 },
        ];
        let at = |bid: f64, ask: f64| r.plan(&r.wanted(bid, ask, &spec()), spec().lot, 5.0);
        let (cancel, place) = at(60_000.0, 60_010.0);
        assert!(cancel.is_empty() && place.is_empty(), "where they should be");
        let (cancel, place) = at(60_020.0, 60_030.0);
        assert!(cancel.is_empty() && place.is_empty(), "behind by 3 bp: kept");
        let (cancel, place) = at(60_060.0, 60_070.0);
        assert_eq!(cancel, vec![1], "the buy is behind by 10 bp; the sell above the ask is ahead");
        orders(&place, &[(1, 0.0074, 60_060.0)]);
        // holding: the buy goes, the sell takes exactly what it holds
        r.inventory = 0.0075;
        let (cancel, place) = r.plan(&r.wanted(60_000.0, 60_010.0, &spec()), spec().lot, 5.0);
        assert_eq!(cancel, vec![1, 2]);
        orders(&place, &[(-1, 0.0075, 60_010.0)]);
    }

    #[test]
    fn what_the_venue_says_is_taken_in_once() {
        let mut r = run();
        r.quotes = vec![Quote { id: 1, side: 1, qty: 0.0075, price: 60_000.0, filled: 0.0, unseen: 0 }];
        r.absorb(&[OrderState { id: 1, filled: 0.003, live: true, fee: None }]);
        assert_eq!((r.inventory, r.quotes[0].filled, r.fills), (0.003, 0.003, 0));
        r.absorb(&[OrderState { id: 1, filled: 0.003, live: true, fee: None }]);
        assert_eq!(r.inventory, 0.003, "the same fill read twice counts once");
        r.leaving = std::mem::take(&mut r.quotes);
        r.absorb(&[OrderState { id: 1, filled: 0.0075, live: false, fee: Some(0.25) }, OrderState { id: 9, filled: 1.0, live: false, fee: Some(9.0) }]);
        assert!((r.inventory - 0.0075).abs() < 1e-12 && r.fills == 1 && r.fees_usd == 0.25 && r.leaving.is_empty(), "{r:?}");
    }

    #[test]
    fn the_replies_one_line_each() {
        let mut r = run();
        assert_eq!(
            started_reply(&r, &[], &Settings::default()),
            "🤖 Market making: BTC · 10x\n💵 Quotes: $450.00 a side, from your $100.00 balance\n🧾 Maker orders only: buys at the bid, sells at the ask\n🛡 Holds one quote at most, 10 min at most, pauses on jumps\n🛑 make stop ends it\n🏦 PopDEX"
        );
        r.fills = 412;
        r.traded_usd = 10_012.4;
        r.fees_usd = 2.1;
        r.price_pnl = 1.11;
        let closed = Reduced { qty: -0.0075, px: 61_240.0, fee: 0.0 };
        assert_eq!(
            ended_reply(&r, &End::User, Some(&closed), None, 2 * 3_600_000 + 14 * 60_000),
            "⏹ Market making stopped: BTC\n⏱ Ran 2 h 14 min\n🔄 412 fills · $10,012.40 traded\n🎯 Sold the 0.0075 BTC it held at 61,240.00\n📉 PnL: -$0.99 after $2.10 in fees\n🏦 PopDEX"
        );
        let text = ended_reply(&r, &End::Spent, None, Some(0.0002), 90_000);
        assert!(
            text.starts_with("⚪ Market making ended: BTC\n📝 Your balance is spent: it can no longer carry the smallest quote\n⏱ Ran 1 min 30 s"),
            "{text}"
        );
        assert_eq!((quote_fits(1_000.0, 1), quote_fits(150.0, 1), quote_fits(150.0, 10), quote_fits(20.0, 1)), (454.54, 68.18, 681.81, 9.09));
        assert!(text.contains("\n⚠️ 0.0002 BTC from it is still open; close btc closes it"), "{text}");
    }

    #[tokio::test]
    async fn what_it_held_too_long_is_closed_but_never_into_the_user_s_own_orders() {
        use crate::command::Exchange;
        use crate::prices::PriceBook;
        use crate::venues::paper::Paper;
        let prices = PriceBook::default();
        let now = bot_popdex::ws::now_ms();
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now);
        let paper = Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(crate::markets::tests::fixture(0.0)), prices.clone(), 1_000.0);
        let s = Settings { on: true, check_ms: 0, max_hold_ms: 1_000, ..Settings::default() };
        let btc = Market::new("BTC");
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 1, now, 1_000.0, 25.0, 0.0);
        assert_eq!(step(&mut r, &paper, now, &s).await, Step::Continue);
        assert_eq!(r.quotes.len(), 2, "{r:?}");
        // someone sells into its bid
        prices.set("BTCUSDT", 59_990.0, 60_000.0, now);
        step(&mut r, &paper, now + 10, &s).await;
        assert!((r.inventory - 0.0004).abs() < 1e-12 && r.held_since_ms == Some(now + 10), "{r:?}");
        // held too long, but the user has an order of their own in BTC: not closed into it
        let Ok(crate::venues::Placed::Resting(mine)) = paper.open_limit(&btc, -1, 50.0, 1, 61_000.0).await else { panic!("a resting limit") };
        step(&mut r, &paper, now + 2_000, &s).await;
        assert!((r.inventory - 0.0004).abs() < 1e-12 && r.hold_closes == 0, "{r:?}");
        // their order gone: closed at the market, and the run goes on, flat
        paper.maker_orders(&btc, &[mine.order_id], &[]).await.unwrap();
        assert_eq!(step(&mut r, &paper, now + 4_000, &s).await, Step::Continue);
        assert!(r.inventory.abs() < 1e-12 && r.hold_closes == 1 && r.fills == 2, "{r:?}");
        assert_eq!(paper.position_qty(&btc).await.unwrap(), 0.0);
    }

    #[test]
    fn the_runs_survive_a_restart() {
        let file = std::env::temp_dir().join(format!("pins-makers-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let m = Makers::open(&file, Settings::default()).unwrap();
        m.put(run());
        m.put(Run { author_id: "bo".into(), next_check_ms: 50, ..run() });
        assert_eq!(m.due(10, 8), vec!["ana".to_string()], "only what is due");
        assert!(m.due(100, 8) == vec!["bo".to_string()], "not one being checked");
        m.done("ana");
        let again = Makers::open(&file, Settings::default()).unwrap();
        assert_eq!((again.len(), again.get("bo").map(|r| r.next_check_ms)), (2, Some(50)));
        assert!(again.remove("ana").is_some());
        assert_eq!(Makers::open(&file, Settings::default()).unwrap().len(), 1);
        assert!(!m.stop_checks(), "bo is still being checked");
        assert!(m.due(100, 8).is_empty(), "no new checks while stopping");
        let _ = std::fs::remove_file(&file);
    }
}
