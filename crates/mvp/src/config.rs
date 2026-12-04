//! Configuration, from environment variables only. Secrets are read here and never logged.
//!
//! Safe by default: execution is `paper` and replies are `log` until the operator sets
//! otherwise. Live execution also needs `PINMAKER_ALLOW_SEND=<network>` (the PopDEX client's
//! send gate) and public replies need `PINMAKER_X_ALLOW_POST=<bot handle>`. Both locks are
//! kept from the earlier codebase on purpose: they are the owner's standing rule that
//! nothing trades or posts publicly without an explicit go.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use alloy_primitives::Address;
use pinmaker_popdex::Network;

use crate::oauth1::Credentials;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecMode {
    /// Simulated fills at the live PopDEX touch; nothing is signed or sent.
    Paper,
    /// Signed market orders sent to PopDEX (also needs the send gate).
    Live,
}

/// Where mentions come from. All three are the official X API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The Filtered Stream: X delivers only trade-like posts from allowed authors, so chatter
    /// is never read or billed. Catch-up by recent search after drops.
    Filtered,
    /// The Activity API stream: every mention and reply is delivered and billed, whatever it
    /// says. Backstop poll of the mentions timeline.
    Activity,
    /// The mentions timeline poll alone (no Bearer token needed); every mention is billed.
    Poll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyMode {
    /// Replies are written to the log only.
    Log,
    /// Replies are posted with the official X API (also needs PINMAKER_X_ALLOW_POST).
    Post,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: SocketAddr,
    /// The bot's X screen name, without the @. On start it is checked against the account the
    /// keys belong to.
    pub bot_handle: String,
    /// The bot's numeric X id. Read from the keys (`GET /2/users/me`) when not set.
    pub bot_user_id: Option<String>,
    /// Numeric X user ids allowed to trade. Everyone else is ignored: without this list,
    /// anyone who mentions the bot could trade the configured account.
    pub allowed_authors: HashSet<String>,
    pub source: Source,
    /// Activity API only: also subscribe to replies addressed to the bot
    /// (`post.reply.create`), since a reply to one of the bot's posts does not count as a
    /// mention there.
    pub stream_replies: bool,
    /// How often the catch-up search runs while it is needed (Filtered Stream), or the
    /// mentions poll (Activity API backstop, or the only source).
    pub poll: Duration,
    /// Mentions older than this are never executed (a restart or an outage never acts on
    /// old commands).
    pub max_age_secs: i64,
    pub reply_mode: ReplyMode,
    pub x_base: String,
    /// The bot account's OAuth 1.0a keys: mentions, post reads, subscriptions, replies.
    pub x_credentials: Credentials,
    /// The app's Bearer token: both streams, the rules and the catch-up search take it.
    pub x_bearer: Option<String>,
    pub network: Network,
    pub exec_mode: ExecMode,
    pub popdex_account: Option<Address>,
    /// The PopDEX trading agent's private key (hex), approved for `popdex_account`.
    pub popdex_agent_key: Option<String>,
    pub paper_balance_usd: f64,
    pub max_trade_usd: f64,
    /// Never above the venue's own maximum.
    pub max_leverage: u32,
    pub model_url: Option<String>,
    pub model_min_confidence: f64,
    pub state_file: PathBuf,
    pub markets_file: PathBuf,
}

/// X's limit on `GET /2/users/:id/mentions` is 300 requests per 15 minutes per user: one
/// every 3 s.
pub const MIN_POLL_MS: u64 = 3_000;

fn parse<T: std::str::FromStr>(name: &str, v: Option<String>, default: T) -> Result<T, String> {
    match v {
        None => Ok(default),
        Some(s) => s.trim().parse().map_err(|_| format!("{name}: cannot read {s:?}")),
    }
}

