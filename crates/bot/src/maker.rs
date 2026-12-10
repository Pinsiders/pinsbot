//! Market making, DMM (`make start`, `make stop`): PINS quotes both sides of five markets on
//! the user's own PopDEX account at 10x, with small orders, until they stop it or the balance
//! can no longer carry one. A service of its own beside the two queues and the limit watcher
//! (`lanes.rs`, `watch.rs`): the command's reply goes through the queues like any trade, the
//! run is handed here, and nothing here ever holds up a trade.
//!
//! A run is one leg per market (`BOT_MAKER_MARKETS`: BTC, ETH, gold, the S&P 500 and the
//! Nasdaq 100 unless set; Vesper's four and gold, the owner's call on 2026-12-09), each leg a
//! [`Run`] of its own, kept and checked apart (key `author/market`) and ended together.
//!
//! How a leg quotes (the owner's goals: fast fills, the least risk, a low cost per $1M):
//! - **Maker only.** Every quote is post-only: it rests on the book and fills only when someone
//!   else trades against it, so a run's quotes can never meet each other or another PINS
//!   user's. PopDEX runs post-only orders first in a block and cancels before takers.
//! - **Small quotes, again and again.** Each quote is `quote_usd` ($25, the owner's call on
//!   2026-12-09), or what the balance carries across the legs when that is less; as the
//!   balance runs down the quotes shrink, down to the market's minimum, and they grow back
//!   when it comes back. A refusal measures the whole run's balance, every leg's margin counted
//!   back in, never one leg's alone.
//! - **Priced from the outside price** (`signals.rs`). PopDEX's book follows outside prices
//!   with a lag (about 1.4 s on BTC); a quote left at the old price is what a taker picks off.
//!   With a fair price, a quote joins the touch only when the touch is on the safe side of fair
//!   (a buy at or under it, a sell at or over it, by `edge_bps` and what that side's fills have
//!   been losing); otherwise it stands behind, at fair. A quote that has become too keen is
//!   cancelled at once. Without a fair price (a feed down) it quotes at the touch.
//! - **One quote's worth at most, and out fast.** Flat, it quotes both sides. Holding
//!   something, only the way back to flat, at the touch, never under fair for a sell or over
//!   it for a buy. When fair says the touch will run through what it holds by more than a
//!   taker's cost (`taker_exit_bps`), it closes at once with a reduce-only market order: a
//!   held position loses more the longer it is held into a move.
//! - **Learns which side is toxic.** Each fill is scored 5 s later against the fair price; a
//!   side whose fills keep losing stands further back, by what they lose.
//! - **Fast.** Each leg looks every `check_ms` (1 s) at prices pushed over WebSockets (no
//!   reads), and at once when its fair price moves by `wake_bps`. Its fills come pushed too,
//!   for up to ten wallets per IP; otherwise, and every 15 s besides, it reads its orders
//!   (open orders, weight 5; history, 20, only for quotes that left them).
//! - **The least risk** (the owner's call on 2026-12-05): a jump of more than `pause_bps`
//!   between two checks pulls the quotes for `pause_ms` (holding, the way back stays); what is
//!   held for longer than `max_hold_ms` is closed at the market, and the leg goes on.
//! - **It never stops on its own** (the owner's rule, 2026-12-05): only `make stop` ends a run,
//!   or a balance spent so far that it can no longer carry one quote. A refusal is tried again,
//!   later each time. When the user trades a market themselves, that leg pulls its quotes for
//!   `yield_ms` and goes on. Neither a close nor a stop's close trades into the user's own
//!   open orders.
//! - **When it ends**, every leg's quotes are cancelled, what each holds is closed with a
//!   reduce-only market order, and one reply says what the run did, however many legs end at
//!   once. A leg closes only what its own fills hold, never more than the account holds on that
//!   side: the user's own trades in the market stay theirs, and a close of theirs that took the
//!   leg's part leaves the leg flat, while a trade of theirs that opens leaves the leg's part
//!   its own (on PopDEX it only nets). Beside a position of theirs the other way, what a
//!   reduce-only order cannot close is left to the way back. A leg whose account cannot be used for a while is kept and
//!   tried again, never dropped with its quotes on the book.
//! - **The weight budget**: when trades need PopDEX's weight, new quotes wait; a quote that has
//!   become a risk (keener than wanted, on a side no longer wanted, a way back past flat) is
//!   cancelled anyway.
//!
//! Legs are kept in a JSON file beside the users store, so a restart or a deploy loses none.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::markets::Market;
use crate::pipeline::{duration_words, qty_words, signed_usd, with_commas};
use crate::signals::{Fair, Push, Signals};
use crate::venues::{BUDGET_BUSY, MakerOrder, OrderState, Reduced, Spec, Venue, size};

/// The balance a leg needs, in quotes' worth of margin: both sides at once, with room for
/// fees.
pub const MARGIN_ROOM: f64 = 2.2;
/// A refusal puts the next check off by `check_ms` times 2 to the refusals in a row, up to
/// this power.
pub const MAX_BACKOFF: u32 = 4;
/// Legs checked at the same time at most.
pub const MAX_PARALLEL: usize = 32;
/// A fast exit the user's own open orders kept from closing (or a read of them that failed) is
/// looked at again after this long, not on every check: each look is a read of the open orders.
pub const EXIT_RETRY_MS: i64 = 5_000;
/// A leg whose account cannot be used now (still loading after a restart, an approval that
/// lapsed) is looked at again after this long; it is kept, never dropped.
pub const ACCOUNT_RETRY_MS: i64 = 60_000;
/// Reads a cancelled quote may stay unseen (PopDEX's history keeps an account's last 50 orders
/// in a market) before it is let go.
pub const UNSEEN_CHECKS: u8 = 12;
/// A fill is scored this long after it.
pub const MARKOUT_MS: i64 = 5_000;
/// A side's score counts once it has this many fills.
pub const TOXIC_AFTER: u32 = 8;
/// A side grows past its starting size only once it has this many fills (v3): no growth on a
/// lucky few.
pub const GROW_AFTER: u32 = 20;
/// How far a scored fill moves its side's score (v2's measured rate).
pub const LEARN: f64 = 0.15;
/// v3: how far a worse fill moves a score that is above 0 (a side that grew): it gives the
/// size back twice as fast as it earned it. Under 0, where the score sets how far a side stands
/// back, every fill moves it by `LEARN`, as v2 did.
pub const GIVE_BACK_LEARN: f64 = 0.30;
/// v3: a resting quote stays while its open size is within this share of the size wanted, so a
/// size that drifts with the market does not cancel and place again every second.
pub const SIZE_ROOM: f64 = 0.25;
/// A side stands back at most this far for what its fills lose.
pub const TOXIC_MAX_BPS: f64 = 10.0;
/// A fair price this far from PopDEX's mid is taken for a bad feed and not used.
pub const FAIR_SANE_BPS: f64 = 50.0;

/// How market making runs (`BOT_MAKER_*`).
#[derive(Debug, Clone)]
pub struct Settings {
    /// `BOT_MAKER`: off until the owner turns it on; `make start` is refused meanwhile.
    pub on: bool,
    /// `BOT_MAKER_MARKETS`: the markets a run quotes.
    pub markets: Vec<String>,
    /// `BOT_MAKER_LEVERAGE`: the leverage of every leg (each market's maximum when lower).
    pub leverage: u32,
    /// `BOT_MAKER_QUOTE_USD`: each quote's size in USD to start with (raised to the market's
    /// minimum); v3 sizes each side from it.
    pub quote_usd: f64,
    /// `BOT_MAKER_MAX_QUOTE_USD`: the largest a side's quote grows to (v3).
    pub max_quote_usd: f64,
    /// `BOT_MAKER_SIZE_EDGE_BPS`: each this many basis points of a side's fill score adds one
    /// starting quote to its size (v3); a losing score takes it down to the market's minimum.
    pub size_edge_bps: f64,
    /// `BOT_MAKER_CALM_BPS`: a one-second move of this size leaves a side's size as it is; a
    /// calmer market carries more, a faster one less (v3).
    pub calm_bps: f64,
    /// `BOT_MAKER_CHECK_MS`: how often a leg looks at its quotes.
    pub check_ms: i64,
    /// How often a leg reads its orders when its fills do not come pushed (three times longer
    /// when they do).
    pub read_ms: i64,
    /// `BOT_MAKER_REQUOTE_BPS`: how far behind where it should be a quote may fall before it
    /// moves.
    pub requote_bps: f64,
    /// `BOT_MAKER_EDGE_BPS`: how far on the safe side of fair a quote must be to join the touch.
    pub edge_bps: f64,
    /// A quote that would stand further than this behind the touch is not placed.
    pub max_back_bps: f64,
    /// `BOT_MAKER_WAKE_BPS`: a move of the fair price this large checks a leg at once.
    pub wake_bps: f64,
    /// `BOT_MAKER_TAKER_EXIT_BPS`: holding, when fair is this far through the touch, close now;
    /// 0 never.
    pub taker_exit_bps: f64,
    /// `BOT_MAKER_PAUSE_BPS`: a move of the price larger than this between two checks pulls
    /// the quotes for `pause_ms`; 0 never.
    pub pause_bps: f64,
    pub pause_ms: i64,
    /// `BOT_MAKER_MAX_HOLD_MIN`: what a leg holds longer than this is closed at the market;
    /// 0 never.
    pub max_hold_ms: i64,
    /// How long a leg keeps no quotes at all while the user trades its market themselves.
    pub yield_ms: i64,
    /// How often the service looks for legs that are due.
    pub tick: Duration,
}

/// The five markets: Vesper's four and gold.
pub fn default_markets() -> Vec<String> {
    ["BTC", "ETH", "XAU", "US500", "TECH100"].map(String::from).to_vec()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: false,
            markets: default_markets(),
            leverage: 10,
            quote_usd: 25.0,
            max_quote_usd: 200.0,
            size_edge_bps: 4.0,
            calm_bps: 1.0,
            check_ms: 1_000,
            read_ms: 5_000,
            requote_bps: 1.0,
            edge_bps: 0.0,
            max_back_bps: 15.0,
            wake_bps: 1.0,
            taker_exit_bps: 4.0,
            pause_bps: 30.0,
            pause_ms: 60_000,
            max_hold_ms: 10 * 60_000,
            yield_ms: 15_000,
            tick: Duration::from_millis(100),
        }
    }
}

/// A market's name in a reply.
pub fn market_name(market: &str) -> &str {
    match market {
        "XAU" => "Gold",
        "US500" => "S&P 500",
        "TECH100" => "Nasdaq 100",
        m => m,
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
    /// Reads in a row that did not find it (cancelled quotes only).
    #[serde(default)]
    pub unseen: u8,
}

/// A fill waiting to be scored.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub side: i8,
    pub px: f64,
    pub ms: i64,
}

/// The key of a leg: its author and its market.
pub fn key(author_id: &str, market: &str) -> String {
    format!("{author_id}/{market}")
}

