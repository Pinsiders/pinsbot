//! PopDEX), and per venue the trading agent this server holds for that wallet (its key sealed,
//! see `crypto.rs`) and the Builder fee cap the wallet granted.
//!
//! - One JSON file, rewritten atomically (temp file, fsync, rename) with owner-only
//!   permissions. Thousands of users fit; a database is not needed for this MVP.
//! - An append-only audit log records every change, without secrets.
//! - A user trades on a venue only when everything is in place: X connected on the site, the
//!   venue's agent active and not about to expire, and its Builder fee authorized at our rate.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::command::Exchange;
use crate::crypto::Sealed;

/// The agent must stay valid at least this long past a trade.
pub const AGENT_MIN_LEFT_MS: i64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    /// Created here; the wallet has not approved it on PopDEX yet.
    Pending,
    Active,
    Expired,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    /// Lowercase 0x address.
    pub address: String,
    /// The private key, sealed to (wallet, address, "trading"). Dropped once revoked.
    pub sealed: Option<Sealed>,
    pub status: AgentStatus,
    /// Also the agent's initial timestamp nonce on PopDEX.
    pub created_ms: i64,
    pub expires_at_ms: i64,
    /// The agent this one replaces on PopDEX (`replaceAgent`), if any.
    pub replaces: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XLink {
    pub user_id: String,
    pub handle: String,
    pub at_ms: i64,
}

/// What each venue asks of a user before trading, on this server.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Terms {
    /// PopDEX's Builder fee rate (a fraction, 0.001 = 0.1%), when one is charged.
    pub popdex_fee: Option<f64>,
}

impl Terms {
    pub fn default_venue(&self) -> Exchange {
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub agent: Option<Agent>,
    /// A new agent handed out for approval (a first one, or a renewal). The current one keeps
    #[serde(default)]
    pub next: Option<Agent>,
    /// The Builder fee the wallet approved for makrtakr, in tenths of a basis point.
    pub fee_cap: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    /// Lowercase 0x address of the main wallet (the same account on both venues).
    pub wallet: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// The X account whose mentions trade this wallet, proved by "Connect X" on the site.
    pub x: Option<XLink>,
    /// The PopDEX agent.
    pub agent: Option<Agent>,
    /// The futures Builder fee cap PopDEX shows for us on this wallet, as a decimal.
    pub builder_cap: Option<String>,
    #[serde(default)]
}

fn agent_blocked(agent: &Option<Agent>, now_ms: i64, expired: &'static str, missing: &'static str) -> Option<&'static str> {
    match agent {
        Some(a) if a.status == AgentStatus::Active && a.sealed.is_some() && a.expires_at_ms - now_ms > AGENT_MIN_LEFT_MS => None,
        Some(a) if a.status == AgentStatus::Active || a.status == AgentStatus::Expired => Some(expired),
        _ => Some(missing),
    }
}

impl User {
    fn new(wallet: &str, now_ms: i64) -> Self {
    }

    /// Why this user cannot trade on `e` right now, or None when they can.
    pub fn blocked_on(&self, e: Exchange, now_ms: i64, t: &Terms) -> Option<&'static str> {
        if self.x.is_none() {
            return Some("no X account is linked");
        }
        match e {
            Exchange::PopDex => {
                if let Some(why) = agent_blocked(
                    &self.agent,
                    now_ms,
                    "your PopDEX access has expired; renew it on the makrtakr site",
                    "PopDEX access is not approved; approve it on the makrtakr site",
                ) {
                    return Some(why);
                }
                if let Some(rate) = t.popdex_fee {
                    let cap = self.builder_cap.as_deref().and_then(|c| c.parse::<f64>().ok()).unwrap_or(0.0);
                    if cap + 1e-12 < rate {
                        return Some("the makrtakr fee on PopDEX is not authorized; authorize it on the makrtakr site");
                    }
                }
                None
            }
                }
                if let Some(why) = agent_blocked(
                    now_ms,
                ) {
                    return Some(why);
                }
                {
                }
                None
            }
        }
    }

    pub fn ready_on(&self, e: Exchange, now_ms: i64, t: &Terms) -> bool {
        self.blocked_on(e, now_ms, t).is_none()
    }

    /// Why this user cannot trade anywhere, or None when at least one venue is ready. The
    /// reason is the one for the venue they started setting up, else the default venue.
    pub fn blocked(&self, now_ms: i64, t: &Terms) -> Option<&'static str> {
            return None;
        }
        self.blocked_on(e, now_ms, t)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    version: u32,
    users: BTreeMap<String, User>,
}

pub struct Users {
    path: PathBuf,
    audit: PathBuf,
    state: Mutex<BTreeMap<String, User>>,
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        // the rename itself must reach the disk
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

impl Users {
    pub fn open(path: &Path, audit: &Path) -> Result<Self, String> {
        let users = match std::fs::read(path) {
            Ok(b) => serde_json::from_slice::<File>(&b).map_err(|e| format!("{}: {e}", path.display()))?.users,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Self { path: path.to_path_buf(), audit: audit.to_path_buf(), state: Mutex::new(users) })
    }

    pub fn get(&self, wallet: &str) -> Option<User> {
        self.state.lock().expect("users lock").get(&wallet.to_lowercase()).cloned()
    }

    /// The user whose confirmed X account is `x_user_id`.
    pub fn by_x(&self, x_user_id: &str) -> Option<User> {
        self.state.lock().expect("users lock").values().find(|u| u.x.as_ref().is_some_and(|x| x.user_id == x_user_id)).cloned()
    }

