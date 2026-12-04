//! Linked users: an X account, the PopDEX wallet it trades, the trading agent this server holds
//! for that wallet (its key sealed, see `crypto.rs`), and the Builder fee cap the wallet
//! granted.
//!
//! - One JSON file, rewritten atomically (temp file, fsync, rename) with owner-only
//!   permissions. Thousands of users fit; a database is not needed for this MVP.
//! - An append-only audit log records every change, without secrets.
//! - A user trades only when everything is in place: X confirmed by the wallet, the agent
//!   active on PopDEX and not about to expire, and the Builder fee authorized at our rate.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    /// Lowercase 0x address of the PopDEX main wallet.
    pub wallet: String,
    pub created_ms: i64,
    pub updated_ms: i64,
    /// The X account whose mentions trade this wallet, confirmed by the wallet.
    pub x: Option<XLink>,
    /// An X account that posted this wallet's link code, waiting for the wallet to confirm it
    /// on the site (so a guessed code can never link someone else's X account).
    pub x_pending: Option<XLink>,
    pub agent: Option<Agent>,
    /// The futures Builder fee cap PopDEX shows for us on this wallet, as a decimal.
    pub builder_cap: Option<String>,
}

impl User {
    fn new(wallet: &str, now_ms: i64) -> Self {
        Self { wallet: wallet.to_string(), created_ms: now_ms, updated_ms: now_ms, x: None, x_pending: None, agent: None, builder_cap: None }
    }

    /// Why this user cannot trade right now, or None when they can. `fee_rate` is our Builder
    /// fee (None when no fee is charged).
    pub fn blocked(&self, now_ms: i64, fee_rate: Option<f64>) -> Option<&'static str> {
        if self.x.is_none() {
            return Some("no X account is linked");
        }
        match &self.agent {
            Some(a) if a.status == AgentStatus::Active && a.sealed.is_some() && a.expires_at_ms - now_ms > AGENT_MIN_LEFT_MS => {}
            Some(a) if a.status == AgentStatus::Active => return Some("your PopDEX access has expired; renew it on the Pinmaker site"),
            _ => return Some("PopDEX access is not approved; approve it on the Pinmaker site"),
        }
        if let Some(rate) = fee_rate {
            let cap = self.builder_cap.as_deref().and_then(|c| c.parse::<f64>().ok()).unwrap_or(0.0);
            if cap + 1e-12 < rate {
                return Some("the Pinmaker fee is not authorized; authorize it on the Pinmaker site");
            }
        }
        None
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

    /// X ids of everyone who can trade now.
    pub fn tradeable(&self, now_ms: i64, fee_rate: Option<f64>) -> Vec<String> {
        let s = self.state.lock().expect("users lock");
        let mut ids: Vec<String> =
            s.values().filter(|u| u.blocked(now_ms, fee_rate).is_none()).filter_map(|u| u.x.as_ref().map(|x| x.user_id.clone())).collect();
        ids.sort();
        ids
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
        let p = (d.join(format!("pmx-users-{name}-{}.json", std::process::id())), d.join(format!("pmx-audit-{name}-{}.log", std::process::id())));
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

    #[test]
    fn users_survive_a_restart_and_trade_only_when_complete() {
        let (p, a) = temp("restart");
        let now = 1_000_000;
        let users = Users::open(&p, &a).unwrap();
        users.update("0xABC", now, ready_user(now)).unwrap();
        users.audit(now, "0xabc", "test", json!({}));
        let again = Users::open(&p, &a).unwrap();
        let u = again.get("0xabc").unwrap();
        assert_eq!(u.blocked(now, Some(0.001)), None);
        assert_eq!(again.tradeable(now, Some(0.001)), ["111"]);
        assert_eq!(again.by_x("111").unwrap().wallet, "0xabc");
        assert!(u.blocked(now, Some(0.002)).unwrap().contains("fee"), "a cap below our rate blocks trading");
        assert!(u.blocked(now + 86_400_000, None).unwrap().contains("expired"));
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