/// One leg of a user's market making: one market.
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
    /// The available balance when it started.
    pub balance_usd: f64,
    /// Each quote's size in USD.
    pub quote_usd: f64,
    /// The market's smallest quote, in USD: the balance must carry at least this.
    #[serde(default)]
    pub min_quote: f64,
    /// The largest quote the balance carries on this leg (v3 grows a side up to it); 0 for a leg
    /// from before v3, which then stays at `quote_usd`.
    #[serde(default)]
    pub cap_usd: f64,
    /// The position the account held in the market when it started: what the leg holds is the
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
    /// When it next reads its orders.
    #[serde(default)]
    pub next_read_ms: i64,
    /// Refusals in a row, and the last one.
    pub errors: u32,
    pub last_error: Option<String>,
    /// The mid price at the last check, for the jump pause.
    #[serde(default)]
    pub last_mid: f64,
    /// The fair price (or the mid) at the last check: a move from it wakes the leg.
    #[serde(default)]
    pub last_fair: f64,
    /// No new quotes before this time (ms since the epoch): the price jumped.
    #[serde(default)]
    pub paused_until_ms: i64,
    /// Since when it holds something (ms since the epoch); None when flat.
    #[serde(default)]
    pub held_since_ms: Option<i64>,
    /// Times it stepped aside, closed what it held for too long, and closed ahead of a move.
    #[serde(default)]
    pub pauses: u32,
    #[serde(default)]
    pub hold_closes: u32,
    #[serde(default)]
    pub fast_exits: u32,
    /// No quotes at all before this time: the user is trading the market themselves.
    #[serde(default)]
    pub yield_until_ms: i64,
    /// The user traded the market: what the account held there apart from the leg is read
    /// again before it quotes.
    #[serde(default)]
    pub rebase: bool,
    /// One of those trades was a close, which takes the whole position, the leg's part with it.
    #[serde(default)]
    pub user_closed: bool,
    /// The account may no longer hold what the leg counts (a close of the user's own that filled
    /// later, a close at the market turned down): at the read it keeps no more than the position
    /// holds on its side.
    #[serde(default)]
    pub held_unsure: bool,
    /// No fast exit before this time: the user's own orders were in the market.
    #[serde(default)]
    pub exit_after_ms: i64,
    /// Fills waiting to be scored, and each side's score so far (bps, buy then sell; below 0
    /// loses) with its count.
    #[serde(default)]
    pub marks: Vec<Mark>,
    #[serde(default)]
    pub toxic: [f64; 2],
    #[serde(default)]
    pub toxic_n: [u32; 2],
}

/// Why a run ended.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    /// `make stop`.
    User,
    /// The balance can no longer carry one quote.
    Spent,
}

/// What one check of a leg led to.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Continue,
    End(End),
}

/// The rest of a user's run as one leg's check sees it: how many legs the run has (this one
/// too), and the margin the other legs' quotes and holdings take now.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Siblings {
    pub legs: usize,
    pub margin_usd: f64,
}

