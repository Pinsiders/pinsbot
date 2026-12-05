//! Every ready user's venue, kept warm for speed: PopDEX, on the user's own account through
//!
//! A venue is built as soon as a user becomes ready on it (at start, and the moment their
//! setup is confirmed): the agent key is opened from its seal once. A mention then costs one
//! map lookup to reach its venue; no key is opened on the trade path.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use alloy_primitives::Address;
use bot_popdex::Network;
use bot_popdex::calls::BuilderFee;
use bot_popdex::rest::SharedBudget;

use crate::command::Exchange;
use crate::config::ExecMode;
use crate::crypto::MasterKey;
use crate::markets::{Market, Markets};
use crate::onboarding::Onboarding;
use crate::prices::PriceBook;
use crate::users::{Terms, User, Users};
use crate::venues::paper::Paper;
use crate::venues::popdex::PopdexLive;
use crate::venues::{Venue, is_active};

/// What PopDEX venues are built from.
pub struct PopdexSide {
    pub network: Network,
    pub markets: Arc<Markets>,
    pub prices: PriceBook,
    pub fee: Option<BuilderFee>,
    /// The Builder fee on market making orders (`BOT_MAKER_BUILDER_FEE`, 0.002% by default).
    pub maker_fee: Option<BuilderFee>,
    /// PopDEX's request budget for this IP, shared by every venue.
    pub budget: SharedBudget,
    /// One HTTP client for all of PopDEX, so every venue trades on a warm connection.
    pub http: reqwest::Client,
}

    pub prices: PriceBook,
    pub fee: Option<Builder>,
}

#[derive(Clone)]
struct Slot {
    wallet: String,
    agent: String,
    venue: Arc<dyn Venue>,
}

#[derive(Clone, Default)]
struct UserSlots {
    popdex: Option<Slot>,
}

impl UserSlots {
    fn get(&self, e: Exchange) -> Option<&Slot> {
        match e {
            Exchange::PopDex => self.popdex.as_ref(),
            _ => None,
        }
    }

    fn put(&mut self, e: Exchange, s: Slot) {
        match e {
            Exchange::PopDex => self.popdex = Some(s),
            _ => {}
        }
    }

    fn any(&self) -> bool {
    }
}

pub struct Accounts {
    mode: ExecMode,
    master: Arc<MasterKey>,
    pub users: Arc<Users>,
    terms: Terms,
    paper_balance_usd: f64,
    popdex: PopdexSide,
    /// X user id -> that user's venues
    slots: RwLock<HashMap<String, UserSlots>>,
}

fn agent_of(u: &User, e: Exchange) -> String {
    a.map(|a| a.address.clone()).unwrap_or_default()
}

impl Accounts {
    pub fn new(
        mode: ExecMode,
        master: Arc<MasterKey>,
        users: Arc<Users>,
        terms: Terms,
        paper_balance_usd: f64,
        popdex: PopdexSide,
    ) -> Self {
    }

    pub fn terms(&self) -> &Terms {
        &self.terms
    }

    /// PopDEX's catalog: every market the parser and the venues know.
    pub fn catalog(&self) -> &Markets {
        &self.popdex.markets
    }

    /// Whether this X account can trade anywhere now.
    pub fn has_venue(&self, x_user_id: &str) -> bool {
        self.slots.read().expect("slots lock").get(x_user_id).is_some_and(UserSlots::any)
    }

    /// The venue for a trade by this X account on the exchange the post `named`, or the
    pub fn pick(&self, x_user_id: &str, named: Option<Exchange>, now_ms: i64) -> Result<Arc<dyn Venue>, String> {
        let e = named.unwrap_or(self.terms.default_venue());
            return Err(format!("{} is not active on PINS; PINS trades on PopDEX only", e.name()));
        }
        let venue = self.slots.read().expect("slots lock").get(x_user_id).and_then(|s| s.get(e)).map(|s| s.venue.clone());
        if let Some(v) = venue {
            return Ok(v);
        }
        Err(self
            .users
            .by_x(x_user_id)
            .and_then(|u| u.blocked_on(e, now_ms, &self.terms))
            .unwrap_or("PINS is still getting your account ready; try again in a moment")
            .to_string())
    }

    /// Whether `e` lists `m` (in its catalog as last loaded).
    pub fn listed(&self, e: Exchange, m: &Market) -> bool {
        match e {
            Exchange::PopDex => self.popdex.markets.get(m).is_ok(),
        }
    }

    /// Puts `venue` in place for an X account directly, until the next `sync` (tests and tools).
    pub fn set_venue(&self, x_user_id: &str, wallet: &str, venue: Arc<dyn Venue>) {
        let e = venue.exchange();
        let slot = Slot { wallet: wallet.to_lowercase(), agent: String::new(), venue };
        self.slots.write().expect("slots lock").entry(x_user_id.to_string()).or_default().put(e, slot);
    }

    /// How many users can trade now, anywhere.
    pub fn ready(&self) -> usize {
        self.slots.read().expect("slots lock").values().filter(|s| s.any()).count()
    }

    fn build(&self, u: &User, e: Exchange) -> Result<Arc<dyn Venue>, String> {
        let wallet: Address = u.wallet.parse().map_err(|_| "bad wallet".to_string())?;
        match (self.mode, e) {
            }
            (ExecMode::Paper, _) => {
                Ok(Arc::new(Paper::new("PopDEX paper", e, self.popdex.markets.clone(), self.popdex.prices.clone(), self.paper_balance_usd)))
            }
            }
            (ExecMode::Live, _) => {
                let p = &self.popdex;
                let key = Onboarding::open_agent(&self.master, u)?;
                let venue = PopdexLive::new(p.network, wallet, key, p.markets.clone(), p.prices.clone(), p.fee, p.budget.clone(), p.http.clone())?;
                Ok(Arc::new(venue.with_maker_fee(p.maker_fee)))
            }
        }
    }

    /// Brings the venues in line with the users: builds one for each venue a user became able
    /// to trade on (or whose agent changed), drops the rest. Returns how many users are ready.
    pub fn sync(&self, now_ms: i64) -> usize {
        let users = self.users.all();
        // venues that stay are copied over first, so lookups never miss while this runs
        let old = self.slots.read().expect("slots lock").clone();
        let mut next: HashMap<String, UserSlots> = HashMap::new();
        for u in &users {
            let Some(x) = u.x.as_ref().map(|x| x.user_id.clone()) else { continue };
            for &e in venues {
                if !u.ready_on(e, now_ms, &self.terms) {
                    continue;
                }
                let agent = agent_of(u, e);
                let kept = old.get(&x).and_then(|s| s.get(e)).filter(|s| s.wallet == u.wallet && s.agent == agent).cloned();
                let slot = match kept {
                    Some(s) => s,
                    None => match self.build(u, e) {
                        Ok(venue) => {
                            tracing::info!("{} ready for @{} ({})", e.name(), u.x.as_ref().map(|x| x.handle.as_str()).unwrap_or(""), u.wallet);
                            Slot { wallet: u.wallet.clone(), agent, venue }
                        }
                        Err(err) => {
                            tracing::error!("could not prepare {} trading for {}: {err}", e.name(), u.wallet);
                            continue;
                        }
                    },
                };
                next.entry(x.clone()).or_default().put(e, slot);
            }
        }
        let n = next.values().filter(|s| s.any()).count();
        *self.slots.write().expect("slots lock") = next;
        n
    }
}
