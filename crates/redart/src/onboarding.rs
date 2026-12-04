//! Onboarding: sign in with the wallet, link the X account, approve the trading agent,
//! authorize the Builder fee, and leave. HTTP-free so it is tested directly; `web.rs` serves
//! it.
//!
//! - **The user's wallet signs every setup call, and the page sends it.** This server never
//!   signs or sends for the user's wallet. For each call it hands out the exact `(to, data)`.
//!   The page gets EIP-712 typed data for it, the wallet signs, and the page sends the 0x7f
//!   transaction to PopDEX's RPC. `confirm` then reads PopDEX's REST to see what took effect.
//!   `typed_data` and `encode` accept only calls prepared for that wallet, and `encode` checks
//!   the signature is the wallet's.
//! - **Linking X:** the wallet asks for a one-time code and posts it from X
//!   (`@bot #redartlink CODE`). The post proves control of the X account. The wallet then
//!   confirms on the site, so a guessed code can never attach someone else's X account to a
//!   wallet.
//! - **The agent:** a fresh key per approval, sealed at once (`crypto.rs`). It is approved as
//!   `REDART` on the user's own account only (`isGlobal = false`), using one of the
//!   account's 10 agent slots, and rotated with `replaceAgent`, never re-approved. PopDEX
//!   agents can trade and cancel but cannot withdraw or transfer.
//! - **The fee:** `authorizeBuilder(ours, spot 0, futures = our rate)`, exactly our rate and
//!   nothing on spot.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use alloy_primitives::{Address, Bytes, Signature, U256};
use alloy_signer_local::PrivateKeySigner;
use redart_popdex::Network;
use redart_popdex::calls::{self, Call};
use redart_popdex::eip712::{self, UserAction};
use redart_popdex::rest::RestClient;
use serde_json::{Value, json};
use tokio::sync::Notify;
use zeroize::Zeroize;

use crate::crypto::{MasterKey, agent_aad, random_bytes};
use crate::siwe;
use crate::users::{Agent, AgentStatus, User, Users, XLink};

/// The one agent name redart uses on every account.
pub const AGENT_NAME: &str = "REDART";
pub const LINK_TAG: &str = "#redartlink";
pub const ROLE: &str = "trading";
const CODE_TTL_MS: i64 = 15 * 60_000;
/// PopDEX accepts an initial nonce up to an hour old; a pending agent is replaced before that.
const PENDING_AGENT_TTL_MS: i64 = 50 * 60_000;
/// An agent this close to expiring is offered a renewal.
const RENEW_BEFORE_MS: i64 = 7 * 86_400_000;
const PREPARED_TTL_MS: i64 = 60 * 60_000;
const MAX_AGENTS: usize = 10;
const MAX_NONCES: usize = 10_000;
const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 10;

/// Who may link an X account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Linkers {
    Anyone,
    Only(HashSet<String>),
}

impl Linkers {
    fn allows(&self, x_user_id: &str) -> bool {
        match self {
            Self::Anyone => true,
            Self::Only(ids) => ids.contains(x_user_id),
        }
    }
}

/// redart's Builder fee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fee {
    pub builder: Address,
    /// Decimal fraction, e.g. "0.001" = 0.1% of each fill.
    pub rate: String,
    pub rate_fixed: U256,
}

impl Fee {
    pub fn rate_f64(&self) -> f64 {
        self.rate.parse().unwrap_or(0.0)
    }
}

/// A refusal with the HTTP status that fits it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub status: u16,
    pub msg: String,
}

impl Fail {
    pub fn bad(msg: impl Into<String>) -> Self {
        Self { status: 400, msg: msg.into() }
    }
    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self { status: 401, msg: msg.into() }
    }
    pub fn conflict(msg: impl Into<String>) -> Self {
        Self { status: 409, msg: msg.into() }
    }
    pub fn upstream(msg: impl Into<String>) -> Self {
        Self { status: 502, msg: msg.into() }
    }
    pub fn internal(msg: impl Into<String>) -> Self {
        Self { status: 500, msg: msg.into() }
    }
}