/// A buy is side 0, a sell side 1, in [`Run::toxic`].
fn side_ix(side: i8) -> usize {
    usize::from(side < 0)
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
            cap_usd: 0.0,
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
            next_read_ms: now_ms,
            errors: 0,
            last_error: None,
            last_mid: 0.0,
            last_fair: 0.0,
            paused_until_ms: 0,
            held_since_ms: None,
            pauses: 0,
            hold_closes: 0,
            fast_exits: 0,
            yield_until_ms: 0,
            rebase: false,
            user_closed: false,
            held_unsure: false,
            exit_after_ms: 0,
            marks: Vec::new(),
            toxic: [0.0; 2],
            toxic_n: [0; 2],
        }
    }

    pub fn key(&self) -> String {
        key(&self.author_id, &self.market)
    }

    /// The margin its quotes and what it holds take now, in USD, at its leverage.
    pub fn margin_usd(&self) -> f64 {
        let resting: f64 = self.quotes.iter().map(|q| (q.qty - q.filled).max(0.0) * q.price).sum();
        let px = if self.avg_entry > 0.0 { self.avg_entry } else { self.last_mid };
        (resting + self.inventory.abs() * px) / f64::from(self.leverage.max(1))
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

    /// Lets go of cancelled quotes the venue has not shown for [`UNSEEN_CHECKS`] reads.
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
    /// Returns the new fills, (side, qty, price), each counted once however often it is read.
    pub fn absorb(&mut self, states: &[OrderState]) -> Vec<(i8, f64, f64)> {
        let mut new_fills = Vec::new();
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
            if new > 0.0 {
                self.apply_fill(q.side, new, q.price);
                new_fills.push((q.side, new, q.price));
            }
            if !st.live {
                self.fees_usd += st.fee.unwrap_or(0.0);
                if st.filled > 0.0 {
                    self.fills += 1;
                }
            }
        }
        new_fills
    }

    /// Scores the fills that are old enough against `price` (fair, else the mid): what each
    /// side's fills earned since, in bps.
    pub fn score_marks(&mut self, price: f64, now_ms: i64) {
        let (due, wait): (Vec<Mark>, Vec<Mark>) = self.marks.iter().partition(|m| now_ms - m.ms >= MARKOUT_MS);
        self.marks = wait;
        for m in due {
            if m.px <= 0.0 || price <= 0.0 {
                continue;
            }
            let bps = f64::from(m.side) * (price - m.px) / m.px * 10_000.0;
            let i = side_ix(m.side);
            // a side that grew on a good run gives the size back quickly when its fills turn
            let a = if self.toxic[i] > 0.0 && bps < self.toxic[i] { GIVE_BACK_LEARN } else { LEARN };
            self.toxic[i] = if self.toxic_n[i] == 0 { bps } else { self.toxic[i] + a * (bps - self.toxic[i]) };
            self.toxic_n[i] = self.toxic_n[i].saturating_add(1);
        }
    }

    /// How much further back a side stands for what its fills have been losing, in bps.
    pub fn toxic_bps(&self, side: i8) -> f64 {
        let i = side_ix(side);
        if self.toxic_n[i] < TOXIC_AFTER || self.toxic[i] >= 0.0 { 0.0 } else { (-self.toxic[i]).min(TOXIC_MAX_BPS) }
    }

    /// DMM v3: one side's quote in USD. It starts at `quote_usd` and follows what that side's
    /// fills have done (scored 5 s later against the fair price): a side that keeps losing
    /// shrinks to the market's minimum, one that keeps earning grows (after [`GROW_AFTER`]
    /// fills), one starting quote more for each `size_edge_bps` of score; calm markets carry
    /// more and fast ones less, by the square root of how much a second moves against
    /// `calm_bps`. Never over `max_quote_usd` nor what the balance carries on the leg. A leg
    /// still holds one quote's worth at most.
    pub fn side_quote(&self, side: i8, fair: Option<Fair>, s: &Settings) -> f64 {
        let i = side_ix(side);
        let (score, n) = (self.toxic[i], self.toxic_n[i]);
        let edge = if n < TOXIC_AFTER || (score > 0.0 && n < GROW_AFTER) {
            1.0
        } else {
            (1.0 + score / s.size_edge_bps.max(0.1)).clamp(0.0, s.max_quote_usd / self.quote_usd.max(1.0))
        };
        // unknown volatility (0: not measured yet) leaves the size as it is
        let calm = fair.filter(|f| s.calm_bps > 0.0 && f.vol_bps > 0.0).map_or(1.0, |f| (s.calm_bps / f.vol_bps.max(0.05)).sqrt().clamp(0.5, 2.0));
        let cap = if self.cap_usd > 0.0 { self.cap_usd.min(s.max_quote_usd) } else { self.quote_usd };
        (self.quote_usd * edge * calm).min(cap).max(0.0)
    }

    /// The quotes it should have now. Flat, both sides: at the touch, or behind it at fair when
    /// the touch is on the wrong side of fair. Holding, the way back to flat: at the touch,
    /// never under fair for a sell or over it for a buy (when what it holds is under the
    /// market's minimum, the minimum plus what it holds, which the next way back closes exactly).
    pub fn wanted(&self, bid: f64, ask: f64, fair: Option<Fair>, spec: &Spec, s: &Settings) -> Vec<MakerOrder> {
        if bid <= 0.0 || ask <= 0.0 || bid >= ask {
            return Vec::new();
        }
        let tick = if spec.tick > 0.0 { spec.tick } else { bid * 1e-6 };
        let down = |p: f64| (p / tick + 1e-9).floor() * tick;
        let up = |p: f64| (p / tick - 1e-9).ceil() * tick;
        let clip = |px: f64, side: i8| {
            let q = size(self.side_quote(side, fair, s), px, spec.lot).0;
            let least = ((spec.min_notional.max(spec.min_qty * px) / px) / spec.lot - 1e-9).ceil() * spec.lot;
            q.max(least)
        };
        let held = self.inventory;
        if held.abs() < spec.lot / 2.0 {
            let mut out = Vec::new();
            let mut b = bid;
            let mut a = ask;
            if let Some(f) = fair {
                b = b.min(down(f.fair * (1.0 - (s.edge_bps + self.toxic_bps(1)) / 10_000.0)));
                a = a.max(up(f.fair * (1.0 + (s.edge_bps + self.toxic_bps(-1)) / 10_000.0)));
            }
            if b > 0.0 && b < ask && (bid - b) / bid * 10_000.0 <= s.max_back_bps {
                out.push(MakerOrder { side: 1, qty: clip(b, 1), price: b });
            }
            if a > bid && (a - ask) / ask * 10_000.0 <= s.max_back_bps {
                out.push(MakerOrder { side: -1, qty: clip(a, -1), price: a });
            }
            return out;
        }
        let (side, px) = match (held > 0.0, fair) {
            (true, Some(f)) => (-1, ask.max(up(f.fair))),
            (true, None) => (-1, ask),
            (false, Some(f)) => (1, bid.min(down(f.fair))),
            (false, None) => (1, bid),
        };
        let back = size(held.abs(), 1.0, spec.lot).0;
        // what it holds is under the market's minimum (a part fill), so no order can close it
        // exactly: the market's minimum plus what it holds carries it past flat to the minimum,
        // which the next way back closes exactly. Never the smallest order alone (from -0.0002 a
        // 0.0003 buy leaves 0.0001, under the minimum again, and it would go back and forth for
        // ever) and never a full v3 quote, which could be many times what it holds
        let least = ((spec.min_notional.max(spec.min_qty * px) / px) / spec.lot - 1e-9).ceil() * spec.lot;
        let qty = if back * px + 1e-9 >= spec.min_notional.max(spec.min_qty * px) { back } else { ((least + back) / spec.lot - 1e-9).ceil() * spec.lot };
        vec![MakerOrder { side, qty, price: px }]
    }

    /// The keenest price a resting quote may keep on each side, from the fair price: the same
    /// safe-side line `wanted` prices against (fair less `edge_bps` and the side's stand-back for
    /// a buy, more for a sell; fair itself for the way back to flat). A buy over the first, or a
    /// sell under the second, is a fill the outside price says loses. None without a fair price.
    pub fn keen_limits(&self, fair: Option<Fair>, spec: &Spec, s: &Settings) -> (Option<f64>, Option<f64>) {
        let Some(f) = fair else { return (None, None) };
        let tick = if spec.tick > 0.0 { spec.tick } else { f.fair * 1e-6 };
        let down = |p: f64| (p / tick + 1e-9).floor() * tick;
        let up = |p: f64| (p / tick - 1e-9).ceil() * tick;
        if self.inventory.abs() < spec.lot / 2.0 {
            (Some(down(f.fair * (1.0 - (s.edge_bps + self.toxic_bps(1)) / 10_000.0))), Some(up(f.fair * (1.0 + (s.edge_bps + self.toxic_bps(-1)) / 10_000.0))))
        } else {
            (Some(down(f.fair)), Some(up(f.fair)))
        }
    }

    /// Whether `q` may stay for `w` on price: not keener than wanted, or keener (the book came
    /// toward it, so it is now the best price) but still on the safe side of fair (`limits`),
    /// and not behind wanted by more than `requote_bps`. Without a fair price, never keener.
    fn price_holds(q: &Quote, w: &MakerOrder, requote_bps: f64, limits: (Option<f64>, Option<f64>)) -> bool {
        let behind = if w.side > 0 { (w.price - q.price) / w.price } else { (q.price - w.price) / w.price };
        let safe = behind >= -1e-9
            || match (q.side > 0, limits) {
                (true, (Some(max), _)) => q.price <= max * (1.0 + 1e-12),
                (false, (_, Some(min))) => q.price >= min * (1.0 - 1e-12),
                _ => false,
            };
        safe && behind * 10_000.0 <= requote_bps
    }

    /// What to cancel and what to place to get from its quotes to `wanted`, with no fair price:
    /// [`Run::plan_within`] with no keen limits (a quote keener than wanted always moves).
    pub fn plan(&self, wanted: &[MakerOrder], lot: f64, requote_bps: f64) -> (Vec<u128>, Vec<MakerOrder>) {
        self.plan_within(wanted, lot, requote_bps, (None, None))
    }

    /// What to cancel and what to place to get from its quotes to `wanted`: a quote stays while
    /// it is on the right side, about the right size (exactly, for the way back to flat), its
    /// price holds ([`Run::price_holds`]: keener than wanted only while on the safe side of fair,
    /// which is the risk), and it is not behind wanted by more than `requote_bps`. Each move is
    /// two sends of 10 weight: a quote the book came toward, still on the safe side of fair, is
    /// the best price there and stays.
    pub fn plan_within(&self, wanted: &[MakerOrder], lot: f64, requote_bps: f64, limits: (Option<f64>, Option<f64>)) -> (Vec<u128>, Vec<MakerOrder>) {
        let flat = self.inventory.abs() < lot / 2.0;
        let mut left: Vec<MakerOrder> = wanted.to_vec();
        let mut cancel = Vec::new();
        for q in &self.quotes {
            let open = q.qty - q.filled;
            let keep = left.iter().position(|w| {
                let room = if flat { (SIZE_ROOM * w.qty).max(lot / 2.0) } else { lot / 2.0 };
                w.side == q.side && (w.qty - open).abs() <= room && Self::price_holds(q, w, requote_bps, limits)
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

    /// Of the quotes `plan` cancels, those that may not wait for the weight budget: on a side
    /// no longer wanted (a pause, a trade of the user's own, the side it holds), keener than
    /// wanted (the one a taker picks off), or, holding, larger than the way back (past flat).
    /// One that is only behind, or of another size while flat, waits with the places.
    pub fn urgent(&self, wanted: &[MakerOrder], cancel: &[u128], lot: f64) -> Vec<u128> {
        self.urgent_within(wanted, cancel, lot, (None, None))
    }

    /// [`Run::urgent`] with the keen limits of the fair price: a quote keener than wanted but on
    /// the safe side of fair is no risk, and waits with the rest.
    pub fn urgent_within(&self, wanted: &[MakerOrder], cancel: &[u128], lot: f64, limits: (Option<f64>, Option<f64>)) -> Vec<u128> {
        let flat = self.inventory.abs() < lot / 2.0;
        self.quotes
            .iter()
            .filter(|q| cancel.contains(&q.id))
            .filter(|q| {
                let open = q.qty - q.filled;
                !wanted.iter().any(|w| w.side == q.side && Self::price_holds(q, w, f64::INFINITY, limits) && (flat || open <= w.qty + lot / 2.0))
            })
            .map(|q| q.id)
            .collect()
    }
}

/// What of `inventory` (a leg's own, signed) the account still holds at position `pos`: no more
/// than the position on the same side, nothing when it is flat or the other way. The position
/// may carry the user's own trades too, and may have lost the leg's part to a close of theirs.
pub fn own_part(inventory: f64, pos: f64) -> f64 {
    if inventory * pos > 0.0 { inventory.signum() * inventory.abs().min(pos.abs()) } else { 0.0 }
}

/// What of a leg's holding a reduce-only order can close: what the account holds on the leg's
/// side, by the leg's own count of the rest (`base_qty`, read at the start and after each trade
/// of the user's own in the market).
fn closable(run: &Run) -> f64 {
    own_part(run.inventory, run.base_qty + run.inventory)
}

/// The fair price to use for `market`, when it is fresh and sane next to PopDEX's mid.
fn fair_for(sig: &Signals, market: &str, mid: f64, now_ms: i64) -> Option<Fair> {
    sig.fair(market, now_ms).filter(|f| mid > 0.0 && ((f.fair - mid) / mid).abs() * 10_000.0 <= FAIR_SANE_BPS)
}

/// One check of a leg: what filled, whether it ends, and its quotes moved where they should be.
/// Prices come pushed (`sig`), fills too where `push` follows the wallet; a read it cannot make
/// now is made on the next check.
/// `sib`: the rest of the user's run, which a refusal counts in.
pub async fn step(run: &mut Run, venue: &dyn Venue, now_ms: i64, s: &Settings, sig: &Signals, push: &Push, sib: Siblings) -> Step {
    let m = Market::new(&run.market);
    run.next_check_ms = now_ms + s.check_ms;
    let spec = match venue.spec(&m) {
        Ok(spec) => spec,
        // the market is not listed right now: looked at again later, never given up
        Err(e) => return refused(run, venue, e, now_ms, s, sib).await,
    };
    let ids: Vec<u128> = run.quotes.iter().chain(&run.leaving).map(|q| q.id).collect();
    let mut new_fills = Vec::new();
    let pushed = venue.account_address().and_then(|w| push.states(&w, &ids));
    if let Some(states) = &pushed {
        new_fills.extend(run.absorb(states));
    }
    if !ids.is_empty() && now_ms >= run.next_read_ms && venue.budget_free() {
        match venue.order_states(&m, &ids).await {
            Ok(states) => {
                new_fills.extend(run.absorb(&states));
                run.forget_unseen(&states);
                // on a grid, so an account's legs read in the same second and share one read
                let every = if pushed.is_some() { 3 * s.read_ms } else { s.read_ms }.max(1);
                run.next_read_ms = (now_ms / every + 1) * every;
            }
            Err(e) => tracing::debug!("market making of {} on {}: orders not read yet ({e})", run.author_id, run.market),
        }
    }
    for (side, _, px) in new_fills {
        run.marks.push(Mark { side, px, ms: now_ms });
    }
    if run.marks.len() > 64 {
        run.marks.drain(..run.marks.len() - 64);
    }
    // the user traded this market: what the account holds apart from the leg, read again
    if run.rebase && now_ms >= run.yield_until_ms {
        match venue.position_qty(&m).await {
            Ok(pos) => {
                // a close of theirs took the whole position, what the leg held with it (fills it
                // read only now included: none can come after its quotes were pulled), so it
                // never "goes back to flat" by opening a position nothing follows. A trade of
                // theirs that opened, either way, leaves the leg's part its own: on PopDEX it only
                // nets, and the leg's way back makes the user's position what they asked for
                if run.user_closed && run.inventory != 0.0 {
                    tracing::info!("market making of {} on {}: their close took the {} it held", run.author_id, run.market, run.inventory);
                    run.inventory = 0.0;
                } else if run.held_unsure {
                    let kept = own_part(run.inventory, pos);
                    if (kept - run.inventory).abs() > 1e-12 {
                        tracing::info!("market making of {} on {}: the account holds {kept} of the {} it counted", run.author_id, run.market, run.inventory);
                        run.inventory = kept;
                    }
                }
                run.user_closed = false;
                run.held_unsure = false;
                run.base_qty = pos - run.inventory;
                run.rebase = false;
            }
            Err(e) => {
                tracing::debug!("market making of {}: position not read yet ({e})", run.author_id);
                return Step::Continue;
            }
        }
    }
    // quotes of the size set now, for a leg kept from before a change
    run.quote_usd = run.quote_usd.min(s.quote_usd.max(spec.min_notional));
    run.min_quote = spec.min_notional;
    // no sound price (a crossed or empty book): the quotes stay as they are until there is one
    let Some((bid, ask)) = sig.book(&run.market, now_ms).or_else(|| venue.price(&m)).filter(|(b, a)| *b > 0.0 && a > b) else { return Step::Continue };
    let mid = (bid + ask) / 2.0;
    let fair = fair_for(sig, &run.market, mid, now_ms);
    run.score_marks(fair.map_or(mid, |f| f.fair), now_ms);
    run.last_fair = fair.map_or(mid, |f| f.fair);
    // the price jumped: step aside for a while. Measured on the outside price when there is
    // one: a thin PopDEX book (gold's top levels are a few tens of dollars) flickers by tens of
    // basis points without the market moving at all
    let watched = fair.map_or(mid, |f| f.fair);
    if s.pause_bps > 0.0 && run.last_mid > 0.0 && (watched - run.last_mid).abs() / run.last_mid * 10_000.0 > s.pause_bps {
        run.paused_until_ms = now_ms + s.pause_ms;
        run.pauses += 1;
        tracing::info!(
            "market making of {} on {}: the price jumped {} to {}; quotes pulled for {} s",
            run.author_id,
            run.market,
            run.last_mid,
            watched,
            s.pause_ms / 1000
        );
    }
    run.last_mid = watched;
    let flat = run.inventory.abs() < spec.lot / 2.0;
    run.held_since_ms = if flat { None } else { run.held_since_ms.or(Some(now_ms)) };
    // what of it a reduce-only order can close: beside a position of the user's own the other
    // way, the account holds the leg's part inside theirs, and only the way back (a quote) can
    let can_close = closable(run).abs() >= spec.lot / 2.0;
    // held too long: closed at the market, so a turn of the price can cost no more
    if s.max_hold_ms > 0 && run.held_since_ms.is_some_and(|since| now_ms - since >= s.max_hold_ms) {
        if can_close {
            return close_held(run, venue, &m, now_ms, s, false, sib).await;
        }
        // nothing to close at the market: the way back stays on the book, looked at again later
        run.held_since_ms = Some(now_ms);
    }
    // the outside price says the touch is about to run through what it holds: out now
    if !flat
        && can_close
        && now_ms >= run.exit_after_ms
        && s.taker_exit_bps > 0.0
        && let Some(f) = fair
    {
        let through = if run.inventory > 0.0 { (bid - f.fair) / bid } else { (f.fair - ask) / ask } * 10_000.0;
        if through > s.taker_exit_bps {
            tracing::info!("market making of {} on {}: fair {} is {through:.1} bp through the touch; closing what it holds", run.author_id, run.market, f.fair);
            return close_held(run, venue, &m, now_ms, s, true, sib).await;
        }
    }
    let mut wanted = run.wanted(bid, ask, fair, &spec, s);
    // no quotes while the price settles after a jump (holding, the way back stays), and none
    // at all while the user trades this market
    if (flat && now_ms < run.paused_until_ms) || now_ms < run.yield_until_ms {
        wanted.clear();
    }
    let limits = run.keen_limits(fair, &spec, s);
    let (cancel, place) = run.plan_within(&wanted, spec.lot, s.requote_bps, limits);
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
                return refused(run, venue, "PopDEX did not take its quotes".into(), now_ms, s, sib).await;
            }
            run.quotes.extend(placed);
            run.errors = 0;
            Step::Continue
        }
        // the places wait for the budget; a cancel never does (one that is a risk now goes alone)
        Err(e) if e == BUDGET_BUSY => {
            let urgent = run.urgent_within(&wanted, &cancel, spec.lot, limits);
            if urgent.is_empty() {
                return Step::Continue;
            }
            match venue.maker_orders(&m, &urgent, &[]).await {
                Ok(_) => {
                    let (gone, kept): (Vec<Quote>, Vec<Quote>) = run.quotes.iter().partition(|q| urgent.contains(&q.id));
                    run.quotes = kept;
                    run.leaving.extend(gone);
                    Step::Continue
                }
                Err(e) => refused(run, venue, e, now_ms, s, sib).await,
            }
        }
        Err(e) => refused(run, venue, e, now_ms, s, sib).await,
    }
}

/// Closes what a leg holds: its quotes cancelled, then a reduce-only market order; the leg goes
/// on, flat. `fast`: ahead of a move the outside price shows, else held too long.
async fn close_held(run: &mut Run, venue: &dyn Venue, m: &Market, now_ms: i64, s: &Settings, fast: bool, sib: Siblings) -> Step {
    let own: Vec<u128> = run.quotes.iter().chain(&run.leaving).map(|q| q.id).collect();
    // never into the user's own open orders: then the way back stays a quote, and it waits
    match venue.others_open(m, &own).await {
        Ok(false) => {}
        Ok(true) => {
            tracing::info!("market making of {} on {}: not closed, the user has open orders there", run.author_id, run.market);
            if fast {
                run.exit_after_ms = now_ms + EXIT_RETRY_MS;
            } else {
                run.held_since_ms = Some(now_ms);
            }
            return Step::Continue;
        }
        Err(e) => {
            tracing::debug!("market making of {}: open orders not read ({e}); close put off", run.author_id);
            if fast {
                run.exit_after_ms = now_ms + EXIT_RETRY_MS;
            }
            return Step::Continue;
        }
    }
    let ids: Vec<u128> = run.quotes.iter().map(|q| q.id).collect();
    if !ids.is_empty() {
        if let Err(e) = venue.maker_orders(m, &ids, &[]).await {
            return refused(run, venue, e, now_ms, s, sib).await;
        }
        run.leaving.append(&mut run.quotes);
    }
    let qty = closable(run);
    match venue.reduce_by(m, -qty).await {
        Ok(r) => {
            tracing::info!("market making of {} on {}: closed {qty} of the {} it holds at {}", run.author_id, run.market, run.inventory, r.px);
            run.apply_fill(if r.qty > 0.0 { 1 } else { -1 }, r.qty.abs(), r.px);
            run.fees_usd += r.fee;
            run.fills += 1;
            if fast {
                run.fast_exits += 1;
            } else {
                run.hold_closes += 1;
            }
            run.held_since_ms = None;
            run.errors = 0;
            Step::Continue
        }
        // turned down: the account may not hold what the leg counts (a trade of the user's own
        // it was not told of). The next check reads the position before anything more is tried
        // at the market, and the same close is not tried again on every check meanwhile
        Err(e) => {
            run.rebase = true;
            run.held_unsure = true;
            if fast {
                run.exit_after_ms = now_ms + EXIT_RETRY_MS;
            } else {
                run.held_since_ms = Some(now_ms);
            }
            refused(run, venue, e, now_ms, s, sib).await
        }
    }
}

