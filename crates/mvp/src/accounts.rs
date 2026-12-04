//! The PopDEX venue of every user who can trade, kept warm for speed.
//!
//! A venue is built as soon as a user becomes ready (at start, and the moment their setup is
//! confirmed): the agent key is opened from its seal once, the account channel connects, and
//! the balance and positions sit in memory. A mention then costs one map lookup to reach its
//! venue; nothing is opened, fetched or connected on the trade path.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use alloy_primitives::Address;
use pinmaker_popdex::Network;
use pinmaker_popdex::calls::BuilderFee;
use pinmaker_popdex::rest::SharedBudget;

use crate::config::ExecMode;
use crate::crypto::MasterKey;
use crate::onboarding::Onboarding;
use crate::prices::PriceBook;
use crate::users::Users;
use crate::venues::Venue;
use crate::venues::popdex::{PopdexLive, PopdexPaper};

#[derive(Clone)]
struct Slot {
    wallet: String,
    agent: String,
    venue: Arc<dyn Venue>,
}

pub struct Accounts {
    mode: ExecMode,
    network: Network,
    prices: PriceBook,
    master: Arc<MasterKey>,
    pub users: Arc<Users>,
    fee: Option<BuilderFee>,
    fee_rate: Option<f64>,
    paper_balance_usd: f64,
    /// PopDEX's request budget for this IP, shared by every venue.
    budget: SharedBudget,
    /// X user id -> venue
    slots: RwLock<HashMap<String, Slot>>,
}

impl Accounts {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        mode: ExecMode,
        network: Network,
        prices: PriceBook,
        master: Arc<MasterKey>,
        users: Arc<Users>,
        fee: Option<BuilderFee>,
        fee_rate: Option<f64>,
        paper_balance_usd: f64,
        budget: SharedBudget,
    ) -> Self {
        Self { mode, network, prices, master, users, fee, fee_rate, paper_balance_usd, budget, slots: RwLock::default() }
    }

    /// The venue for this X account, when it can trade.
    pub fn venue(&self, x_user_id: &str) -> Option<Arc<dyn Venue>> {
        self.slots.read().expect("slots lock").get(x_user_id).map(|s| s.venue.clone())
    }

    /// Puts `venue` in place for an X account directly, until the next `sync` (tests and tools).
    pub fn set_venue(&self, x_user_id: &str, wallet: &str, venue: Arc<dyn Venue>) {
        let slot = Slot { wallet: wallet.to_lowercase(), agent: String::new(), venue };
        self.slots.write().expect("slots lock").insert(x_user_id.to_string(), slot);
    }

    /// How many users can trade now.
    pub fn ready(&self) -> usize {
        self.slots.read().expect("slots lock").len()
    }

    /// Why a linked X account cannot trade, for the reply; None for accounts nobody linked.
    pub fn blocked(&self, x_user_id: &str, now_ms: i64) -> Option<&'static str> {
        self.users.by_x(x_user_id).map(|u| u.blocked(now_ms, self.fee_rate).unwrap_or("Pinmaker is still getting your account ready; try again in a moment"))
    }

    /// Brings the venues in line with the users: builds one for each user who became able to
    /// trade (or whose agent changed), drops the rest. Returns how many are ready.
    pub fn sync(&self, now_ms: i64) -> usize {
        let ready = self.users.tradeable(now_ms, self.fee_rate);
        // venues that stay are copied over first, so lookups never miss while this runs
        let mut next: HashMap<String, Slot> = {
            let slots = self.slots.read().expect("slots lock");
            ready
                .iter()
                .filter_map(|x| {
                    let u = self.users.by_x(x)?;
                    let agent = u.agent.as_ref().map(|a| a.address.clone()).unwrap_or_default();
                    slots.get(x).filter(|s| s.wallet == u.wallet && s.agent == agent).map(|s| (x.clone(), s.clone()))
                })
                .collect()
        };
        for x in &ready {
            if next.contains_key(x) {
                continue;
            }
            let Some(u) = self.users.by_x(x) else { continue };
            let agent = u.agent.as_ref().map(|a| a.address.clone()).unwrap_or_default();
            let venue: Arc<dyn Venue> = match self.mode {
                ExecMode::Paper => Arc::new(PopdexPaper::new(self.prices.clone(), self.paper_balance_usd)),
                ExecMode::Live => {
                    let built = Onboarding::open_agent(&self.master, &u).and_then(|key| {
                        let account: Address = u.wallet.parse().map_err(|_| "bad wallet".to_string())?;
                        PopdexLive::new(self.network, account, key, self.prices.clone(), self.fee, self.budget.clone())
                    });
                    match built {
                        Ok(v) => Arc::new(v),
                        Err(e) => {
                            tracing::error!("could not prepare trading for {}: {e}", u.wallet);
                            continue;
                        }
                    }
                }
            };
            tracing::info!("trading ready for @{} ({})", u.x.as_ref().map(|x| x.handle.as_str()).unwrap_or(""), u.wallet);
            next.insert(x.clone(), Slot { wallet: u.wallet.clone(), agent, venue });
        }
        let n = next.len();
        *self.slots.write().expect("slots lock") = next;
        n
    }
}
