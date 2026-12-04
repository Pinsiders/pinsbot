//! Linked users: an X account, the wallet it trades, and the PopDEX trading agent this server
//! holds for that wallet (its key sealed, see `crypto.rs`) and the Builder fee cap the wallet
//!
//! - Everyone is in memory, indexed by wallet and by X id; every change is saved first in an
//!   embedded database (redb, `BOT_USERS_FILE`, owner-only permissions), one row per user,
//!   writing only the users that changed.
//! - An append-only audit log records every change, without secrets.
//! - A user trades on a venue only when everything is in place: X connected on the site, the
//!   venue's agent active and not about to expire, and its Builder fee authorized at our rate.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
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
    /// The Builder fee the wallet approved for PINS, in tenths of a basis point.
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
    /// Commands the bot could not read (malformed turbo tokens), newest last.
    #[serde(default)]
    pub strikes: Vec<Strike>,
    /// Set at the [`STRIKES_TO_BLOCK`]th strike: the bot ignores this user and drops them from
    /// the stream rules until the admin unblocks them.
    #[serde(default)]
    pub blocked_ms: Option<i64>,
}

/// Strikes in total before a user is blocked.
pub const STRIKES_TO_BLOCK: usize = 2;

/// One command the bot could not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Strike {
    pub at_ms: i64,
    pub post_id: String,
    /// The post's text, at most 280 characters.
    pub text: String,
    /// Why it could not be read.
    pub reason: String,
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
        Self {
            wallet: wallet.to_string(),
            created_ms: now_ms,
            updated_ms: now_ms,
            x: None,
            agent: None,
            builder_cap: None,
            strikes: Vec::new(),
            blocked_ms: None,
        }
    }

    /// Blocked after too many commands the bot could not read.
    pub fn is_blocked(&self) -> bool {
        self.blocked_ms.is_some()
    }

    /// Why this user cannot trade on `e` right now, or None when they can.
    pub fn blocked_on(&self, e: Exchange, now_ms: i64, t: &Terms) -> Option<&'static str> {
        if self.x.is_none() {
            return Some("no X account is linked");
        }
        if self.is_blocked() {
            return Some("this account is blocked after two commands PINS could not read");
        }
        match e {
            Exchange::PopDex => {
                if let Some(why) = agent_blocked(
                    &self.agent,
                    now_ms,
                    "your PopDEX access has expired; renew it on the PINS site",
                    "PopDEX access is not approved; approve it on the PINS site",
                ) {
                    return Some(why);
                }
                if let Some(rate) = t.popdex_fee {
                    let cap = self.builder_cap.as_deref().and_then(|c| c.parse::<f64>().ok()).unwrap_or(0.0);
                    if cap + 1e-12 < rate {
                        return Some("the PINS fee on PopDEX is not authorized; authorize it on the PINS site");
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

/// Every user, by wallet (lowercase), as one JSON value per row.
const USERS: TableDefinition<&str, &[u8]> = TableDefinition::new("users");

#[derive(Default)]
struct Store {
    users: BTreeMap<String, User>,
    /// Confirmed X user id -> wallet.
    by_x: HashMap<String, String>,
}

impl Store {
    fn new(users: BTreeMap<String, User>) -> Self {
        let by_x = users.iter().filter_map(|(w, u)| u.x.as_ref().map(|x| (x.user_id.clone(), w.clone()))).collect();
        Self { users, by_x }
    }
}

/// The user store: everyone in memory, every change in an embedded database (redb) that only
/// this process opens. A change writes only the users it changed, in one transaction that is
/// on disk before the change is visible; trades read memory only.
pub struct Users {
    db: Database,
    audit: PathBuf,
    state: Mutex<Store>,
}

/// Creates `path` empty with owner-only permissions when it does not exist yet (redb then
/// starts a database in it), so the store is never readable by anyone else.
fn create_private(path: &Path) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    match o.open(path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

impl Users {
    pub fn open(path: &Path, audit: &Path) -> Result<Self, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        create_private(path).map_err(|e| at(&e))?;
        let db = Database::create(path).map_err(|e| at(&e))?;
        let w = db.begin_write().map_err(|e| at(&e))?;
        w.open_table(USERS).map_err(|e| at(&e))?;
        w.commit().map_err(|e| at(&e))?;
        let mut users = BTreeMap::new();
        {
            let r = db.begin_read().map_err(|e| at(&e))?;
            let t = r.open_table(USERS).map_err(|e| at(&e))?;
            for row in t.iter().map_err(|e| at(&e))? {
                let (k, v) = row.map_err(|e| at(&e))?;
                let u: User = serde_json::from_slice(v.value()).map_err(|e| at(&format!("user {}: {e}", k.value())))?;
                users.insert(k.value().to_string(), u);
            }
        }
        Ok(Self { db, audit: audit.to_path_buf(), state: Mutex::new(Store::new(users)) })
    }

    /// Opens the store, waiting up to `wait` while another process still holds it. During a
    /// deploy the new server starts while the old one is still stopping, and takes the store
    /// over the moment the old one lets go, which shortens the handover to about a second.
    /// The lock still keeps it to one process: everything that talks to X or PopDEX starts
    /// only after this returns.
    pub fn open_when_free(path: &Path, audit: &Path, wait: Duration) -> Result<Self, String> {
        let deadline = Instant::now() + wait;
        let mut said = false;
        loop {
            match Self::open(path, audit) {
                Err(e) if e.contains("already open") && Instant::now() < deadline => {
                    if !said {
                        tracing::info!("waiting for the previous server to release {}", path.display());
                        said = true;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                done => return done,
            }
        }
    }

    pub fn get(&self, wallet: &str) -> Option<User> {
        self.state.lock().expect("users lock").users.get(&wallet.to_lowercase()).cloned()
    }

    /// The user whose confirmed X account is `x_user_id` (an index, not a scan).
    pub fn by_x(&self, x_user_id: &str) -> Option<User> {
        let s = self.state.lock().expect("users lock");
        s.by_x.get(x_user_id).and_then(|w| s.users.get(w)).cloned()
    }

    /// X ids of everyone who can trade now, on at least one venue.
    pub fn tradeable(&self, now_ms: i64, t: &Terms) -> Vec<String> {
        let s = self.state.lock().expect("users lock");
        let mut ids: Vec<String> =
            s.users.values().filter(|u| u.blocked(now_ms, t).is_none()).filter_map(|u| u.x.as_ref().map(|x| x.user_id.clone())).collect();
        ids.sort();
        ids
    }

    /// Every user, as they are now.
    pub fn all(&self) -> Vec<User> {
        self.state.lock().expect("users lock").users.values().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.state.lock().expect("users lock").users.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Applies `f` to every user and saves what it changed, only when `f` succeeds. The user
    /// for `wallet` is created first if missing. Users `f` left as they were are not written
    /// (a sign-in that changes nothing writes nothing). Returns that user as it ends up.
    pub fn update<T>(&self, wallet: &str, now_ms: i64, f: impl FnOnce(&mut BTreeMap<String, User>, &str) -> Result<T, String>) -> Result<(T, User), String> {
        let wallet = wallet.to_lowercase();
        let mut s = self.state.lock().expect("users lock");
        let mut next = s.users.clone();
        next.entry(wallet.clone()).or_insert_with(|| User::new(&wallet, now_ms));
        let out = f(&mut next, &wallet)?;
        let changed: Vec<String> = next.iter().filter(|(k, u)| s.users.get(*k) != Some(*u)).map(|(k, _)| k.clone()).collect();
        let removed: Vec<String> = s.users.keys().filter(|k| !next.contains_key(*k)).cloned().collect();
        for k in &changed {
            if let Some(u) = next.get_mut(k) {
                u.updated_ms = now_ms;
            }
        }
        if !changed.is_empty() || !removed.is_empty() {
            let save = |e: &dyn std::fmt::Display| format!("could not save users: {e}");
            let w = self.db.begin_write().map_err(|e| save(&e))?;
            {
                let mut t = w.open_table(USERS).map_err(|e| save(&e))?;
                for k in &changed {
                    let bytes = serde_json::to_vec(&next[k]).map_err(|e| save(&e))?;
                    t.insert(k.as_str(), bytes.as_slice()).map_err(|e| save(&e))?;
                }
                for k in &removed {
                    t.remove(k.as_str()).map_err(|e| save(&e))?;
                }
            }
            w.commit().map_err(|e| save(&e))?;
        }
        let user = next.get(&wallet).cloned().ok_or("user vanished")?;
        *s = Store::new(next);
        Ok((out, user))
    }

    /// Records a command the bot could not read, from the X account `x_user_id`, once per post.
    /// Returns the strikes the user now has and whether this one blocked them. Unknown X
    /// accounts and users already blocked are left as they are.
    pub fn strike(&self, x_user_id: &str, post_id: &str, text: &str, reason: &str, now_ms: i64) -> Result<Option<(usize, bool)>, String> {
        let Some(wallet) = self.by_x(x_user_id).map(|u| u.wallet) else { return Ok(None) };
        let (out, _) = self.update(&wallet, now_ms, |all, w| {
            let u = all.get_mut(w).ok_or("user vanished")?;
            if u.is_blocked() || u.strikes.iter().any(|s| s.post_id == post_id) {
                return Ok((u.strikes.len(), false));
            }
            u.strikes.push(Strike { at_ms: now_ms, post_id: post_id.to_string(), text: text.chars().take(280).collect(), reason: reason.to_string() });
            let block = u.strikes.len() >= STRIKES_TO_BLOCK;
            if block {
                u.blocked_ms = Some(now_ms);
            }
            Ok((u.strikes.len(), block))
        })?;
        self.audit(now_ms, &wallet, if out.1 { "blocked" } else { "strike" }, json!({"post_id": post_id, "reason": reason, "strikes": out.0}));
        Ok(Some(out))
    }

    /// Unblocks the user whose X account is `who` (an id, or a handle with or without `@`) and
    /// clears their strikes. Returns the user as they are now.
    pub fn unblock(&self, who: &str, now_ms: i64) -> Result<User, String> {
        let who = who.trim().trim_start_matches('@');
        let wallet = {
            let s = self.state.lock().expect("users lock");
            s.users
                .values()
                .find(|u| u.x.as_ref().is_some_and(|x| x.user_id == who || x.handle.eq_ignore_ascii_case(who)))
                .map(|u| u.wallet.clone())
                .ok_or_else(|| format!("no linked user is {who}"))?
        };
        let (_, user) = self.update(&wallet, now_ms, |all, w| {
            let u = all.get_mut(w).ok_or("user vanished")?;
            u.strikes.clear();
            u.blocked_ms = None;
            Ok(())
        })?;
        self.audit(now_ms, &wallet, "unblocked", json!({"by": "admin"}));
        Ok(user)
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
        let p = (d.join(format!("bot-users-{name}-{}.redb", std::process::id())), d.join(format!("bot-audit-{name}-{}.log", std::process::id())));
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
        assert!(Users::open(&p, &a).err().unwrap().contains("already open"), "one process owns the store");
        assert!(Users::open_when_free(&p, &a, Duration::from_millis(250)).err().unwrap().contains("already open"), "it waits only so long");
        // the next server takes the store over as soon as the old one lets go
        let old = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(users);
        });
        let taken = Instant::now();
        let users = Users::open_when_free(&p, &a, Duration::from_secs(10)).unwrap();
        assert!(taken.elapsed() >= Duration::from_millis(250) && taken.elapsed() < Duration::from_secs(3));
        old.join().unwrap();
        drop(users);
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
        // an update that changes nothing writes nothing, and keeps the time of the last change
        let (_, u) = again.update("0xabc", now + 5, |_, _| Ok(())).unwrap();
        assert_eq!(u.updated_ms, now, "nothing changed");
        // the X index follows the users
        again
            .update("0xabc", now + 6, |all, w| {
                all.get_mut(w).unwrap().x = None;
                Ok(())
            })
            .unwrap();
        assert!(again.by_x("111").is_none() && again.tradeable(now, &terms(Some(0.001))).is_empty());
        drop(again);
        assert!(Users::open(&p, &a).unwrap().by_x("111").is_none(), "and so does the store");
        let _ = (std::fs::remove_file(&p), std::fs::remove_file(&a));
    }
}