/// The largest quote `balance` carries at `leverage` on one leg: both sides at once, with room
/// for fees, to the cent.
pub fn quote_fits(balance: f64, leverage: u32) -> f64 {
    (balance * f64::from(leverage.max(1)) / MARGIN_ROOM * 100.0).floor() / 100.0
}

/// A refusal: tried again later each time, never given up. It reads the balance and measures
/// what the run could use with all its quotes pulled and what it holds closed: the account's
/// free margin with every leg's margin counted back in, not this leg's alone (one leg refused
/// while the others hold the margin is no spent balance). The run ends only when that can no
/// longer carry one quote of the market's smallest size (the owner's rule). Each leg's share of
/// it, as at the start, sets its starting size (the setting, or less when the share carries
/// less) and the most a side may grow to (v3); both follow the balance down and back up.
async fn refused(run: &mut Run, venue: &dyn Venue, e: String, now_ms: i64, s: &Settings, sib: Siblings) -> Step {
    run.errors += 1;
    tracing::info!("market making of {} on {}: refused ({} in a row): {e}", run.author_id, run.market, run.errors);
    run.last_error = Some(e);
    if let Ok(available) = venue.available_usd().await {
        let pool = available + run.margin_usd() + sib.margin_usd;
        if quote_fits(pool, run.leverage) < run.min_quote.max(1.0) {
            return Step::End(End::Spent);
        }
        let share = quote_fits(pool / sib.legs.max(1) as f64, run.leverage);
        let quote = s.quote_usd.max(run.min_quote).min(share).max(run.min_quote);
        let cap = if run.cap_usd > 0.0 { share.max(run.min_quote) } else { 0.0 };
        let smaller = quote < run.quote_usd - 1e-9 || cap < run.cap_usd - 1e-9;
        if (quote - run.quote_usd).abs() > 1e-9 || (cap - run.cap_usd).abs() > 1e-9 {
            tracing::info!(
                "market making of {} on {}: the balance now carries ${quote} quotes to start, a side up to ${cap} (was ${} and ${})",
                run.author_id,
                run.market,
                run.quote_usd,
                run.cap_usd
            );
        }
        run.quote_usd = quote;
        run.cap_usd = cap;
        // smaller now: tried again at once at the size that fits
        if smaller {
            run.next_check_ms = now_ms + s.check_ms;
            return Step::Continue;
        }
    }
    run.next_check_ms = now_ms + s.check_ms * (1 << run.errors.min(MAX_BACKOFF));
    Step::Continue
}

/// How one leg ended: what its close did, and what stays open.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Closed {
    pub closed: Option<Reduced>,
    pub left: Option<f64>,
    /// Its quotes could not be cancelled: they may still be on the book.
    pub uncancelled: bool,
}