    /// X ids of everyone who can trade now, on at least one venue.
    pub fn tradeable(&self, now_ms: i64, t: &Terms) -> Vec<String> {
        let s = self.state.lock().expect("users lock");
        let mut ids: Vec<String> = s.values().filter(|u| u.blocked(now_ms, t).is_none()).filter_map(|u| u.x.as_ref().map(|x| x.user_id.clone())).collect();
        ids.sort();
        ids
    }

    /// Every user, as they are now.
    pub fn all(&self) -> Vec<User> {
        self.state.lock().expect("users lock").values().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.state.lock().expect("users lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Applies `f` to every user and writes the file once, only when `f` succeeds. The user for
    /// `wallet` is created first if missing. Returns that user as it ends up.
    pub fn update<T>(&self, wallet: &str, now_ms: i64, f: impl FnOnce(&mut BTreeMap<String, User>, &str) -> Result<T, String>) -> Result<(T, User), String> {
        let wallet = wallet.to_lowercase();
        let mut s = self.state.lock().expect("users lock");
        let mut next = s.clone();
        next.entry(wallet.clone()).or_insert_with(|| User::new(&wallet, now_ms));
        let out = f(&mut next, &wallet)?;
        if let Some(u) = next.get_mut(&wallet) {
            u.updated_ms = now_ms;
        }
        let file = File { version: 1, users: next.clone() };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| e.to_string())?;
        write_private(&self.path, &bytes).map_err(|e| format!("could not save users: {e}"))?;
        let user = next.get(&wallet).cloned().ok_or("user vanished")?;
        *s = next;
        Ok((out, user))
    }

    /// One audit line. Never pass secrets.
    pub fn audit(&self, now_ms: i64, wallet: &str, event: &str, detail: Value) {
        let line = json!({"at_ms": now_ms, "wallet": wallet, "event": event, "detail": detail}).to_string();
        let mut o = std::fs::OpenOptions::new();
        o.append(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        if let Err(e) = o.open(&self.audit).and_then(|mut f| writeln!(f, "{line}")) {
            tracing::error!("audit log {}: {e}", self.audit.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> (PathBuf, PathBuf) {
        let d = std::env::temp_dir();
        let p = (d.join(format!("bot-users-{name}-{}.json", std::process::id())), d.join(format!("bot-audit-{name}-{}.log", std::process::id())));
        let _ = std::fs::remove_file(&p.0);
        let _ = std::fs::remove_file(&p.1);
        p
    }

    fn ready_user(now: i64) -> impl FnOnce(&mut BTreeMap<String, User>, &str) -> Result<(), String> {
        move |all, w| {
            let u = all.get_mut(w).unwrap();
            u.x = Some(XLink { user_id: "111".into(), handle: "ana".into(), at_ms: now });
            u.agent = Some(Agent {
                address: "0xagent".into(),
                sealed: Some(Sealed { kek_id: "k".into(), wrapped_dek: vec![1], ciphertext: vec![2] }),
                status: AgentStatus::Active,
                created_ms: now,
                expires_at_ms: now + 86_400_000,
                replaces: None,
            });
            u.builder_cap = Some("0.001".into());
            Ok(())
        }
    }

    fn terms(popdex_fee: Option<f64>) -> Terms {
    }

    #[test]
    fn each_venue_is_ready_on_its_own() {
        let now = 1_000_000;
        let mut u = User::new("0xabc", now);
        let t = terms(Some(0.001));
        assert_eq!(u.blocked(now, &t), Some("no X account is linked"));
        u.x = Some(XLink { user_id: "1".into(), handle: "a".into(), at_ms: now });
            address: "0xhl".into(),
            sealed: Some(Sealed { kek_id: "k".into(), wrapped_dek: vec![1], ciphertext: vec![2] }),
            status: AgentStatus::Active,
            created_ms: now,
            expires_at_ms: now + 86_400_000,
            replaces: None,
        });
        assert!(u.blocked(now, &t).is_some(), "a cap below 0.1% is not enough");
        assert_eq!(u.blocked(now, &t), None);
        let old = r#"{"wallet":"0x1","created_ms":1,"updated_ms":1,"x":null,"agent":null,"builder_cap":null}"#;
    }

    #[test]
    fn users_survive_a_restart_and_trade_only_when_complete() {
        let (p, a) = temp("restart");
        let now = 1_000_000;
        let users = Users::open(&p, &a).unwrap();
        users.update("0xABC", now, ready_user(now)).unwrap();
        users.audit(now, "0xabc", "test", json!({}));
        let again = Users::open(&p, &a).unwrap();
        let u = again.get("0xabc").unwrap();
        assert_eq!(u.blocked(now, &terms(Some(0.001))), None);
        assert_eq!(again.tradeable(now, &terms(Some(0.001))), ["111"]);
        assert_eq!(again.by_x("111").unwrap().wallet, "0xabc");
        assert!(u.blocked(now, &terms(Some(0.002))).unwrap().contains("fee on PopDEX"), "a cap below our rate blocks trading");
        assert!(u.blocked(now + 86_400_000, &terms(None)).unwrap().contains("PopDEX access has expired"), "set up on PopDEX only: its reason");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600, "owner-only");
        }
        // a failed update changes nothing, in memory or on disk
        assert!(again.update("0xabc", now, |_, _| Err::<(), _>("no".to_string())).is_err());
        assert!(again.get("0xabc").unwrap().x.is_some());
        let _ = (std::fs::remove_file(&p), std::fs::remove_file(&a));
    }
}
