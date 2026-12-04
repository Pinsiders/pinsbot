//! Which release this server is: its own version, the whole app's version it shipped in, and
//! the commit it was built from. CI stamps them into the image when it builds it
//! (`PINS_VERSION`, `PINS_APP_VERSION`, `PINS_COMMIT`, from the release plan in
//! scripts/release.mjs); a local build reports the crate's own version. Shown in the start-up
//! log, `/health` and the site's `/api/config`, so the page can show what is live.

use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// This component's version (the server: the bot and the site's API).
    pub server: String,
    /// The whole app's version this build shipped in.
    pub app: String,
    /// The commit it was built from, short; "dev" for a local build.
    pub commit: String,
}

impl Release {
    /// From the values CI stamps, falling back to the crate's version for a local build.
    pub fn from(server: Option<String>, app: Option<String>, commit: Option<String>) -> Self {
        let clean = |v: Option<String>| v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let server = clean(server).unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        let app = clean(app).unwrap_or_else(|| server.clone());
        let commit = clean(commit).unwrap_or_else(|| "dev".to_string());
        Self { server, app, commit }
    }

    /// This process's release, from its environment.
    pub fn current() -> Self {
        Self::from(std::env::var("PINS_VERSION").ok(), std::env::var("PINS_APP_VERSION").ok(), std::env::var("PINS_COMMIT").ok())
    }

    pub fn json(&self) -> Value {
        json!({"server": self.server, "app": self.app, "commit": self.commit})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamped_values_win_and_a_local_build_reports_the_crate() {
        let r = Release::from(Some("1.4.2".into()), Some("2.0.7".into()), Some("abc1234".into()));
        assert_eq!((r.server.as_str(), r.app.as_str(), r.commit.as_str()), ("1.4.2", "2.0.7", "abc1234"));
        let local = Release::from(None, Some("  ".into()), None);
        assert_eq!(local.server, env!("CARGO_PKG_VERSION"));
        assert_eq!(local.app, local.server, "without an app version the app is the server's own");
        assert_eq!(local.commit, "dev");
        assert_eq!(r.json()["app"], "2.0.7");
    }
}