/// Ends a leg: its quotes cancelled, their last fills read, what it holds closed with a
/// reduce-only market order.
pub async fn finish(run: &mut Run, venue: &dyn Venue) -> Closed {
    let m = Market::new(&run.market);
    let ids: Vec<u128> = run.quotes.iter().map(|q| q.id).collect();
    let mut out = Closed::default();
    if !ids.is_empty() {
        // a cancel is never put off for the budget; one more try if it fails
        if let Err(e) = venue.maker_orders(&m, &ids, &[]).await {
            tracing::warn!("market making of {}: cancel failed ({e}); trying again", run.author_id);
            if let Err(e) = venue.maker_orders(&m, &ids, &[]).await {
                tracing::error!("market making of {}: could not cancel its quotes on {}: {e}", run.author_id, run.market);
                // the reply says so, and how to take them off
                out.uncancelled = true;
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
    // what it holds by its own fills (the last of them just read), never more than the
    // account holds on that side: the position may carry the user's own trades too (made on
    // PopDEX itself, or through PINS before the leg read the position again), and a stop never
    // closes those
    // a close of the user's own that the leg has not taken in yet took its part already
    if run.user_closed {
        run.inventory = 0.0;
    }
    let held = match venue.position_qty(&m).await {
        Ok(pos) => own_part(run.inventory, pos),
        Err(_) => run.inventory,
    };
    let lot = venue.spec(&m).map_or(0.0, |s| s.lot);
    if held.abs() < lot / 2.0 || held == 0.0 {
        return out;
    }
    let own: Vec<u128> = run.leaving.iter().map(|q| q.id).collect();
    // never into the user's own open orders there: then it stays open, and the reply says so
    if venue.others_open(&m, &own).await.unwrap_or(true) {
        out.left = Some(held);
        return out;
    }
    match venue.reduce_by(&m, -held).await {
        Ok(r) => {
            run.inventory = held;
            run.apply_fill(if r.qty > 0.0 { 1 } else { -1 }, r.qty.abs(), r.px);
            run.fees_usd += r.fee;
            run.fills += 1;
            let rest = held + r.qty;
            if rest.abs() >= lot / 2.0 {
                out.left = Some(rest);
            }
            out.closed = Some(r);
        }
        Err(e) => {
            tracing::warn!("market making of {}: could not close the {held} {} it holds: {e}", run.author_id, run.market);
            out.left = Some(held);
        }
    }
    out
}

/// The markets of these legs, as a reply names them.
fn names(legs: &[Run]) -> String {
    legs.iter().map(|r| market_name(&r.market)).collect::<Vec<_>>().join(", ")
}

/// The reply to `make start`.
pub fn started_reply(legs: &[Run], notes: &[String], s: &Settings) -> String {
    let Some(first) = legs.first() else { return String::new() };
    let lev: HashSet<u32> = legs.iter().map(|r| r.leverage).collect();
    let lev = if lev.len() == 1 { format!("{}x", first.leverage) } else { "up to each market's maximum".into() };
    let quote = legs.iter().map(|r| r.quote_usd).fold(f64::MAX, f64::min);
    // the most a side can grow to: the setting, or less where the balance carries less
    let top = legs.iter().map(|r| if r.cap_usd > 0.0 { r.cap_usd.min(s.max_quote_usd) } else { r.quote_usd }).fold(0.0, f64::max);
    let sizes = if top >= quote + 1.0 {
        format!("${} a side to start, up to ${} where fills go well", with_commas(quote, 2), with_commas(top.floor(), 0))
    } else {
        format!("${} a side", with_commas(quote, 2))
    };
    let mut r = format!(
        "🤖 Market making: {} · {lev}\n💵 Quotes: {sizes}, from your ${} balance\n🧾 Maker orders only, priced from live outside prices",
        names(legs),
        with_commas(first.balance_usd, 2)
    );
    let mut guards = vec!["holds one quote per market at most".to_string()];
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
    r.push_str(&format!("\n🛑 make stop ends it\n🏦 {}", first.venue));
    r
}

/// The first letter in capitals.
fn sentence_case(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// The reply when a run ends: why, how long it ran, what it filled, and what it made, over all
/// its legs.
pub fn ended_reply(legs: &[Run], why: &End, closed: &[Closed], now_ms: i64) -> String {
    let started = legs.iter().map(|r| r.started_ms).min().unwrap_or(now_ms);
    let mut r = match why {
        End::User => "⏹ Market making stopped".to_string(),
        End::Spent => "⚪ Market making ended\n📝 Your balance is spent: it can no longer carry the smallest quote".to_string(),
    };
    r.push_str(&format!("\n⏱ Ran {}", duration_words(now_ms - started)));
    let fills: u32 = legs.iter().map(|l| l.fills).sum();
    let traded: f64 = legs.iter().map(|l| l.traded_usd).sum();
    let fills = if fills == 1 { "1 fill".to_string() } else { format!("{fills} fills") };
    r.push_str(&format!("\n🔄 {fills} · ${} traded", with_commas(traded, 2)));
    let closed_in: Vec<&str> = legs.iter().zip(closed).filter(|(_, c)| c.closed.is_some()).map(|(l, _)| market_name(&l.market)).collect();
    if !closed_in.is_empty() {
        r.push_str(&format!("\n🎯 Closed what it held in {}", closed_in.join(", ")));
    }
    for (l, c) in legs.iter().zip(closed) {
        if let Some(q) = c.left {
            r.push_str(&format!("\n⚠️ {} {} from it is still open; close {} closes it", qty_words(q), l.market, l.market.to_lowercase()));
        }
        if c.uncancelled {
            r.push_str(&format!("\n⚠️ Its {} quotes could not be cancelled; cancel {} cancels them", l.market, l.market.to_lowercase()));
        }
    }
    let net: f64 = legs.iter().map(Run::net_pnl).sum();
    let fees: f64 = legs.iter().map(|l| l.fees_usd).sum();
    let trend = if net < 0.0 { "📉" } else { "📈" };
    r.push_str(&format!("\n{trend} PnL: {} after ${} in fees", signed_usd(net), with_commas(fees, 2)));
    if let Some(l) = legs.first() {
        r.push_str(&format!("\n🏦 {}", l.venue));
    }
    r
}

/// The legs, kept on disk; and which are being checked now.
pub struct Makers {
    runs: Mutex<HashMap<String, Run>>,
    file: Option<PathBuf>,
    pub settings: Settings,
    /// One turn per leg: a check, `make stop` and a trade in its market never overlap.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// One end at a time per user: their legs end together, with one reply.
    endings: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Legs being checked now.
    inflight: Mutex<HashSet<String>>,
    /// Shutting down: no new checks.
    stopping: AtomicBool,
}

impl Makers {
    /// No file: nothing kept (tests).
    pub fn new(settings: Settings) -> Self {
        Self {
            runs: Mutex::default(),
            file: None,
            settings,
            turns: Mutex::default(),
            endings: Mutex::default(),
            inflight: Mutex::default(),
            stopping: AtomicBool::new(false),
        }
    }

    /// The legs kept in `file`, if any (a missing file is none).
    pub fn open(file: &Path, settings: Settings) -> Result<Self, String> {
        let list: Vec<Run> = match std::fs::read(file) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", file.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let runs = list.into_iter().map(|r| (r.key(), r)).collect();
        Ok(Self { runs: Mutex::new(runs), file: Some(file.to_path_buf()), ..Self::new(settings) })
    }

    pub fn len(&self) -> usize {
        self.runs.lock().expect("makers lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, key: &str) -> Option<Run> {
        self.runs.lock().expect("makers lock").get(key).cloned()
    }

    /// A user's legs, in the order of `BOT_MAKER_MARKETS`.
    pub fn legs(&self, author_id: &str) -> Vec<Run> {
        let runs = self.runs.lock().expect("makers lock");
        let mut legs: Vec<Run> = runs.values().filter(|r| r.author_id == author_id).cloned().collect();
        let at = |m: &str| self.settings.markets.iter().position(|x| x == m).unwrap_or(usize::MAX);
        legs.sort_by_key(|r| (at(&r.market), r.market.clone()));
        legs
    }

    /// The users with a run.
    pub fn users(&self) -> Vec<String> {
        let runs = self.runs.lock().expect("makers lock");
        let mut users: Vec<String> = runs.values().map(|r| r.author_id.clone()).collect::<HashSet<_>>().into_iter().collect();
        users.sort();
        users
    }

    /// Adds or updates a leg.
    pub fn put(&self, run: Run) {
        let mut runs = self.runs.lock().expect("makers lock");
        runs.insert(run.key(), run);
        self.save(&runs);
    }

    pub fn remove(&self, key: &str) -> Option<Run> {
        let mut runs = self.runs.lock().expect("makers lock");
        let gone = runs.remove(key);
        if gone.is_some() {
            self.save(&runs);
        }
        gone
    }

    /// A leg's turn: held by a check, a stop, and a trade in its market.
    pub fn turn(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.turns.lock().expect("turns lock").entry(key.to_string()).or_default().clone()
    }

    /// A user's end: held while their legs end, so the run ends once. Never taken while a leg's
    /// turn is held (a turn is taken inside it), so nothing waits in a circle.
    pub fn ending(&self, author_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.endings.lock().expect("endings lock").entry(author_id.to_string()).or_default().clone()
    }

    /// Up to `max` legs due now and not being checked, earliest first, marked as being
    /// checked. A leg is due at its time, or at once when its fair price moved by `wake_bps`.
    pub fn due(&self, now_ms: i64, max: usize, sig: &Signals) -> Vec<String> {
        if self.stopping.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let mut inflight = self.inflight.lock().expect("inflight lock");
        let room = max.saturating_sub(inflight.len());
        let wake = self.settings.wake_bps;
        let moved = |r: &Run| {
            wake > 0.0
                && r.last_fair > 0.0
                && now_ms >= r.yield_until_ms
                && sig.fair(&r.market, now_ms).is_some_and(|f| ((f.fair - r.last_fair) / r.last_fair).abs() * 10_000.0 >= wake)
        };
        let mut due: Vec<(i64, String)> = self
            .runs
            .lock()
            .expect("makers lock")
            .values()
            .filter(|r| !inflight.contains(&r.key()) && (r.next_check_ms <= now_ms || (r.errors == 0 && moved(r))))
            .map(|r| (r.next_check_ms, r.key()))
            .collect();
        due.sort();
        let picked: Vec<String> = due.into_iter().take(room).map(|(_, k)| k).collect();
        inflight.extend(picked.iter().cloned());
        picked
    }

    /// A check is over.
    pub fn done(&self, key: &str) {
        self.inflight.lock().expect("inflight lock").remove(key);
    }

    /// Shutting down: no new checks; whether none is running now.
    pub fn stop_checks(&self) -> bool {
        self.stopping.store(true, Ordering::Relaxed);
        self.inflight.lock().expect("inflight lock").is_empty()
    }

    /// Writes the legs beside the users store, whole, through a temporary file.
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
        Spec { quote_key: "BTCUSDT".into(), lot: 0.0001, min_qty: 0.0001, min_notional: 15.0, max_leverage: 100, tick: 1.0 }
    }

    fn run() -> Run {
        Run::new("ana", "BTC", "PopDEX", 10, 0, 100.0, 450.0, 0.0)
    }

    fn s() -> Settings {
        Settings::default()
    }

    /// A fair price in a market of neutral calm (v3 leaves the size as it is).
    fn fair(px: f64) -> Option<Fair> {
        Some(Fair { fair: px, vol_bps: 1.0 })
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
        r.apply_fill(-1, 0.01, 60_000.0);
        r.apply_fill(1, 0.004, 59_990.0);
        assert!((r.inventory + 0.006).abs() < 1e-12 && r.avg_entry == 60_000.0);
        assert!((r.price_pnl - (0.075 + 0.04)).abs() < 1e-9, "a short gains when the price falls: {}", r.price_pnl);
        r.fees_usd = 0.2;
        assert!((r.net_pnl() - (0.115 - 0.2)).abs() < 1e-9);
    }

    #[test]
    fn without_a_fair_price_it_quotes_the_touch() {
        let mut r = run();
        orders(&r.wanted(60_000.0, 60_010.0, None, &spec(), &s()), &[(1, 0.0075, 60_000.0), (-1, 0.0074, 60_010.0)]);
        r.inventory = 0.0075;
        orders(&r.wanted(60_000.0, 60_010.0, None, &spec(), &s()), &[(-1, 0.0075, 60_010.0)]);
        // under the minimum: past flat to the minimum (0.0003 at $15), not a whole quote
        r.inventory = -0.0002;
        orders(&r.wanted(60_000.0, 60_010.0, None, &spec(), &s()), &[(1, 0.0005, 60_000.0)]);
        assert!(r.wanted(60_000.0, 60_000.0, None, &spec(), &s()).is_empty(), "no quotes on a crossed or empty book");
    }

    #[test]
    fn the_fair_price_keeps_a_quote_off_the_side_about_to_be_run_over() {
        let r = run();
        // fair between the bid and the ask: both at the touch
        orders(&r.wanted(60_000.0, 60_010.0, fair(60_005.0), &spec(), &s()), &[(1, 0.0075, 60_000.0), (-1, 0.0074, 60_010.0)]);
        // the outside price rose: the ask would be lifted, so it stands at fair; the bid stays
        orders(&r.wanted(60_000.0, 60_010.0, fair(60_030.0), &spec(), &s()), &[(1, 0.0075, 60_000.0), (-1, 0.0074, 60_030.0)]);
        // it fell: the buy stands at fair, under the bid
        orders(&r.wanted(60_000.0, 60_010.0, fair(59_980.4), &spec(), &s()), &[(1, 0.0075, 59_980.0), (-1, 0.0074, 60_010.0)]);
        // so far behind that it would not fill: not placed (15 bp is 90 here)
        orders(&r.wanted(60_000.0, 60_010.0, fair(59_800.0), &spec(), &s()), &[(-1, 0.0074, 60_010.0)]);
    }

    #[test]
    fn the_way_back_never_sells_under_fair() {
        let mut r = run();
        r.inventory = 0.0075;
        orders(&r.wanted(60_000.0, 60_010.0, fair(60_040.0), &spec(), &s()), &[(-1, 0.0075, 60_040.0)]);
        orders(&r.wanted(60_000.0, 60_010.0, fair(59_990.0), &spec(), &s()), &[(-1, 0.0075, 60_010.0)]);
        r.inventory = -0.0075;
        orders(&r.wanted(60_000.0, 60_010.0, fair(59_970.0), &spec(), &s()), &[(1, 0.0075, 59_970.0)]);
    }

    #[test]
    fn a_side_whose_fills_keep_losing_stands_back() {
        let mut r = run();
        for i in 0..10 {
            r.marks.push(Mark { side: -1, px: 60_000.0, ms: i });
        }
        // every sell was followed by the price rising 3 bp
        r.score_marks(60_018.0, MARKOUT_MS + 20);
        assert!((r.toxic[1] + 3.0).abs() < 1e-6 && r.toxic_n[1] == 10 && r.marks.is_empty(), "{:?}", r.toxic);
        assert!((r.toxic_bps(-1) - 3.0).abs() < 1e-9 && r.toxic_bps(1) == 0.0);
        let w = r.wanted(60_000.0, 60_010.0, fair(60_005.0), &spec(), &s());
        assert_eq!(w[1].price, 60_024.0, "the sell stands 3 bp over fair: {w:?}");
        assert_eq!(w[0].price, 60_000.0, "the buy is unharmed");
    }

    #[test]
    fn v3_sizes_each_side_from_its_fills_and_the_market_s_calm() {
        let st = s();
        let mut r = Run::new("ana", "BTC", "PopDEX", 10, 0, 1_000.0, 25.0, 0.0);
        r.cap_usd = 500.0;
        let calm = |v: f64| Some(Fair { fair: 60_000.0, vol_bps: v });
        assert_eq!(r.side_quote(1, calm(1.0), &st), 25.0, "no score yet: the starting size");
        assert!((r.side_quote(1, calm(4.0), &st) - 12.5).abs() < 1e-9, "a fast market carries less (then the market's minimum applies)");
        assert!((r.side_quote(1, calm(0.25), &st) - 50.0).abs() < 1e-9, "a calm one more, at most twice");
        assert_eq!(r.side_quote(1, calm(0.0), &st), 25.0, "not measured yet (0): as it is, never doubled");
        assert_eq!(r.side_quote(1, calm(f64::NAN), &st), 25.0, "nor on a broken reading");
        assert_eq!(r.side_quote(1, None, &st), 25.0, "no fair price: as it is");
        // a side that earns 8 bp a fill, 20 fills in: three starting quotes
        r.toxic = [8.0, -2.0];
        r.toxic_n = [20, 20];
        assert!((r.side_quote(1, calm(1.0), &st) - 75.0).abs() < 1e-9);
        assert!((r.side_quote(-1, calm(1.0), &st) - 12.5).abs() < 1e-9, "losing 2 bp a fill: half");
        r.toxic[1] = -5.0;
        assert_eq!(r.side_quote(-1, calm(1.0), &st), 0.0, "losing more: down to the market's minimum");
        // growth waits for 20 fills; shrinking needs only 8
        r.toxic_n = [10, 10];
        assert_eq!(r.side_quote(1, calm(1.0), &st), 25.0);
        // never over the maximum, nor what the balance carries
        r.toxic = [400.0, 0.0];
        r.toxic_n = [50, 50];
        assert_eq!(r.side_quote(1, calm(0.25), &st), 200.0);
        r.cap_usd = 60.0;
        assert_eq!(r.side_quote(1, calm(1.0), &st), 60.0);
        // a leg from before v3 stays at its size
        r.cap_usd = 0.0;
        assert_eq!(r.side_quote(1, calm(1.0), &st), 25.0);
        // and the quote it places follows, raised to the market's minimum
        let mut r = Run::new("ana", "BTC", "PopDEX", 10, 0, 1_000.0, 25.0, 0.0);
        r.cap_usd = 500.0;
        r.toxic = [8.0, -9.0];
        r.toxic_n = [30, 30];
        let w = r.wanted(60_000.0, 60_010.0, None, &spec(), &st);
        assert!((w[0].qty - 0.0012).abs() < 1e-12 && (w[1].qty - 0.0003).abs() < 1e-12, "$75 buy, the sell at the $15 minimum: {w:?}");
    }

    #[test]
    fn v3_a_size_that_drifts_a_little_keeps_its_quote() {
        // $100 quotes: 0.0016 BTC, large enough that the lot does not hide a change of size
        let mut r = Run::new("ana", "BTC", "PopDEX", 10, 0, 1_000.0, 100.0, 0.0);
        r.cap_usd = 500.0;
        r.quotes = vec![
            Quote { id: 1, side: 1, qty: 0.0016, price: 60_000.0, filled: 0.0, unseen: 0 },
            Quote { id: 2, side: -1, qty: 0.0016, price: 60_010.0, filled: 0.0, unseen: 0 },
        ];
        let st = s();
        // a calmer second wants about 20% more (0.0019 a side): within the room, nothing moves
        let calm = Some(Fair { fair: 60_005.0, vol_bps: 0.7 });
        let w = r.wanted(60_000.0, 60_010.0, calm, &spec(), &st);
        orders(&w, &[(1, 0.0019, 60_000.0), (-1, 0.0019, 60_010.0)]);
        let (cancel, place) = r.plan(&w, spec().lot, 1.0);
        assert!(cancel.is_empty() && place.is_empty(), "{cancel:?} {place:?}");
        assert!((0.0019_f64 - 0.0016).abs() > 0.05 * 0.0019, "the old 5% room would have moved both");
        // the buy side earning well (twice the starting quote, $200): past the room, replaced
        r.toxic = [4.0, 0.0];
        r.toxic_n = [25, 25];
        let (cancel, place) = r.plan(&r.wanted(60_000.0, 60_010.0, fair(60_005.0), &spec(), &st), spec().lot, 1.0);
        assert_eq!(cancel, vec![1]);
        orders(&place, &[(1, 0.0033, 60_000.0)]);
        // the way back to flat is still exact: one lot off is moved
        r.inventory = 0.0017;
        r.quotes = vec![Quote { id: 3, side: -1, qty: 0.0016, price: 60_010.0, filled: 0.0, unseen: 0 }];
        let (cancel, place) = r.plan(&r.wanted(60_000.0, 60_010.0, fair(60_005.0), &spec(), &st), spec().lot, 1.0);
        assert_eq!(cancel, vec![3]);
        orders(&place, &[(-1, 0.0017, 60_010.0)]);
    }

    #[test]
    fn v3_a_part_fill_under_the_minimum_gets_flat_in_two_small_steps() {
        let mut r = Run::new("ana", "BTC", "PopDEX", 10, 0, 1_000.0, 25.0, 0.0);
        r.cap_usd = 500.0;
        // both sides had grown to $200; $6 of the buy filled
        r.toxic = [40.0, 40.0];
        r.toxic_n = [30, 30];
        r.inventory = 0.0001;
        let w = r.wanted(60_000.0, 60_010.0, fair(60_005.0), &spec(), &s());
        // not a $200 sell: the minimum (0.0003) past flat
        orders(&w, &[(-1, 0.0004, 60_010.0)]);
        r.apply_fill(-1, 0.0004, 60_010.0);
        assert!((r.inventory + 0.0003).abs() < 1e-12);
        // at the minimum now: closed exactly, and it is flat
        let w = r.wanted(60_000.0, 60_010.0, fair(60_005.0), &spec(), &s());
        orders(&w, &[(1, 0.0003, 60_000.0)]);
        r.apply_fill(1, 0.0003, 60_000.0);
        assert!(r.inventory.abs() < spec().lot / 2.0, "flat: {}", r.inventory);
        // every amount under the minimum lands on one that can be closed exactly
        for lots in 1..3 {
            for sign in [1.0, -1.0] {
                let mut d = Run::new("ana", "BTC", "PopDEX", 10, 0, 1_000.0, 25.0, 0.0);
                d.inventory = sign * f64::from(lots) * 0.0001;
                let o = &d.wanted(60_000.0, 60_010.0, None, &spec(), &s())[0];
                let after = d.inventory + f64::from(o.side) * o.qty;
                assert!(after.abs() * o.price + 1e-9 >= 15.0 && after.signum() == -sign, "{lots} lots {sign}: {after}");
            }
        }
    }

    #[test]
    fn v3_a_grown_side_gives_its_size_back_faster_than_it_earned_it() {
        let mut r = run();
        let fill = |r: &mut Run, then: f64| {
            r.marks = vec![Mark { side: 1, px: 60_000.0, ms: 0 }];
            r.score_marks(then, MARKOUT_MS);
            r.toxic[0]
        };
        assert!((fill(&mut r, 60_060.0) - 10.0).abs() < 1e-9, "the first fill sets it");
        assert!((fill(&mut r, 59_940.0) - 4.0).abs() < 1e-9, "above 0, a worse fill moves it by 0.30: 10 + 0.3 * (-10 - 10)");
        assert!((fill(&mut r, 60_060.0) - 4.9).abs() < 1e-9, "a better one by 0.15: 4 + 0.15 * (10 - 4)");
        // under 0 (where it sets how far the side stands back) every fill moves it as in v2
        r.toxic[0] = -2.0;
        assert!((fill(&mut r, 59_940.0) + 3.2).abs() < 1e-9, "-2 + 0.15 * (-10 + 2)");
        assert!((fill(&mut r, 60_060.0) + 1.22).abs() < 1e-9, "-3.2 + 0.15 * (10 + 3.2)");
    }

    #[tokio::test]
    async fn v3_a_refusal_brings_a_grown_side_down_to_what_the_balance_carries() {
        use crate::command::Exchange;
        use crate::prices::PriceBook;
        use crate::venues::paper::Paper;
        let prices = PriceBook::default();
        let now = bot_popdex::ws::now_ms();
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now);
        // $30 available at 10x carries $136.36 quotes
        let paper = Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(crate::markets::tests::fixture(0.0)), prices.clone(), 30.0);
        let st = Settings { on: true, check_ms: 0, ..Settings::default() };
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 10, now, 1_000.0, 25.0, 0.0);
        r.cap_usd = 200.0;
        r.min_quote = 15.0;
        assert_eq!(refused(&mut r, &paper, "margin".into(), now, &st, Siblings { legs: 1, margin_usd: 0.0 }).await, Step::Continue);
        assert!((r.cap_usd - 136.36).abs() < 1e-9 && r.quote_usd == 25.0, "the cap shrinks, the start size fits: {r:?}");
    }

    /// A refusal on a paper account with `available` free, for a leg of a run of `legs` whose
    /// other legs take `others` of margin.
    async fn refused_with(r: &mut Run, available: f64, legs: usize, others: f64) -> Step {
        use crate::command::Exchange;
        use crate::prices::PriceBook;
        use crate::venues::paper::Paper;
        let prices = PriceBook::default();
        let now = bot_popdex::ws::now_ms();
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now);
        let paper = Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(crate::markets::tests::fixture(0.0)), prices, available);
        let st = Settings { on: true, check_ms: 1_000, ..Settings::default() };
        refused(r, &paper, "PopDEX refused the quote".into(), now, &st, Siblings { legs, margin_usd: others }).await
    }

    fn leg() -> Run {
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 10, 0, 100.0, 25.0, 0.0);
        r.cap_usd = 90.9;
        r.min_quote = 15.0;
        r
    }

    #[tokio::test]
    async fn v3_one_leg_refused_while_the_others_hold_the_margin_is_no_spent_balance() {
        // $100 over five legs, the others grown and quoting: $72 of margin is theirs, $2 is free,
        // and this leg has no quote of its own resting (its new pair was turned down)
        let mut r = leg();
        assert_eq!(refused_with(&mut r, 2.0, 5, 72.0).await, Step::Continue, "the run goes on");
        // its share of the $74 is $14.80: $67.27 quotes at 10x
        assert!((r.cap_usd - 67.27).abs() < 1e-9 && r.quote_usd == 25.0, "{r:?}");
        // the same with its own quotes resting: they count too
        let mut r = leg();
        r.quotes = vec![Quote { id: 1, side: 1, qty: 0.0015, price: 60_000.0, filled: 0.0, unseen: 0 }];
        assert_eq!(refused_with(&mut r, 2.0, 5, 72.0).await, Step::Continue);
        assert!((r.cap_usd - quote_fits((2.0 + 72.0 + 9.0) / 5.0, 10)).abs() < 1e-9, "{r:?}");
    }

    #[tokio::test]
    async fn v3_the_ceiling_comes_back_with_the_balance() {
        let mut r = leg();
        // a tight moment: the share carries $20 quotes
        let before = bot_popdex::ws::now_ms();
        assert_eq!(refused_with(&mut r, 22.0, 5, 0.0).await, Step::Continue);
        assert!((r.cap_usd - 20.0).abs() < 1e-9 && (r.quote_usd - 20.0).abs() < 1e-9, "{r:?}");
        assert!(r.next_check_ms <= before + 1_000 + 200, "smaller: tried again after one check, not the backoff");
        // the next refusal finds the money back: the start size and the ceiling are back too,
        // and as nothing got smaller it backs off (2 refusals in a row: 4 checks)
        let before = bot_popdex::ws::now_ms();
        assert_eq!(refused_with(&mut r, 100.0, 5, 0.0).await, Step::Continue);
        assert!((r.cap_usd - 90.9).abs() < 1e-9 && r.quote_usd == 25.0, "{r:?}");
        assert!(r.next_check_ms >= before + 4_000, "{r:?}");
        // a leg from before v3 never grows past its start size
        let mut old = leg();
        old.cap_usd = 0.0;
        assert_eq!(refused_with(&mut old, 100.0, 5, 0.0).await, Step::Continue);
        assert_eq!((old.cap_usd, old.quote_usd), (0.0, 25.0));
    }

    #[tokio::test]
    async fn the_run_ends_only_when_the_balance_cannot_carry_one_quote() {
        // the account carries one $15 quote ($3.30 at 10x) but not one in each market: it goes
        // on at the market's minimum, as the owner's rule says
        let mut r = leg();
        assert_eq!(refused_with(&mut r, 4.0, 5, 0.0).await, Step::Continue);
        assert_eq!(r.quote_usd, 15.0, "never under the market's minimum");
        // under one quote's worth, with nothing of the run's own to count back: spent
        let mut r = leg();
        assert_eq!(refused_with(&mut r, 3.0, 5, 0.0).await, Step::End(End::Spent));
        // what the run holds counts back (it is closed when the run ends, freeing the margin)
        let mut r = leg();
        r.apply_fill(1, 0.0005, 60_000.0);
        assert_eq!(refused_with(&mut r, 1.0, 5, 0.0).await, Step::Continue, "$1 free and $3 in what it holds");
    }

    #[test]
    fn a_quote_moves_when_behind_and_at_once_when_too_keen() {
        let mut r = run();
        r.quotes = vec![
            Quote { id: 1, side: 1, qty: 0.0075, price: 60_000.0, filled: 0.0, unseen: 0 },
            Quote { id: 2, side: -1, qty: 0.0074, price: 60_010.0, filled: 0.0, unseen: 0 },
        ];
        let at = |bid: f64, ask: f64, f: Option<Fair>| r.plan(&r.wanted(bid, ask, f, &spec(), &s()), spec().lot, 5.0);
        let (cancel, place) = at(60_000.0, 60_010.0, None);
        assert!(cancel.is_empty() && place.is_empty(), "where they should be");
        let (cancel, place) = at(60_020.0, 60_030.0, None);
        assert_eq!(cancel, vec![2], "the buy, behind by 3 bp, is kept; the sell under the ask is keener than wanted");
        orders(&place, &[(-1, 0.0074, 60_030.0)]);
        let (cancel, _) = at(60_060.0, 60_070.0, None);
        assert_eq!(cancel, vec![1, 2], "the buy is behind by 10 bp");
        // the outside price fell 5 bp: the buy at 60,000 would be hit; it goes at once
        let (cancel, place) = at(60_000.0, 60_010.0, fair(59_975.0));
        assert_eq!(cancel, vec![1]);
        orders(&place, &[(1, 0.0075, 59_975.0)]);
    }

    #[test]
    fn a_quote_the_book_came_toward_stays_while_fair_says_it_is_safe() {
        let mut r = run();
        let st = s();
        r.quotes = vec![
            Quote { id: 1, side: 1, qty: 0.0075, price: 60_000.0, filled: 0.0, unseen: 0 },
            Quote { id: 2, side: -1, qty: 0.0074, price: 60_010.0, filled: 0.0, unseen: 0 },
        ];
        let at = |r: &Run, bid: f64, ask: f64, f: Option<Fair>| {
            let w = r.wanted(bid, ask, f, &spec(), &st);
            r.plan_within(&w, spec().lot, 1.0, r.keen_limits(f, &spec(), &st))
        };
        // the book ticks down 10 while the outside price holds at 60,005: the buy at 60,000 is now
        // the best bid, still under fair: it stays (before, it was cancelled and placed again)
        let (cancel, place) = at(&r, 59_990.0, 60_000.0, fair(60_005.0));
        assert!(cancel.is_empty() && place.is_empty(), "two sends saved: {cancel:?} {place:?}");
        // the strict rule, with no fair price, still moves it (and the sell, 1.7 bp behind the
        // new ask, moves as it always did)
        let (cancel, _) = at(&r, 59_990.0, 60_000.0, None);
        assert_eq!(cancel, vec![1, 2]);
        // the outside price falls under it: a fill there would lose, it goes at once
        let (cancel, place) = at(&r, 59_990.0, 60_000.0, fair(59_980.0));
        assert_eq!(cancel, vec![1, 2]);
        orders(&place, &[(1, 0.0075, 59_980.0), (-1, 0.0075, 60_000.0)]);
        // a buy side that keeps losing stands 5 bp back, and its limit with it
        r.toxic = [-5.0, 0.0];
        r.toxic_n = [10, 0];
        let (limit, _) = r.keen_limits(fair(60_005.0), &spec(), &st);
        assert_eq!(limit, Some(59_974.0), "60,005 less 5 bp, on the tick below");
        let (cancel, _) = at(&r, 59_990.0, 60_000.0, fair(60_005.0));
        assert_eq!(cancel, vec![1], "over its stand-back line: moved");
    }

    #[test]
    fn the_way_back_stays_where_the_book_came_toward_it_but_never_under_fair() {
        let mut r = run();
        let st = s();
        r.inventory = 0.0075;
        r.quotes = vec![Quote { id: 9, side: -1, qty: 0.0075, price: 60_010.0, filled: 0.0, unseen: 0 }];
        let at = |r: &Run, bid: f64, ask: f64, f: Option<Fair>| {
            let w = r.wanted(bid, ask, f, &spec(), &st);
            r.plan_within(&w, spec().lot, 1.0, r.keen_limits(f, &spec(), &st))
        };
        // the market rises: the sell at 60,010 is now the best ask, over fair: it stays, and fills
        // first, closing at a price over fair
        let (cancel, place) = at(&r, 60_010.0, 60_020.0, fair(60_008.0));
        assert!(cancel.is_empty() && place.is_empty(), "{cancel:?} {place:?}");
        // fair is over it: selling there would lose, it moves up to fair
        let (cancel, place) = at(&r, 60_010.0, 60_020.0, fair(60_012.0));
        assert_eq!(cancel, vec![9]);
        orders(&place, &[(-1, 0.0075, 60_020.0)]);
    }

    #[test]
    fn with_the_budget_busy_a_quote_keener_than_wanted_but_safe_is_no_risk() {
        let mut r = run();
        let st = s();
        r.quotes = vec![Quote { id: 1, side: 1, qty: 0.0075, price: 60_000.0, filled: 0.0, unseen: 0 }];
        // the strict plan would cancel it (keener than the new bid); with the limits it is kept,
        // and even if cancelled for another reason it would not be urgent
        let w = r.wanted(59_990.0, 60_000.0, fair(60_005.0), &spec(), &st);
        let limits = r.keen_limits(fair(60_005.0), &spec(), &st);
        assert!(r.urgent_within(&w, &[1], spec().lot, limits).is_empty());
        assert_eq!(r.urgent(&w, &[1], spec().lot), vec![1], "without fair, keener is urgent");
        // fair under it: urgent
        let w = r.wanted(59_990.0, 60_000.0, fair(59_980.0), &spec(), &st);
        let limits = r.keen_limits(fair(59_980.0), &spec(), &st);
        assert_eq!(r.urgent_within(&w, &[1], spec().lot, limits), vec![1]);
    }

    #[test]
    fn with_the_budget_busy_only_the_quotes_that_are_a_risk_are_cancelled() {
        let mut r = run();
        r.quotes = vec![
            Quote { id: 1, side: 1, qty: 0.0075, price: 60_000.0, filled: 0.0, unseen: 0 },
            Quote { id: 2, side: -1, qty: 0.0074, price: 60_010.0, filled: 0.0, unseen: 0 },
        ];
        let urgent = |r: &Run, bid: f64, ask: f64, f: Option<Fair>| {
            let w = r.wanted(bid, ask, f, &spec(), &s());
            let (cancel, _) = r.plan(&w, spec().lot, 1.0);
            r.urgent(&w, &cancel, spec().lot)
        };
        // the bid came up 8: the buy is behind by more than the requote and is to move, but it
        // is no risk, so it waits for the budget
        let w = r.wanted(60_008.0, 60_010.0, None, &spec(), &s());
        let (cancel, _) = r.plan(&w, spec().lot, 1.0);
        assert_eq!(cancel, vec![1]);
        assert!(r.urgent(&w, &cancel, spec().lot).is_empty());
        // up 10: the old sell now sits on the bid, where it would be hit
        assert_eq!(urgent(&r, 60_010.0, 60_020.0, None), vec![2]);
        // the sell is now keener than wanted (under the ask): it goes at once; the buy waits
        assert_eq!(urgent(&r, 60_005.0, 60_015.0, None), vec![2]);
        // the outside price fell: the buy would be hit
        assert_eq!(urgent(&r, 60_000.0, 60_010.0, fair(59_975.0)), vec![1]);
        // a pause or a trade of the user's own wants no quotes: every quote goes
        let (cancel, _) = r.plan(&[], spec().lot, 1.0);
        assert_eq!(r.urgent(&[], &cancel, spec().lot), vec![1, 2]);
        // holding: the buy (it would add to the position) goes, and a way back larger than what
        // it holds would carry it past flat
        r.inventory = 0.0030;
        assert_eq!(urgent(&r, 60_000.0, 60_010.0, None), vec![1, 2], "the sell of 0.0074 is more than the 0.0030 held");
        r.quotes[1].qty = 0.0020;
        assert_eq!(urgent(&r, 60_000.0, 60_010.0, None), vec![1], "a smaller way back can wait");
    }

    #[test]
    fn a_leg_never_counts_more_than_the_account_holds_on_its_side() {
        assert_eq!(own_part(0.002, 0.012), 0.002, "the user's own trade on the same side stays theirs");
        assert_eq!(own_part(0.002, 0.001), 0.001, "their trade took part of it");
        assert_eq!(own_part(0.002, 0.0), 0.0, "their close took all of it");
        assert_eq!(own_part(0.002, -0.01), 0.0, "the account is the other way now");
        assert_eq!(own_part(-0.002, -0.0005), -0.0005);
        assert_eq!(own_part(0.0, 0.01), 0.0, "flat stays flat");
    }

    #[test]
    fn what_the_venue_says_is_taken_in_once() {
        let mut r = run();
        r.quotes = vec![Quote { id: 1, side: 1, qty: 0.0075, price: 60_000.0, filled: 0.0, unseen: 0 }];
        assert_eq!(r.absorb(&[OrderState { id: 1, filled: 0.003, live: true, fee: None }]), vec![(1, 0.003, 60_000.0)]);
        assert_eq!((r.inventory, r.quotes[0].filled, r.fills), (0.003, 0.003, 0));
        assert!(r.absorb(&[OrderState { id: 1, filled: 0.003, live: true, fee: None }]).is_empty(), "the same fill read twice counts once");
        r.leaving = std::mem::take(&mut r.quotes);
        r.absorb(&[OrderState { id: 1, filled: 0.0075, live: false, fee: Some(0.25) }, OrderState { id: 9, filled: 1.0, live: false, fee: Some(9.0) }]);
        assert!((r.inventory - 0.0075).abs() < 1e-12 && r.fills == 1 && r.fees_usd == 0.25 && r.leaving.is_empty(), "{r:?}");
    }

    #[test]
    fn the_replies_one_line_each() {
        let mut btc = Run::new("ana", "BTC", "PopDEX", 10, 0, 100.0, 25.0, 0.0);
        let mut gold = Run::new("ana", "XAU", "PopDEX", 10, 0, 100.0, 25.0, 0.0);
        assert!(
            started_reply(&[btc.clone()], &[], &s()).contains("\n💵 Quotes: $25.00 a side, from your $100.00 balance\n"),
            "no room to grow: no ceiling named"
        );
        btc.cap_usd = 227.27;
        gold.cap_usd = 90.0;
        assert!(
            started_reply(&[btc.clone(), gold.clone()], &[], &s()).contains("$25.00 a side to start, up to $200 where fills go well"),
            "the setting caps it"
        );
        btc.cap_usd = 90.9;
        assert!(
            started_reply(&[btc.clone(), gold.clone()], &[], &s()).contains("$25.00 a side to start, up to $90 where fills go well"),
            "or the balance does"
        );
        btc.cap_usd = 227.27;
        assert_eq!(
            started_reply(&[btc.clone(), gold.clone()], &[], &s()),
            "🤖 Market making: BTC, Gold · 10x\n💵 Quotes: $25.00 a side to start, up to $200 where fills go well, from your $100.00 balance\n🧾 Maker orders only, priced from live outside prices\n🛡 Holds one quote per market at most, 10 min at most, pauses on jumps\n🛑 make stop ends it\n🏦 PopDEX"
        );
        btc.fills = 400;
        btc.traded_usd = 10_000.0;
        btc.fees_usd = 2.0;
        btc.price_pnl = 1.5;
        gold.fills = 12;
        gold.traded_usd = 12.4;
        gold.fees_usd = 0.1;
        gold.price_pnl = -0.39;
        let closed = [
            Closed { closed: Some(Reduced { qty: -0.0005, px: 61_240.0, fee: 0.0 }), left: None, uncancelled: false },
            Closed { closed: None, left: Some(0.004), uncancelled: true },
        ];
        assert_eq!(
            ended_reply(&[btc.clone(), gold.clone()], &End::User, &closed, 2 * 3_600_000 + 14 * 60_000),
            "⏹ Market making stopped\n⏱ Ran 2 h 14 min\n🔄 412 fills · $10,012.40 traded\n🎯 Closed what it held in BTC\n⚠️ 0.004 XAU from it is still open; close xau closes it\n⚠️ Its XAU quotes could not be cancelled; cancel xau cancels them\n📉 PnL: -$0.99 after $2.10 in fees\n🏦 PopDEX"
        );
        let text = ended_reply(&[btc], &End::Spent, &[Closed::default()], 90_000);
        assert!(text.starts_with("⚪ Market making ended\n📝 Your balance is spent: it can no longer carry the smallest quote\n⏱ Ran 1 min 30 s"), "{text}");
        assert_eq!((quote_fits(1_000.0, 1), quote_fits(150.0, 10), quote_fits(20.0, 1)), (454.54, 681.81, 9.09));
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
        let st = Settings { on: true, check_ms: 0, max_hold_ms: 1_000, ..Settings::default() };
        let (sig, push) = (Signals::new(), Push::off());
        let btc = Market::new("BTC");
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 1, now, 1_000.0, 25.0, 0.0);
        assert_eq!(step(&mut r, &paper, now, &st, &sig, &push, Siblings::default()).await, Step::Continue);
        assert_eq!(r.quotes.len(), 2, "{r:?}");
        // someone sells into its bid
        prices.set("BTCUSDT", 59_990.0, 60_000.0, now);
        step(&mut r, &paper, now + 10, &st, &sig, &push, Siblings::default()).await;
        assert!((r.inventory - 0.0004).abs() < 1e-12 && r.held_since_ms == Some(now + 10), "{r:?}");
        assert_eq!(r.marks.len(), 1, "the fill waits to be scored");
        // held too long, but the user has an order of their own in BTC: not closed into it
        let Ok(crate::venues::Placed::Resting(mine)) = paper.open_limit(&btc, -1, 50.0, 1, 61_000.0).await else { panic!("a resting limit") };
        step(&mut r, &paper, now + 2_000, &st, &sig, &push, Siblings::default()).await;
        assert!((r.inventory - 0.0004).abs() < 1e-12 && r.hold_closes == 0, "{r:?}");
        // their order gone: closed at the market, and the leg goes on, flat
        paper.maker_orders(&btc, &[mine.order_id], &[]).await.unwrap();
        assert_eq!(step(&mut r, &paper, now + 4_000, &st, &sig, &push, Siblings::default()).await, Step::Continue);
        assert!(r.inventory.abs() < 1e-12 && r.hold_closes == 1 && r.fills == 2, "{r:?}");
        assert_eq!(paper.position_qty(&btc).await.unwrap(), 0.0);
    }

    #[tokio::test]
    async fn beside_a_position_of_the_user_s_own_the_way_back_stays_a_quote_and_never_sticks() {
        use crate::command::Exchange;
        use crate::prices::PriceBook;
        use crate::venues::paper::Paper;
        let prices = PriceBook::default();
        let now = bot_popdex::ws::now_ms();
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now);
        let paper = Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(crate::markets::tests::fixture(0.0)), prices.clone(), 1_000.0);
        let st = Settings { on: true, check_ms: 0, max_hold_ms: 1_000, ..Settings::default() };
        let (sig, push) = (Signals::new(), Push::off());
        let btc = Market::new("BTC");
        // the user holds a long of their own; market making starts beside it
        paper.open(&btc, 1, 600.0, 1).await.unwrap();
        let theirs = paper.position_qty(&btc).await.unwrap();
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 1, now, 1_000.0, 25.0, theirs);
        step(&mut r, &paper, now, &st, &sig, &push, Siblings::default()).await;
        assert_eq!(r.quotes.len(), 2, "{r:?}");
        // someone buys its ask: the leg is short 0.0004, inside the user's long
        prices.set("BTCUSDT", 60_010.0, 60_020.0, now);
        step(&mut r, &paper, now + 10, &st, &sig, &push, Siblings::default()).await;
        assert!((r.inventory + 0.0004).abs() < 1e-12, "{r:?}");
        // held too long: a reduce-only buy cannot close a short the account does not hold (it is
        // long), so its way back (a buy quote) stays, and stays on the book check after check
        for t in [2_000, 2_010, 2_020, 4_000] {
            assert_eq!(step(&mut r, &paper, now + t, &st, &sig, &push, Siblings::default()).await, Step::Continue);
            assert!(r.quotes.len() == 1 && r.quotes[0].side > 0 && r.errors == 0, "at +{t}: {r:?}");
        }
        assert_eq!(r.hold_closes, 0);
        // and the way back fills (seen on the next read, every 5 s): flat, and the user's long
        // is as it was
        prices.set("BTCUSDT", 59_990.0, 60_000.0, now);
        step(&mut r, &paper, now + 10_000, &st, &sig, &push, Siblings::default()).await;
        assert!(r.inventory.abs() < 1e-12, "{r:?}");
        assert!((paper.position_qty(&btc).await.unwrap() - theirs).abs() < 1e-12);
    }

    #[tokio::test]
    async fn the_outside_price_closes_what_it_holds_ahead_of_a_move() {
        use crate::command::Exchange;
        use crate::prices::PriceBook;
        use crate::venues::paper::Paper;
        let prices = PriceBook::default();
        let now = bot_popdex::ws::now_ms();
        let paper = Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(crate::markets::tests::fixture(0.0)), prices.clone(), 1_000.0);
        let st = Settings { on: true, check_ms: 0, ..Settings::default() };
        let (sig, push) = (Signals::new(), Push::off());
        // a warm basis at par, PopDEX's book on the outside price
        let mut t = now - 30_000;
        while t < now {
            sig.on_book("BTC", 59_995.0, 60_005.0, t);
            sig.on_ref("BTC", 0, 60_000.0, t + 1);
            prices.set("BTCUSDT", 59_995.0, 60_005.0, t);
            t += 250;
        }
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 1, now, 1_000.0, 25.0, 0.0);
        step(&mut r, &paper, now, &st, &sig, &push, Siblings::default()).await;
        prices.set("BTCUSDT", 59_985.0, 59_995.0, now);
        step(&mut r, &paper, now + 10, &st, &sig, &push, Siblings::default()).await;
        assert!(r.inventory > 0.0, "it bought: {r:?}");
        // the outside price drops 8 bp; PopDEX's book has not moved yet
        sig.on_book("BTC", 59_985.0, 59_995.0, now + 20);
        sig.on_ref("BTC", 0, 59_952.0, now + 21);
        assert_eq!(step(&mut r, &paper, now + 30, &st, &sig, &push, Siblings::default()).await, Step::Continue);
        assert!(r.inventory.abs() < 1e-12 && r.fast_exits == 1, "closed ahead of the move: {r:?}");
    }

    #[tokio::test]
    async fn after_a_trade_it_was_not_told_of_a_failed_close_reads_the_position_and_never_sticks() {
        use crate::command::Exchange;
        use crate::prices::PriceBook;
        use crate::venues::paper::Paper;
        let prices = PriceBook::default();
        let now = bot_popdex::ws::now_ms();
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now);
        let paper = Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(crate::markets::tests::fixture(0.0)), prices.clone(), 1_000.0);
        let st = Settings { on: true, check_ms: 0, max_hold_ms: 1_000, ..Settings::default() };
        let (sig, push) = (Signals::new(), Push::off());
        let btc = Market::new("BTC");
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 1, now, 1_000.0, 25.0, 0.0);
        step(&mut r, &paper, now, &st, &sig, &push, Siblings::default()).await;
        prices.set("BTCUSDT", 59_990.0, 60_000.0, now);
        step(&mut r, &paper, now + 10, &st, &sig, &push, Siblings::default()).await;
        assert!((r.inventory - 0.0004).abs() < 1e-12, "it bought: {r:?}");
        // a short of the user's own that the leg is not told of (made on PopDEX's site, say): the
        // account is short now, and a reduce-only sell of the leg's long is turned down
        paper.open(&btc, -1, 600.0, 1).await.unwrap();
        let account = paper.position_qty(&btc).await.unwrap();
        assert!(account < 0.0);
        step(&mut r, &paper, now + 2_000, &st, &sig, &push, Siblings::default()).await;
        // the next check reads the position, sees the account no longer holds the leg's long,
        // and quotes again instead of trying the same close on every check
        for t in [2_010, 2_020, 2_030] {
            step(&mut r, &paper, now + t, &st, &sig, &push, Siblings::default()).await;
        }
        assert!(!r.rebase && r.inventory == 0.0 && r.quotes.len() == 2, "flat and quoting both sides: {r:?}");
        assert_eq!(paper.position_qty(&btc).await.unwrap(), account, "nothing opened beside it");
    }

    #[tokio::test]
    async fn a_fast_exit_beside_the_user_s_own_orders_asks_again_only_every_few_seconds() {
        use crate::command::Exchange;
        use crate::prices::PriceBook;
        use crate::venues::paper::Paper;
        let prices = PriceBook::default();
        let now = bot_popdex::ws::now_ms();
        let paper = Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(crate::markets::tests::fixture(0.0)), prices.clone(), 1_000.0);
        let st = Settings { on: true, check_ms: 0, ..Settings::default() };
        let (sig, push) = (Signals::new(), Push::off());
        let mut t = now - 30_000;
        while t < now {
            sig.on_book("BTC", 59_995.0, 60_005.0, t);
            sig.on_ref("BTC", 0, 60_000.0, t + 1);
            prices.set("BTCUSDT", 59_995.0, 60_005.0, t);
            t += 250;
        }
        let btc = Market::new("BTC");
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 1, now, 1_000.0, 25.0, 0.0);
        step(&mut r, &paper, now, &st, &sig, &push, Siblings::default()).await;
        prices.set("BTCUSDT", 59_985.0, 59_995.0, now);
        step(&mut r, &paper, now + 10, &st, &sig, &push, Siblings::default()).await;
        assert!(r.inventory > 0.0, "it bought: {r:?}");
        // the user has an order of their own in BTC; the outside price drops 8 bp
        let Ok(crate::venues::Placed::Resting(mine)) = paper.open_limit(&btc, -1, 50.0, 1, 61_000.0).await else { panic!("a resting limit") };
        let fair_at = |t: i64| {
            sig.on_book("BTC", 59_985.0, 59_995.0, t);
            sig.on_ref("BTC", 0, 59_952.0, t + 1);
        };
        fair_at(now + 20);
        step(&mut r, &paper, now + 30, &st, &sig, &push, Siblings::default()).await;
        assert!(r.fast_exits == 0 && r.exit_after_ms == now + 30 + EXIT_RETRY_MS, "never into their orders, asked again later: {r:?}");
        // their order goes; within the wait it does not ask (no read every check)
        paper.maker_orders(&btc, &[mine.order_id], &[]).await.unwrap();
        fair_at(now + 1_000);
        step(&mut r, &paper, now + 1_010, &st, &sig, &push, Siblings::default()).await;
        assert_eq!(r.fast_exits, 0, "{r:?}");
        // after it, it asks, finds none, and closes
        fair_at(now + 5_100);
        step(&mut r, &paper, now + 5_110, &st, &sig, &push, Siblings::default()).await;
        assert!(r.inventory.abs() < 1e-12 && r.fast_exits == 1, "{r:?}");
    }

    #[tokio::test]
    async fn a_stop_right_after_the_user_s_close_and_a_new_trade_leaves_their_trade_alone() {
        use crate::command::Exchange;
        use crate::prices::PriceBook;
        use crate::venues::paper::Paper;
        let prices = PriceBook::default();
        let now = bot_popdex::ws::now_ms();
        prices.set("BTCUSDT", 60_000.0, 60_010.0, now);
        let paper = Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(crate::markets::tests::fixture(0.0)), prices.clone(), 1_000.0);
        let btc = Market::new("BTC");
        // the leg held 0.0004; the user closed BTC (taking it) and bought again, all before the leg
        // read the position again
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 1, now, 1_000.0, 25.0, 0.0);
        r.apply_fill(1, 0.0004, 60_000.0);
        r.rebase = true;
        r.user_closed = true;
        paper.open(&btc, 1, 600.0, 1).await.unwrap();
        let theirs = paper.position_qty(&btc).await.unwrap();
        let c = finish(&mut r, &paper).await;
        assert!(c.closed.is_none() && c.left.is_none(), "{c:?}");
        assert_eq!(paper.position_qty(&btc).await.unwrap(), theirs, "their new trade is theirs");
    }

    #[tokio::test]
    async fn a_flickering_book_is_no_jump_when_the_outside_price_holds() {
        use crate::command::Exchange;
        use crate::prices::PriceBook;
        use crate::venues::paper::Paper;
        let prices = PriceBook::default();
        let now = bot_popdex::ws::now_ms();
        let paper = Paper::new("PopDEX paper", Exchange::PopDex, Arc::new(crate::markets::tests::fixture(0.0)), prices.clone(), 1_000.0);
        let st = Settings { on: true, check_ms: 0, ..Settings::default() };
        let (sig, push) = (Signals::new(), Push::off());
        let mut t = now - 30_000;
        while t < now {
            sig.on_book("BTC", 59_995.0, 60_005.0, t);
            sig.on_ref("BTC", 0, 60_000.0, t + 1);
            prices.set("BTCUSDT", 59_995.0, 60_005.0, t);
            t += 250;
        }
        let mut r = Run::new("ana", "BTC", "PopDEX paper", 1, now, 1_000.0, 25.0, 0.0);
        step(&mut r, &paper, now, &st, &sig, &push, Siblings::default()).await;
        // a thin top level moves the book 40 bp for a moment; outside, nothing moved
        sig.on_book("BTC", 60_235.0, 60_245.0, now + 10);
        sig.on_ref("BTC", 0, 60_000.0, now + 11);
        step(&mut r, &paper, now + 20, &st, &sig, &push, Siblings::default()).await;
        assert_eq!(r.pauses, 0, "no pause for a flicker: {r:?}");
        // a real move outside does pause
        sig.on_ref("BTC", 0, 60_300.0, now + 30);
        step(&mut r, &paper, now + 40, &st, &sig, &push, Siblings::default()).await;
        assert_eq!(r.pauses, 1, "{r:?}");
    }

    #[test]
    fn the_legs_survive_a_restart() {
        let file = std::env::temp_dir().join(format!("pins-makers-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let sig = Signals::new();
        let m = Makers::open(&file, Settings::default()).unwrap();
        m.put(run());
        m.put(Run { market: "ETH".into(), next_check_ms: 50, ..run() });
        m.put(Run { author_id: "bo".into(), next_check_ms: 60, ..run() });
        assert_eq!(m.due(10, 8, &sig), vec!["ana/BTC".to_string()], "only what is due");
        assert_eq!(m.due(100, 8, &sig), vec!["ana/ETH".to_string(), "bo/BTC".to_string()], "not one being checked");
        m.done("ana/BTC");
        let again = Makers::open(&file, Settings::default()).unwrap();
        assert_eq!(again.legs("ana").iter().map(|r| r.market.as_str()).collect::<Vec<_>>(), vec!["BTC", "ETH"]);
        assert_eq!(again.users(), vec!["ana".to_string(), "bo".to_string()]);
        assert!(again.remove("ana/BTC").is_some());
        assert_eq!(Makers::open(&file, Settings::default()).unwrap().len(), 2);
        assert!(!m.stop_checks(), "legs are still being checked");
        assert!(m.due(100, 8, &sig).is_empty(), "no new checks while stopping");
        let _ = std::fs::remove_file(&file);
    }
}