pub type Res<T> = Result<T, Fail>;

pub struct Onboarding {
    pub users: Arc<Users>,
    master: Arc<MasterKey>,
    rest: RestClient,
    network: Network,
    pub fee: Option<Fee>,
    pub bot_handle: String,
    agent_days: i64,
    linkers: Linkers,
    /// code -> (wallet, created)
    codes: Mutex<HashMap<String, (String, i64)>>,
    /// SIWE nonce -> issued
    nonces: Mutex<HashMap<String, i64>>,
    /// wallet -> calls handed out, with when
    prepared: Mutex<HashMap<String, Vec<(Call, i64)>>>,
    /// Told whenever someone may have started or stopped being able to trade.
    pub changed: Arc<Notify>,
}

fn call_json(c: &Call) -> Value {
    json!({"to": format!("{:#x}", c.to), "data": format!("{}", c.data)})
}

fn addr(s: &str) -> Res<Address> {
    s.parse().map_err(|_| Fail::bad("bad address"))
}

fn lower(a: &str) -> String {
    a.to_lowercase()
}

impl Onboarding {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        users: Arc<Users>,
        master: Arc<MasterKey>,
        rest: RestClient,
        network: Network,
        fee: Option<Fee>,
        bot_handle: &str,
        agent_days: i64,
        linkers: Linkers,
    ) -> Self {
        Self {
            users,
            master,
            rest,
            network,
            fee,
            bot_handle: bot_handle.to_string(),
            agent_days,
            linkers,
            codes: Mutex::default(),
            nonces: Mutex::default(),
            prepared: Mutex::default(),
            changed: Arc::new(Notify::new()),
        }
    }

    pub fn network(&self) -> Network {
        self.network
    }

    fn fee_rate(&self) -> Option<f64> {
        self.fee.as_ref().map(Fee::rate_f64)
    }

    // -- sign in ------------------------------------------------------------------------

    pub fn nonce(&self, now_ms: i64) -> Res<String> {
        let n = hex::encode(random_bytes::<16>().map_err(Fail::internal)?);
        let mut all = self.nonces.lock().expect("nonce lock");
        all.retain(|_, at| now_ms - *at <= siwe::NONCE_MAX_AGE_MS);
        if all.len() >= MAX_NONCES {
            return Err(Fail { status: 429, msg: "too many sign-ins in progress; try again in a minute".into() });
        }
        all.insert(n.clone(), now_ms);
        Ok(n)
    }

    /// Checks the signed message and uses up its nonce. Returns the wallet.
    pub fn sign_in(&self, message: &str, signature: &str, domain: &str, now_ms: i64) -> Res<String> {
        let (wallet, m) = siwe::verify(message, signature, domain, now_ms).map_err(Fail::unauthorized)?;
        let issued = self.nonces.lock().expect("nonce lock").remove(&m.nonce);
        if !issued.is_some_and(|at| now_ms - at <= siwe::NONCE_MAX_AGE_MS) {
            return Err(Fail::unauthorized("the sign-in nonce is unknown, used or expired"));
        }
        self.users.update(&wallet, now_ms, |_, _| Ok(())).map_err(Fail::internal)?;
        self.users.audit(now_ms, &wallet, "sign_in", json!({"chain_id": m.chain_id}));
        Ok(wallet)
    }

    // -- status -------------------------------------------------------------------------

    pub fn status(&self, wallet: &str, now_ms: i64) -> Value {
        let u = self.users.get(wallet);
        let blocked = u.as_ref().map_or(Some("not signed in"), |u| u.blocked(now_ms, self.fee_rate()));
        let link = |x: &Option<XLink>| x.as_ref().map(|x| json!({"handle": x.handle, "user_id": x.user_id}));
        json!({
            "wallet": lower(wallet),
            "x": u.as_ref().and_then(|u| link(&u.x)),
            "x_pending": u.as_ref().and_then(|u| link(&u.x_pending)),
            "agent": u.as_ref().and_then(|u| u.agent.as_ref()).map(|a| json!({"address": a.address, "status": a.status, "expires_at_ms": a.expires_at_ms})),
            "fee": self.fee.as_ref().map(|f| json!({"rate": f.rate, "builder": format!("{:#x}", f.builder), "authorized": u.as_ref().is_some_and(|u| u.builder_cap.as_deref().and_then(|c| c.parse::<f64>().ok()).is_some_and(|c| c + 1e-12 >= f.rate_f64()))})),
            "ready": blocked.is_none(),
            "blocked": blocked,
        })
    }

    // -- X link -------------------------------------------------------------------------

    pub fn link_code(&self, wallet: &str, now_ms: i64) -> Res<Value> {
        let raw = random_bytes::<CODE_LEN>().map_err(Fail::internal)?;
        let code: String = raw.iter().map(|b| CODE_ALPHABET[*b as usize % CODE_ALPHABET.len()] as char).collect();
        let mut codes = self.codes.lock().expect("codes lock");
        codes.retain(|_, (w, at)| now_ms - *at <= CODE_TTL_MS && *w != lower(wallet));
        codes.insert(code.clone(), (lower(wallet), now_ms));
        let text = format!("@{} {LINK_TAG} {code}", self.bot_handle);
        Ok(json!({"code": code, "text": text, "expires_ms": now_ms + CODE_TTL_MS}))
    }

    /// The link code in a post, if it is a link post.
    pub fn code_in(text: &str) -> Option<String> {
        let mut words = text.split_whitespace();
        words.by_ref().find(|w| w.eq_ignore_ascii_case(LINK_TAG))?;
        let code = words.next()?.trim_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_uppercase();
        (code.len() == CODE_LEN && code.bytes().all(|b| CODE_ALPHABET.contains(&b))).then_some(code)
    }

    /// A post carrying a link code arrived from X account `x_user_id`. Returns the wallet it
    /// is now waiting on, when the code was valid.
    pub fn offer_link(&self, text: &str, x_user_id: &str, handle: &str, posted_ms: Option<i64>, now_ms: i64) -> Option<String> {
        let code = Self::code_in(text)?;
        if !self.linkers.allows(x_user_id) {
            tracing::info!("link post from {x_user_id} ignored: not on REDART_ALLOWED_AUTHORS");
            return None;
        }
        let (wallet, created) = {
            let mut codes = self.codes.lock().expect("codes lock");
            let (wallet, created) = codes.get(&code).cloned()?;
            // posted after the code existed (a minute of clock skew), within its lifetime
            if now_ms - created > CODE_TTL_MS || posted_ms.is_some_and(|p| p + 60_000 < created) {
                return None;
            }
            codes.remove(&code);
            (wallet, created)
        };
        let link = XLink { user_id: x_user_id.to_string(), handle: handle.to_string(), at_ms: now_ms };
        match self.users.update(&wallet, now_ms, |all, w| {
            all.get_mut(w).ok_or("no such user")?.x_pending = Some(link);
            Ok(())
        }) {
            Ok(_) => {
                self.users.audit(now_ms, &wallet, "x.posted_code", json!({"x_user_id": x_user_id, "handle": handle, "code_age_ms": now_ms - created}));
                Some(wallet)
            }
            Err(e) => {
                tracing::error!("could not record the X link for {wallet}: {e}");
                None
            }
        }
    }

    /// The wallet confirms the X account that posted its code.
    pub fn confirm_link(&self, wallet: &str, now_ms: i64) -> Res<Value> {
        let (x, _) = self
            .users
            .update(wallet, now_ms, |all, w| {
                let x = all.get_mut(w).and_then(|u| u.x_pending.take()).ok_or("no X account is waiting for confirmation")?;
                // one X account trades one wallet: it leaves any other
                for (other, u) in all.iter_mut() {
                    if other != w {
                        if u.x.as_ref().is_some_and(|o| o.user_id == x.user_id) {
                            u.x = None;
                        }
                        if u.x_pending.as_ref().is_some_and(|o| o.user_id == x.user_id) {
                            u.x_pending = None;
                        }
                    }
                }
                let u = all.get_mut(w).ok_or("no such user")?;
                u.x = Some(XLink { at_ms: now_ms, ..x.clone() });
                Ok(x)
            })
            .map_err(Fail::conflict)?;
        self.users.audit(now_ms, wallet, "x.linked", json!({"x_user_id": x.user_id, "handle": x.handle}));
        self.changed.notify_one();
        Ok(self.status(wallet, now_ms))
    }

    pub fn unlink(&self, wallet: &str, now_ms: i64) -> Res<Value> {
        self.users
            .update(wallet, now_ms, |all, w| {
                let u = all.get_mut(w).ok_or("no such user")?;
                u.x = None;
                u.x_pending = None;
                Ok(())
            })
            .map_err(Fail::internal)?;
        self.users.audit(now_ms, wallet, "x.unlinked", json!({}));
        self.changed.notify_one();
        Ok(self.status(wallet, now_ms))
    }

    // -- setup calls --------------------------------------------------------------------

    fn hand_out(&self, wallet: &str, call: &Call, now_ms: i64) {
        let mut p = self.prepared.lock().expect("prepared lock");
        let list = p.entry(lower(wallet)).or_default();
        list.retain(|(c, at)| now_ms - *at <= PREPARED_TTL_MS && c != call);
        list.push((call.clone(), now_ms));
    }

    fn was_handed_out(&self, wallet: &str, to: Address, data: &Bytes, now_ms: i64) -> bool {
        self.prepared
            .lock()
            .expect("prepared lock")
            .get(&lower(wallet))
            .is_some_and(|l| l.iter().any(|(c, at)| c.to == to && &c.data == data && now_ms - *at <= PREPARED_TTL_MS))
    }

    /// The agent setup call this wallet should sign now, or None when its agent is fine.
    pub async fn prepare_agent(&self, wallet: &str, now_ms: i64) -> Res<Option<Value>> {
        let owner = addr(wallet)?;
        let listed = self.rest.agents(owner).await.map_err(|e| Fail::upstream(format!("PopDEX: {e}")))?;
        let ours_on_popdex = listed.iter().find(|r| r.name.as_deref().map(str::trim) == Some(AGENT_NAME)).map(|r| lower(&r.agent));
        let user = self.users.get(wallet);
        let current = user.as_ref().and_then(|u| u.agent.clone());
        let listed_ok = |a: &str| listed.iter().any(|r| lower(&r.agent) == a && !r.is_expired.unwrap_or(false));
        let expires = now_ms + self.agent_days * 86_400_000;

        // an active agent that is still on PopDEX: renew it when it is close to expiring
        if let Some(a) = current.as_ref().filter(|a| a.status == AgentStatus::Active && a.sealed.is_some() && listed_ok(&a.address)) {
            if a.expires_at_ms - now_ms > RENEW_BEFORE_MS {
                return Ok(None);
            }
            let call = calls::update_agent_expiration(addr(&a.address)?, expires as u64);
            self.hand_out(wallet, &call, now_ms);
            return Ok(Some(json!({"kind": "renew_agent", "call": call_json(&call), "expires_at_ms": expires})));
        }
        // a pending agent prepared recently, against the same PopDEX state: hand out the same call
        if let Some(a) = current
            .as_ref()
            .filter(|a| a.status == AgentStatus::Pending && a.sealed.is_some() && now_ms - a.created_ms < PENDING_AGENT_TTL_MS && a.replaces == ours_on_popdex)
        {
            let new = addr(&a.address)?;
            let call = match &a.replaces {
                Some(old) => calls::replace_agent(addr(old)?, new, a.expires_at_ms as u64, a.created_ms as u64),
                None => calls::approve_agent(new, owner, AGENT_NAME, a.expires_at_ms as u64, a.created_ms as u64).map_err(|e| Fail::internal(e.to_string()))?,
            };
            self.hand_out(wallet, &call, now_ms);
            return Ok(Some(
                json!({"kind": if a.replaces.is_some() { "replace_agent" } else { "approve_agent" }, "agent": a.address, "call": call_json(&call), "expires_at_ms": a.expires_at_ms}),
            ));
        }
        if ours_on_popdex.is_none() && listed.len() >= MAX_AGENTS {
            return Err(Fail::conflict("your PopDEX account already has 10 agents; remove one in PopDEX first"));
        }
        // a fresh key, sealed before anything else happens with it
        let key = PrivateKeySigner::random();
        let agent = lower(&format!("{:#x}", key.address()));
        let mut secret = key.to_bytes();
        let sealed = self.master.seal(secret.as_slice(), &agent_aad(wallet, &agent, ROLE));
        secret.0.zeroize();
        drop(key);
        let sealed = sealed.map_err(Fail::internal)?;
        let new = addr(&agent)?;
        let call = match &ours_on_popdex {
            // PopDEX names are unique per account: an old REDART agent is rotated, never approved twice
            Some(old) => calls::replace_agent(addr(old)?, new, expires as u64, now_ms as u64),
            None => calls::approve_agent(new, owner, AGENT_NAME, expires as u64, now_ms as u64).map_err(|e| Fail::internal(e.to_string()))?,
        };
        let record = Agent {
            address: agent.clone(),
            sealed: Some(sealed),
            status: AgentStatus::Pending,
            created_ms: now_ms,
            expires_at_ms: expires,
            replaces: ours_on_popdex.clone(),
        };
        self.users
            .update(wallet, now_ms, |all, w| {
                all.get_mut(w).ok_or("no such user")?.agent = Some(record);
                Ok(())
            })
            .map_err(Fail::internal)?;
        self.users.audit(now_ms, wallet, "agent.created", json!({"agent": agent, "replaces": ours_on_popdex, "expires_at_ms": expires}));
        self.hand_out(wallet, &call, now_ms);
        Ok(Some(
            json!({"kind": if ours_on_popdex.is_some() { "replace_agent" } else { "approve_agent" }, "agent": agent, "call": call_json(&call), "expires_at_ms": expires}),
        ))
    }

    /// The fee authorization this wallet should sign now, or None when it is in place (or no
    /// fee is charged).
    pub async fn prepare_fee(&self, wallet: &str, now_ms: i64) -> Res<Option<Value>> {
        let Some(fee) = &self.fee else { return Ok(None) };
        let cap = self.builder_cap(wallet).await?;
        if cap.as_deref().and_then(|c| c.parse::<f64>().ok()).is_some_and(|c| c + 1e-12 >= fee.rate_f64()) {
            return Ok(None);
        }
        let call = calls::authorize_builder(fee.builder, fee.rate_fixed);
        self.hand_out(wallet, &call, now_ms);
        Ok(Some(json!({"kind": "authorize_fee", "rate": fee.rate, "call": call_json(&call)})))
    }

    async fn builder_cap(&self, wallet: &str) -> Res<Option<String>> {
        let Some(fee) = &self.fee else { return Ok(None) };
        let ours = format!("{:#x}", fee.builder);
        let list = self.rest.authorized_builders(addr(wallet)?).await.map_err(|e| Fail::upstream(format!("PopDEX: {e}")))?;
        Ok(list.into_iter().find(|b| lower(&b.builder_wallet_id) == ours).map(|b| b.futures_max_fee_rate))
    }

    /// Reads PopDEX and records what took effect: the agent's approval, renewal or removal,
    /// and the fee authorization.
    pub async fn confirm(&self, wallet: &str, now_ms: i64) -> Res<Value> {
        let listed = self.rest.agents(addr(wallet)?).await.map_err(|e| Fail::upstream(format!("PopDEX: {e}")))?;
        let cap = self.builder_cap(wallet).await?;
        let before = self.users.get(wallet).map(|u| u.blocked(now_ms, self.fee_rate()).is_none());
        let (changes, user) = self
            .users
            .update(wallet, now_ms, |all, w| {
                let u = all.get_mut(w).ok_or("no such user")?;
                let mut changes = Vec::new();
                if let Some(a) = u.agent.as_mut() {
                    let row = listed.iter().find(|r| lower(&r.agent) == a.address);
                    let expiry = row.and_then(|r| r.expires_at.parse::<i64>().ok()).map(|e| if e == 0 { i64::MAX / 2 } else { e });
                    let usable = row.is_some_and(|r| !r.is_expired.unwrap_or(false) && r.agent_type.as_deref().is_none_or(|t| t == "0"));
                    let next = match (a.status, row.is_some(), usable) {
                        // a revoked agent's key is gone; it never comes back
                        (AgentStatus::Revoked, _, _) => AgentStatus::Revoked,
                        (_, true, true) => AgentStatus::Active,
                        // not approved yet
                        (AgentStatus::Pending, false, _) => AgentStatus::Pending,
                        (_, true, false) => AgentStatus::Expired,
                        (_, false, _) => AgentStatus::Revoked,
                    };
                    if let Some(e) = expiry {
                        a.expires_at_ms = e;
                    }
                    if next != a.status {
                        changes.push(json!({"agent": a.address, "from": a.status, "to": next}));
                        a.status = next;
                    }
                    if a.status == AgentStatus::Active {
                        a.replaces = None;
                    }
                    if a.status == AgentStatus::Revoked {
                        // nothing can use it any more: the key is dropped from the store
                        a.sealed = None;
                    }
                }
                if u.builder_cap != cap {
                    changes.push(json!({"fee_cap_from": u.builder_cap, "fee_cap_to": cap}));
                    u.builder_cap = cap.clone();
                }
                Ok(changes)
            })
            .map_err(Fail::internal)?;
        if !changes.is_empty() {
            self.users.audit(now_ms, wallet, "popdex.confirmed", json!(changes));
        }
        if before != Some(user.blocked(now_ms, self.fee_rate()).is_none()) {
            self.changed.notify_one();
        }
        Ok(self.status(wallet, now_ms))
    }

    /// The calls that end redart's access for this wallet: revoke the agent and the fee.
    /// A pending agent PopDEX never saw is dropped here at once.
    pub async fn prepare_leave(&self, wallet: &str, now_ms: i64) -> Res<Value> {
        let listed = self.rest.agents(addr(wallet)?).await.map_err(|e| Fail::upstream(format!("PopDEX: {e}")))?;
        let user: Option<User> = self.users.get(wallet);
        let mut out = Vec::new();
        if let Some(a) = user.as_ref().and_then(|u| u.agent.as_ref()) {
            if listed.iter().any(|r| lower(&r.agent) == a.address) {
                let call = calls::revoke_agent(addr(&a.address)?);
                self.hand_out(wallet, &call, now_ms);
                out.push(json!({"kind": "revoke_agent", "call": call_json(&call)}));
            } else if a.status == AgentStatus::Pending {
                self.users
                    .update(wallet, now_ms, |all, w| {
                        all.get_mut(w).ok_or("no such user")?.agent = None;
                        Ok(())
                    })
                    .map_err(Fail::internal)?;
                self.users.audit(now_ms, wallet, "agent.dropped_pending", json!({"agent": a.address}));
            }
        }
        if let Some(fee) = &self.fee
            && self.builder_cap(wallet).await?.is_some()
        {
            let call = calls::revoke_builder(fee.builder);
            self.hand_out(wallet, &call, now_ms);
            out.push(json!({"kind": "revoke_fee", "call": call_json(&call)}));
        }
        self.changed.notify_one();
        Ok(json!({"calls": out}))
    }

    fn action(&self, wallet: &str, to: Address, data: &Bytes, nonce: u64, now_ms: i64) -> Res<UserAction> {
        if !self.was_handed_out(wallet, to, data, now_ms) {
            return Err(Fail::bad("this call was not prepared for this wallet; start the step again"));
        }
        Ok(UserAction { targetChainId: self.network.chain_id(), to, nonce, gasLimit: eip712::DEFAULT_GAS_LIMIT, data: data.clone() })
    }

    /// EIP-712 typed data for a prepared call, for the wallet's `eth_signTypedData_v4`.
    pub fn typed_data(&self, wallet: &str, to: Address, data: &Bytes, nonce: u64, signature_chain_id: u64, now_ms: i64) -> Res<Value> {
        let a = self.action(wallet, to, data, nonce, now_ms)?;
        Ok(eip712::typed_data_json(&a, signature_chain_id))
    }

    /// The signed 0x7f transaction for the page to send to PopDEX's RPC. The signature must be
    /// the wallet's own.
    #[allow(clippy::too_many_arguments)]
    pub fn encode(&self, wallet: &str, to: Address, data: &Bytes, nonce: u64, signature_chain_id: u64, signature_hex: &str, now_ms: i64) -> Res<Value> {
        let a = self.action(wallet, to, data, nonce, now_ms)?;
        let raw = hex::decode(signature_hex.trim().trim_start_matches("0x")).map_err(|_| Fail::bad("the signature is not hex"))?;
        let sig = Signature::from_raw(&raw).map_err(|e| Fail::bad(format!("bad signature: {e}")))?;
        let signer = sig.recover_address_from_prehash(&eip712::signing_hash(&a, signature_chain_id)).map_err(|e| Fail::bad(format!("bad signature: {e}")))?;
        if signer != addr(wallet)? {
            return Err(Fail::bad("this was signed by another wallet than the one signed in"));
        }
        let (tx, hash) = eip712::encode(&a, signature_chain_id, &raw).map_err(|e| Fail::bad(e.to_string()))?;
        Ok(json!({"raw": format!("{tx}"), "hash": format!("{hash:#x}")}))
    }

    /// The trading key for a user who can trade, opened from its seal. Only the venue registry
    /// calls this, once per agent.
    pub fn open_agent(master: &MasterKey, u: &User) -> Result<PrivateKeySigner, String> {
        let a = u.agent.as_ref().filter(|a| a.status == AgentStatus::Active).ok_or("no active agent")?;
        let sealed = a.sealed.as_ref().ok_or("the agent key was dropped")?;
        let bytes = master.open(sealed, &agent_aad(&u.wallet, &a.address, ROLE))?;
        let key = PrivateKeySigner::from_slice(&bytes).map_err(|_| "the sealed agent key is not a private key".to_string())?;
        if lower(&format!("{:#x}", key.address())) != a.address {
            return Err("the sealed agent key does not match its address".into());
        }
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_codes_are_read_only_from_link_posts() {
        assert_eq!(Onboarding::code_in("@PinBot #redartlink ABCDEFGH23").as_deref(), Some("ABCDEFGH23"));
        assert_eq!(Onboarding::code_in("@PinBot #RedartLink abcdefgh23.").as_deref(), Some("ABCDEFGH23"), "case and punctuation");
        assert_eq!(Onboarding::code_in("@PinBot redartlink ABCDEFGH23"), None, "the hashtag is required");
        assert_eq!(Onboarding::code_in("@PinBot #redartlink ABCDEFGH2"), None, "too short");
        assert_eq!(Onboarding::code_in("@PinBot #redartlink ABCDEFGH20"), None, "0 is not in the alphabet");
        assert_eq!(Onboarding::code_in("@PinBot long btc 20$"), None);
    }
}