impl Config {
    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()))
    }

    /// Reads every setting through `get`, so tests can supply their own values.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let need = |k: &str| get(k).ok_or_else(|| format!("{k} is not set"));
        let bot_handle = need("MVP_BOT_HANDLE")?.trim_start_matches('@').to_string();
        let allowed_authors: HashSet<String> = need("MVP_ALLOWED_AUTHORS")?.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if allowed_authors.is_empty() {
            return Err("MVP_ALLOWED_AUTHORS must list at least one numeric X user id".into());
        }
        let network = match get("POPDEX_NETWORK").as_deref().unwrap_or("testnet") {
            "testnet" => Network::Testnet,
            "mainnet" => Network::Mainnet,
            other => return Err(format!("POPDEX_NETWORK: {other} (use testnet or mainnet)")),
        };
        let exec_mode = match get("MVP_EXEC_MODE").as_deref().unwrap_or("paper") {
            "paper" => ExecMode::Paper,
            "live" => ExecMode::Live,
            other => return Err(format!("MVP_EXEC_MODE: {other} (use paper or live)")),
        };
        let reply_mode = match get("MVP_REPLY_MODE").as_deref().unwrap_or("log") {
            "log" => ReplyMode::Log,
            "post" => ReplyMode::Post,
            other => return Err(format!("MVP_REPLY_MODE: {other} (use log or post)")),
        };
        let x_credentials = Credentials {
            consumer_key: need("X_API_KEY")?,
            consumer_secret: need("X_API_SECRET")?,
            token: need("X_ACCESS_TOKEN")?,
            token_secret: need("X_ACCESS_SECRET")?,
        };
        if reply_mode == ReplyMode::Post && !get("PINMAKER_X_ALLOW_POST").is_some_and(|v| v.eq_ignore_ascii_case(&bot_handle)) {
            return Err(format!("MVP_REPLY_MODE=post replies publicly; it needs PINMAKER_X_ALLOW_POST={bot_handle}, set only after the owner's go"));
        }
        let popdex_account =
            get("POPDEX_ACCOUNT").map(|s| s.trim().parse::<Address>().map_err(|_| "POPDEX_ACCOUNT is not an address".to_string())).transpose()?;
        let popdex_agent_key = get("POPDEX_AGENT_KEY");
        if exec_mode == ExecMode::Live && (popdex_account.is_none() || popdex_agent_key.is_none()) {
            return Err("MVP_EXEC_MODE=live needs POPDEX_ACCOUNT and POPDEX_AGENT_KEY".into());
        }
        let switch = |k: &str| match get(k).as_deref().unwrap_or("on") {
            "on" | "1" | "true" => Ok(true),
            "off" | "0" | "false" => Ok(false),
            other => Err(format!("{k}: {other} (use on or off)")),
        };
        let source = match get("MVP_MENTIONS").as_deref().unwrap_or("filtered") {
            "filtered" => Source::Filtered,
            "activity" => Source::Activity,
            "poll" => Source::Poll,
            other => return Err(format!("MVP_MENTIONS: {other} (use filtered, activity or poll)")),
        };
        let x_bearer = get("X_BEARER_TOKEN");
        if source != Source::Poll && x_bearer.is_none() {
            return Err("MVP_MENTIONS=filtered and activity need X_BEARER_TOKEN (the app's Bearer token); or set MVP_MENTIONS=poll".into());
        }
        let cfg = Self {
            bind: parse("MVP_BIND", get("MVP_BIND"), SocketAddr::from(([127, 0, 0, 1], 8080)))?,
            bot_handle,
            bot_user_id: get("MVP_BOT_USER_ID"),
            allowed_authors,
            source,
            stream_replies: switch("MVP_STREAM_REPLIES")?,
            // with a stream the poll only catches what it misses; alone, it polls as fast as X
            // allows
            poll: Duration::from_millis(parse("MVP_POLL_MS", get("MVP_POLL_MS"), if source == Source::Poll { MIN_POLL_MS } else { 30_000 })?),
            max_age_secs: parse("MVP_MAX_AGE_SECS", get("MVP_MAX_AGE_SECS"), 600)?,
            reply_mode,
            x_base: get("X_API_BASE").unwrap_or_else(|| crate::xapi::API_BASE.into()),
            x_credentials,
            x_bearer,
            network,
            exec_mode,
            popdex_account,
            popdex_agent_key,
            paper_balance_usd: parse("MVP_PAPER_BALANCE", get("MVP_PAPER_BALANCE"), 1_000.0)?,
            max_trade_usd: parse("MVP_MAX_TRADE_USD", get("MVP_MAX_TRADE_USD"), 100.0)?,
            max_leverage: parse("MVP_MAX_LEVERAGE", get("MVP_MAX_LEVERAGE"), 20)?,
            model_url: get("MVP_MODEL_URL"),
            model_min_confidence: parse("MVP_MODEL_MIN_CONFIDENCE", get("MVP_MODEL_MIN_CONFIDENCE"), 0.85)?,
            state_file: PathBuf::from(get("MVP_STATE_FILE").unwrap_or_else(|| "mvp-state.log".into())),
            markets_file: PathBuf::from(get("MVP_MARKETS_FILE").unwrap_or_else(|| "config/markets.toml".into())),
        };
        if cfg.poll < Duration::from_millis(MIN_POLL_MS) {
            return Err(format!("MVP_POLL_MS must be at least {MIN_POLL_MS} (X allows 300 mentions reads per 15 minutes per user)"));
        }
        if !(cfg.max_trade_usd > 0.0 && cfg.paper_balance_usd >= 0.0 && cfg.max_leverage >= 1 && cfg.max_age_secs > 0) {
            return Err("MVP_MAX_TRADE_USD, MVP_MAX_LEVERAGE and MVP_MAX_AGE_SECS must be positive".into());
        }
        Ok(cfg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |k| m.get(k).cloned()
    }

    const BASE: [(&str, &str); 7] = [
        ("MVP_BOT_HANDLE", "@pinbot"),
        ("MVP_ALLOWED_AUTHORS", "111, 222"),
        ("X_API_KEY", "a"),
        ("X_API_SECRET", "b"),
        ("X_ACCESS_TOKEN", "c"),
        ("X_ACCESS_SECRET", "d"),
        ("X_BEARER_TOKEN", "e"),
    ];

    #[test]
    fn defaults_are_paper_and_log() {
        let c = Config::from_lookup(env(&BASE)).unwrap();
        assert_eq!((c.exec_mode, c.reply_mode, c.network), (ExecMode::Paper, ReplyMode::Log, Network::Testnet));
        assert_eq!(c.bot_handle, "pinbot");
        assert_eq!(c.allowed_authors.len(), 2);
        assert_eq!(c.source, Source::Filtered, "only trade-like posts are read by default");
        assert_eq!(c.poll, Duration::from_secs(30), "with a stream, the poll is a backstop");
        let mut v = BASE.to_vec();
        v.push(("MVP_MENTIONS", "activity"));
        assert_eq!(Config::from_lookup(env(&v)).unwrap().source, Source::Activity);
        let mut v = BASE.to_vec();
        v.push(("MVP_MENTIONS", "poll"));
        assert_eq!(Config::from_lookup(env(&v)).unwrap().poll, Duration::from_secs(3), "alone, poll as fast as X allows");
        v.push(("MVP_POLL_MS", "1000"));
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("at least 3000"));
    }

    #[test]
    fn live_and_posting_need_their_locks() {
        let mut v = BASE.to_vec();
        v.push(("MVP_EXEC_MODE", "live"));
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("POPDEX_ACCOUNT"));
        let mut v = BASE.to_vec();
        v.push(("MVP_REPLY_MODE", "post"));
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("PINMAKER_X_ALLOW_POST=pinbot"));
        v.push(("PINMAKER_X_ALLOW_POST", "PinBot"));
        assert_eq!(Config::from_lookup(env(&v)).unwrap().reply_mode, ReplyMode::Post);
        let mut v = BASE.to_vec();
        v[1] = ("MVP_ALLOWED_AUTHORS", " ");
        assert!(Config::from_lookup(env(&v)).is_err());
    }

    #[test]
    fn x_keys_are_required_and_the_stream_needs_the_bearer_token() {
        let v: Vec<_> = BASE.iter().copied().filter(|(k, _)| *k != "X_ACCESS_SECRET").collect();
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("X_ACCESS_SECRET"));
        let mut v: Vec<_> = BASE.iter().copied().filter(|(k, _)| *k != "X_BEARER_TOKEN").collect();
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("X_BEARER_TOKEN"));
        v.push(("MVP_MENTIONS", "poll"));
        assert!(Config::from_lookup(env(&v)).is_ok(), "polling alone needs only the user keys");
    }
}
