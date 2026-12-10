//! Configuration, from environment variables only. Secrets are read here and never logged.
//!
//! Safe by default: execution is `paper` and replies are `log` until the operator sets
//! otherwise. Live execution also needs PopDEX's send gate (`BOT_ALLOW_SEND=<network>`) and
//! public replies need
//! `BOT_X_ALLOW_POST=<bot handle>`. The locks are there on purpose: they are the owner's
//! standing rule that nothing trades or posts publicly without an explicit go.
//!
//! Each user trades their own PopDEX account through their own agent, set up on the site
//! (`onboarding.rs`); the agent keys are sealed with `BOT_MASTER_KEY`.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use alloy_primitives::Address;
use bot_popdex::Network;
use bot_popdex::fixed::dec_to_u256;

use crate::oauth1::Credentials;
use crate::onboarding::{Fee, Linkers};

/// A secret setting: never shown by `Debug`.
#[derive(Clone)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// The Builder fee on every trade's fill unless `BOT_BUILDER_FEE` sets another: 0.005% (the
/// team's call on 2026-12-09; it was 0.1%).
pub const DEFAULT_TRADE_FEE: &str = "0.00005";
/// PopDEX's highest futures Builder fee (0.1%), from its Builder guide.
pub const MAX_BUILDER_FEE: f64 = 0.001;
/// The Builder fee on market making orders unless `BOT_MAKER_BUILDER_FEE` sets another:
/// 0.002% (the owner's call on 2026-12-05; Vesper takes 0.003%).
pub const DEFAULT_MAKER_FEE: &str = "0.00002";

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
    /// Replies are posted with the official X API (also needs BOT_X_ALLOW_POST).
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
    /// Who may link an X account (`BOT_ALLOWED_AUTHORS`: numeric X user ids, or `*` for
    /// anyone). Each linked account trades only its own wallet.
    pub linkers: Linkers,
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
    pub x_bearer: Option<Secret>,
    /// The app's OAuth 2.0 Client ID and Secret: "Connect X" on the site (`xlogin.rs`).
    pub x_client_id: String,
    pub x_client_secret: Secret,
    /// PopDEX's network.
    pub network: Network,
    pub exec_mode: ExecMode,
    /// Seals the agent keys this server holds (64 hex characters).
    pub master_key: Secret,
    /// PINS's Builder fee on every fill; None when no fee is charged.
    pub fee: Option<Fee>,
    /// The site's main address, as users open it (`BOT_PUBLIC_URL`, the Next.js app in
    /// `apps/web`): the wallet sign-in names the address in use, and requests must come from
    /// one of the site's addresses.
    pub public_url: String,
    /// More addresses the site answers on, each on its own with no redirect: the rest of a
    /// comma-separated `BOT_PUBLIC_URL`.
    pub also_urls: Vec<String>,
    /// Signs session cookies; random on each start when not set.
    pub session_secret: Option<Secret>,
    /// Take client addresses from the reverse proxy's headers (only where nothing but the
    /// proxy can reach this server, as in the Docker setup).
    pub trust_proxy: bool,
    pub agent_days: i64,
    pub users_file: PathBuf,
    pub audit_file: PathBuf,
    pub paper_balance_usd: f64,
    /// The smallest position (after rounding to the lot), $15: set as the break-even with X's
    /// $0.015 per command when the trade fee was 0.1%.
    pub min_trade_usd: f64,
    pub model_url: Option<String>,
    pub model_min_confidence: f64,
    pub state_file: PathBuf,
    /// `BOT_ADMIN_TOKEN`: turns on `POST /admin/unblock` on the server's own port (never
    /// proxied to the internet). None: no admin endpoint.
    pub admin_token: Option<Secret>,
    /// `BOT_ADMIN_HANDLE`: the X account blocked users are told to message (default
    /// `pinsiderorg`).
    pub admin_handle: String,
    /// Market making (`maker.rs`, `BOT_MAKER_*`).
    pub maker: crate::maker::Settings,
    /// `BOT_MAKER_BUILDER_FEE`: the Builder fee on market making orders ([`DEFAULT_MAKER_FEE`]
    /// unless set); None charges none.
    pub maker_fee: Option<Fee>,
    /// `POPDEX_WEIGHT_LIMIT`: PopDEX's request budget for this server's IP, weight a minute
    /// (1,200 unless PopDEX raised it). Background reads give way at 7/12 of it.
    pub popdex_weight_limit: u32,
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
        let bot_handle = need("THE_BOT_HANDLE")?.trim_start_matches('@').to_string();
        let linkers = match need("BOT_ALLOWED_AUTHORS")?.trim() {
            "*" => Linkers::Anyone,
            list => {
                let ids: HashSet<String> = list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                if ids.is_empty() || ids.iter().any(|i| !i.bytes().all(|b| b.is_ascii_digit())) {
                    return Err("BOT_ALLOWED_AUTHORS: numeric X user ids, comma separated, or * for anyone".into());
                }
                Linkers::Only(ids)
            }
        };
        let network = match get("POPDEX_NETWORK").as_deref().unwrap_or("testnet") {
            "testnet" => Network::Testnet,
            "mainnet" => Network::Mainnet,
            other => return Err(format!("POPDEX_NETWORK: {other} (use testnet or mainnet)")),
        };
        let exec_mode = match get("BOT_EXEC_MODE").as_deref().unwrap_or("paper") {
            "paper" => ExecMode::Paper,
            "live" => ExecMode::Live,
            other => return Err(format!("BOT_EXEC_MODE: {other} (use paper or live)")),
        };
        let reply_mode = match get("BOT_REPLY_MODE").as_deref().unwrap_or("log") {
            "log" => ReplyMode::Log,
            "post" => ReplyMode::Post,
            other => return Err(format!("BOT_REPLY_MODE: {other} (use log or post)")),
        };
        let x_credentials = Credentials {
            consumer_key: need("X_API_KEY")?,
            consumer_secret: need("X_API_SECRET")?,
            token: need("X_ACCESS_TOKEN")?,
            token_secret: need("X_ACCESS_SECRET")?,
        };
        if reply_mode == ReplyMode::Post && !get("BOT_X_ALLOW_POST").is_some_and(|v| v.eq_ignore_ascii_case(&bot_handle)) {
            return Err(format!("BOT_REPLY_MODE=post replies publicly; it needs BOT_X_ALLOW_POST={bot_handle}, set only after the owner's go"));
        }
        let master_key = Secret(need("BOT_MASTER_KEY").map_err(|e| format!("{e} (64 hex characters: openssl rand -hex 32)"))?);
        crate::crypto::MasterKey::from_hex(&master_key.0).map_err(|e| format!("BOT_MASTER_KEY: {e}"))?;
        let fee_rate = get("BOT_BUILDER_FEE").unwrap_or_else(|| DEFAULT_TRADE_FEE.into()).trim().to_string();
        let rate: f64 = fee_rate.parse().map_err(|_| format!("BOT_BUILDER_FEE: cannot read {fee_rate:?}"))?;
        if !(0.0..=MAX_BUILDER_FEE).contains(&rate) {
            return Err(format!("BOT_BUILDER_FEE must be 0 to {MAX_BUILDER_FEE} (PopDEX's futures maximum, 0.1%)"));
        }
        let fee = if rate > 0.0 {
            let builder: Address = need("BOT_BUILDER_ADDRESS")
                .map_err(|e| format!("{e}: the Builder fee needs the Builder account's address (its key never goes on this server)"))?
                .trim()
                .parse()
                .map_err(|_| "BOT_BUILDER_ADDRESS is not an address".to_string())?;
            let rate_fixed = dec_to_u256(&fee_rate).map_err(|e| format!("BOT_BUILDER_FEE: {e}"))?;
            Some(Fee { builder, rate: fee_rate, rate_fixed })
        } else {
            None
        };
        let bind: SocketAddr = parse("BOT_BIND", get("BOT_BIND"), SocketAddr::from(([127, 0, 0, 1], 8080)))?;
        // the Next.js site (apps/web) on its port, proxying /api here. 127.0.0.1, not localhost:
        // X accepts only 127.0.0.1 as a local callback for "Connect X"
        // several, comma-separated, when the site answers on more than one; the first is the main
        let mut urls: Vec<String> = Vec::new();
        for u in get("BOT_PUBLIC_URL").unwrap_or_else(|| "http://127.0.0.1:3100".into()).split(',') {
            let u = u.trim().trim_end_matches('/').to_string();
            if u.is_empty() || urls.contains(&u) {
                continue;
            }
            if !(u.starts_with("https://") || u.starts_with("http://127.0.0.1") || u.starts_with("http://localhost")) {
                return Err("BOT_PUBLIC_URL must be https:// (plain http only on localhost)".into());
            }
            urls.push(u);
        }
        if urls.is_empty() {
            return Err("BOT_PUBLIC_URL is empty".into());
        }
        let public_url = urls.remove(0);
        let also_urls = urls;
        let session_secret = get("BOT_SESSION_SECRET").map(Secret);
        if session_secret.as_ref().is_some_and(|s| hex::decode(s.0.trim()).map_or(true, |b| b.len() < 32)) {
            return Err("BOT_SESSION_SECRET: at least 32 bytes of hex (openssl rand -hex 32)".into());
        }
        let switch = |k: &str, default: bool| match get(k).as_deref() {
            None => Ok(default),
            Some("on" | "1" | "true") => Ok(true),
            Some("off" | "0" | "false") => Ok(false),
            Some(other) => Err(format!("{k}: {other} (use on or off)")),
        };
        let source = match get("BOT_MENTIONS").as_deref().unwrap_or("filtered") {
            "filtered" => Source::Filtered,
            "activity" => Source::Activity,
            "poll" => Source::Poll,
            other => return Err(format!("BOT_MENTIONS: {other} (use filtered, activity or poll)")),
        };
        let maker = crate::maker::Settings {
            on: switch("BOT_MAKER", false)?,
            markets: match get("BOT_MAKER_MARKETS") {
                Some(list) => list.split(',').map(|m| m.trim().to_uppercase()).filter(|m| !m.is_empty()).collect(),
                None => crate::maker::default_markets(),
            },
            leverage: parse("BOT_MAKER_LEVERAGE", get("BOT_MAKER_LEVERAGE"), 10)?,
            quote_usd: parse("BOT_MAKER_QUOTE_USD", get("BOT_MAKER_QUOTE_USD"), 25.0)?,
            max_quote_usd: parse("BOT_MAKER_MAX_QUOTE_USD", get("BOT_MAKER_MAX_QUOTE_USD"), 200.0)?,
            size_edge_bps: parse("BOT_MAKER_SIZE_EDGE_BPS", get("BOT_MAKER_SIZE_EDGE_BPS"), 4.0)?,
            calm_bps: parse("BOT_MAKER_CALM_BPS", get("BOT_MAKER_CALM_BPS"), 1.0)?,
            check_ms: parse("BOT_MAKER_CHECK_MS", get("BOT_MAKER_CHECK_MS"), 1_000)?,
            requote_bps: parse("BOT_MAKER_REQUOTE_BPS", get("BOT_MAKER_REQUOTE_BPS"), 1.0)?,
            edge_bps: parse("BOT_MAKER_EDGE_BPS", get("BOT_MAKER_EDGE_BPS"), 0.0)?,
            wake_bps: parse("BOT_MAKER_WAKE_BPS", get("BOT_MAKER_WAKE_BPS"), 1.0)?,
            taker_exit_bps: parse("BOT_MAKER_TAKER_EXIT_BPS", get("BOT_MAKER_TAKER_EXIT_BPS"), 4.0)?,
            pause_bps: parse("BOT_MAKER_PAUSE_BPS", get("BOT_MAKER_PAUSE_BPS"), 30.0)?,
            max_hold_ms: parse::<i64>("BOT_MAKER_MAX_HOLD_MIN", get("BOT_MAKER_MAX_HOLD_MIN"), 10)? * 60_000,
            ..crate::maker::Settings::default()
        };
        if maker.check_ms < 200
            || !(0.0..f64::INFINITY).contains(&maker.requote_bps)
            || !(0.0..f64::INFINITY).contains(&maker.pause_bps)
            || maker.max_hold_ms < 0
            || !(1.0..f64::INFINITY).contains(&maker.quote_usd)
            || maker.markets.is_empty()
            || maker.leverage == 0
            || maker.edge_bps < 0.0
            || maker.wake_bps < 0.0
            || maker.taker_exit_bps < 0.0
            || !(maker.quote_usd..f64::INFINITY).contains(&maker.max_quote_usd)
            || !(maker.size_edge_bps > 0.0 && maker.size_edge_bps.is_finite())
            || !(0.0..f64::INFINITY).contains(&maker.calm_bps)
        {
            return Err("BOT_MAKER_CHECK_MS must be at least 200; BOT_MAKER_REQUOTE_BPS, BOT_MAKER_PAUSE_BPS, BOT_MAKER_EDGE_BPS, BOT_MAKER_WAKE_BPS, BOT_MAKER_TAKER_EXIT_BPS and BOT_MAKER_MAX_HOLD_MIN 0 or more; BOT_MAKER_QUOTE_USD and BOT_MAKER_LEVERAGE 1 or more; BOT_MAKER_MAX_QUOTE_USD at least BOT_MAKER_QUOTE_USD; BOT_MAKER_SIZE_EDGE_BPS above 0; BOT_MAKER_CALM_BPS 0 or more; BOT_MAKER_MARKETS at least one market".into());
        }
        let maker_set = get("BOT_MAKER_BUILDER_FEE");
        let raw = maker_set.clone().unwrap_or_else(|| DEFAULT_MAKER_FEE.into()).trim().to_string();
        let r: f64 = raw.parse().map_err(|_| format!("BOT_MAKER_BUILDER_FEE: cannot read {raw:?}"))?;
        if !(0.0..=MAX_BUILDER_FEE).contains(&r) {
            return Err(format!("BOT_MAKER_BUILDER_FEE must be 0 to {MAX_BUILDER_FEE} (PopDEX's futures maximum, 0.1%)"));
        }
        let builder = fee.as_ref().map(|f| f.builder).or_else(|| get("BOT_BUILDER_ADDRESS").and_then(|a| a.trim().parse().ok()));
        let maker_fee = match (builder, r > 0.0) {
            (_, false) => None,
            (Some(builder), true) => Some(Fee { builder, rate_fixed: dec_to_u256(&raw).map_err(|e| format!("BOT_MAKER_BUILDER_FEE: {e}"))?, rate: raw }),
            (None, true) if maker_set.is_some() => return Err("BOT_MAKER_BUILDER_FEE needs BOT_BUILDER_ADDRESS (the Builder account's address)".into()),
            // no Builder account at all: no fee on market making either
            (None, true) => None,
        };
        let popdex_weight_limit: u32 = parse("POPDEX_WEIGHT_LIMIT", get("POPDEX_WEIGHT_LIMIT"), 1_200)?;
        if popdex_weight_limit < 120 {
            return Err("POPDEX_WEIGHT_LIMIT: PopDEX's weight a minute for this IP, at least 120".into());
        }
        let x_bearer = get("X_BEARER_TOKEN").map(Secret);
        if source != Source::Poll && x_bearer.is_none() {
            return Err("BOT_MENTIONS=filtered and activity need X_BEARER_TOKEN (the app's Bearer token); or set BOT_MENTIONS=poll".into());
        }
        let cfg = Self {
            bind,
            bot_handle,
            bot_user_id: get("THE_BOT_USER_ID"),
            linkers,
            source,
            stream_replies: switch("BOT_STREAM_REPLIES", true)?,
            // with a stream the poll only catches what it misses; alone, it polls as fast as X
            // allows
            poll: Duration::from_millis(parse("BOT_POLL_MS", get("BOT_POLL_MS"), if source == Source::Poll { MIN_POLL_MS } else { 30_000 })?),
            max_age_secs: parse("BOT_MAX_AGE_SECS", get("BOT_MAX_AGE_SECS"), 600)?,
            reply_mode,
            x_base: get("X_API_BASE").unwrap_or_else(|| crate::xapi::API_BASE.into()),
            x_credentials,
            x_bearer,
            x_client_id: need("X_CLIENT_ID").map_err(|e| format!("{e}: \"Connect X\" on the site needs the app's OAuth 2.0 Client ID and Secret"))?,
            x_client_secret: Secret(
                need("X_CLIENT_SECRET").map_err(|e| format!("{e}: \"Connect X\" on the site needs the app's OAuth 2.0 Client ID and Secret"))?,
            ),
            network,
            exec_mode,
            master_key,
            fee,
            public_url,
            also_urls,
            session_secret,
            trust_proxy: switch("BOT_TRUST_PROXY", false)?,
            agent_days: parse("BOT_AGENT_EXPIRY_DAYS", get("BOT_AGENT_EXPIRY_DAYS"), 30)?,
            users_file: PathBuf::from(get("BOT_USERS_FILE").unwrap_or_else(|| "bot-users.redb".into())),
            audit_file: PathBuf::from(get("BOT_AUDIT_FILE").unwrap_or_else(|| "bot-audit.log".into())),
            paper_balance_usd: parse("BOT_PAPER_BALANCE", get("BOT_PAPER_BALANCE"), 1_000.0)?,
            min_trade_usd: parse("BOT_MIN_TRADE_USD", get("BOT_MIN_TRADE_USD"), 15.0)?,
            model_url: get("BOT_MODEL_URL"),
            model_min_confidence: parse("BOT_MODEL_MIN_CONFIDENCE", get("BOT_MODEL_MIN_CONFIDENCE"), 0.85)?,
            state_file: PathBuf::from(get("BOT_STATE_FILE").unwrap_or_else(|| "bot-state.log".into())),
            admin_token: get("BOT_ADMIN_TOKEN").map(|t| Secret(t.trim().to_string())).filter(|t| !t.0.is_empty()),
            admin_handle: get("BOT_ADMIN_HANDLE").unwrap_or_else(|| "pinsiderorg".into()).trim().trim_start_matches('@').to_string(),
            maker,
            maker_fee,
            popdex_weight_limit,
        };
        if cfg.poll < Duration::from_millis(MIN_POLL_MS) {
            return Err(format!("BOT_POLL_MS must be at least {MIN_POLL_MS} (X allows 300 mentions reads per 15 minutes per user)"));
        }
        if !(cfg.paper_balance_usd >= 0.0 && cfg.max_age_secs > 0) {
            return Err("BOT_PAPER_BALANCE must be 0 or more and BOT_MAX_AGE_SECS positive".into());
        }
        if !(cfg.min_trade_usd >= 0.0 && cfg.min_trade_usd.is_finite()) {
            return Err("BOT_MIN_TRADE_USD must be 0 or more".into());
        }
        if !(1..=365).contains(&cfg.agent_days) {
            return Err("BOT_AGENT_EXPIRY_DAYS must be 1 to 365".into());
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

    const MASTER: &str = "0101010101010101010101010101010101010101010101010101010101010101";

    const BASE: [(&str, &str); 11] = [
        ("THE_BOT_HANDLE", "@pinbot"),
        ("BOT_ALLOWED_AUTHORS", "111, 222"),
        ("BOT_MASTER_KEY", MASTER),
        ("BOT_BUILDER_ADDRESS", "0x1234567890abcdef1234567890abcdef12345678"),
        ("X_API_KEY", "a"),
        ("X_API_SECRET", "b"),
        ("X_ACCESS_TOKEN", "c"),
        ("X_ACCESS_SECRET", "d"),
        ("X_BEARER_TOKEN", "e"),
        ("X_CLIENT_ID", "cid"),
        ("X_CLIENT_SECRET", "csecret"),
    ];

    #[test]
    fn defaults_are_paper_and_log() {
        let c = Config::from_lookup(env(&BASE)).unwrap();
        assert_eq!((c.exec_mode, c.reply_mode, c.network), (ExecMode::Paper, ReplyMode::Log, Network::Testnet));
        assert_eq!(c.bot_handle, "pinbot");
        assert!(matches!(&c.linkers, Linkers::Only(ids) if ids.len() == 2));
        assert_eq!(c.fee.as_ref().map(|f| f.rate.as_str()), Some("0.00005"), "0.005% by default");
        assert_eq!((c.min_trade_usd, c.agent_days, c.trust_proxy), (15.0, 30, false), "proxy headers are not trusted unless asked");
        assert!(!format!("{c:?}").contains(MASTER) && !format!("{c:?}").contains("csecret"), "secrets never show in Debug");
        assert_eq!(c.public_url, "http://127.0.0.1:3100", "X takes 127.0.0.1, not localhost, as a local callback");
        assert_eq!(c.source, Source::Filtered, "only trade-like posts are read by default");
        assert_eq!(c.poll, Duration::from_secs(30), "with a stream, the poll is a backstop");
        assert_eq!((c.admin_token.is_none(), c.admin_handle.as_str()), (true, "pinsiderorg"), "no admin endpoint unless a token is set");
        let mut v = BASE.to_vec();
        v.push(("BOT_MENTIONS", "activity"));
        assert_eq!(Config::from_lookup(env(&v)).unwrap().source, Source::Activity);
        let mut v = BASE.to_vec();
        v.push(("BOT_MENTIONS", "poll"));
        assert_eq!(Config::from_lookup(env(&v)).unwrap().poll, Duration::from_secs(3), "alone, poll as fast as X allows");
        v.push(("BOT_POLL_MS", "1000"));
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("at least 3000"));
    }

    #[test]
    fn dmm_v3_settings_are_checked() {
        let maker = |extra: &[(&'static str, &'static str)]| {
            let mut v = BASE.to_vec();
            v.extend_from_slice(extra);
            Config::from_lookup(env(&v)).map(|c| (c.maker.quote_usd, c.maker.max_quote_usd, c.maker.size_edge_bps, c.maker.calm_bps))
        };
        assert_eq!(maker(&[]), Ok((25.0, 200.0, 4.0, 1.0)), "the owner's defaults");
        assert_eq!(maker(&[("BOT_MAKER_MAX_QUOTE_USD", "25")]), Ok((25.0, 25.0, 4.0, 1.0)), "equal to the start: v3 never grows a side");
        assert_eq!(maker(&[("BOT_MAKER_CALM_BPS", "0")]).map(|m| m.3), Ok(0.0), "0: the market's calm left out");
        for bad in [
            ("BOT_MAKER_MAX_QUOTE_USD", "20"),
            ("BOT_MAKER_MAX_QUOTE_USD", "NaN"),
            ("BOT_MAKER_MAX_QUOTE_USD", "inf"),
            ("BOT_MAKER_SIZE_EDGE_BPS", "0"),
            ("BOT_MAKER_SIZE_EDGE_BPS", "-1"),
            ("BOT_MAKER_SIZE_EDGE_BPS", "NaN"),
            ("BOT_MAKER_CALM_BPS", "-0.5"),
            ("BOT_MAKER_CALM_BPS", "NaN"),
        ] {
            assert!(maker(&[bad]).unwrap_err().contains("BOT_MAKER_MAX_QUOTE_USD at least BOT_MAKER_QUOTE_USD"), "{bad:?}");
        }
        assert!(maker(&[("BOT_MAKER_QUOTE_USD", "300")]).is_err(), "a start over the largest size");
    }

    #[test]
    fn posting_needs_its_lock_and_linking_its_list() {
        let mut v = BASE.to_vec();
        v.push(("BOT_REPLY_MODE", "post"));
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("BOT_X_ALLOW_POST=pinbot"));
        v.push(("BOT_X_ALLOW_POST", "PinBot"));
        assert_eq!(Config::from_lookup(env(&v)).unwrap().reply_mode, ReplyMode::Post);
        let mut v = BASE.to_vec();
        v[1] = ("BOT_ALLOWED_AUTHORS", " ");
        assert!(Config::from_lookup(env(&v)).is_err());
        v[1] = ("BOT_ALLOWED_AUTHORS", "ana");
        assert!(Config::from_lookup(env(&v)).is_err(), "ids, not handles");
        v[1] = ("BOT_ALLOWED_AUTHORS", "*");
        assert_eq!(Config::from_lookup(env(&v)).unwrap().linkers, Linkers::Anyone);
    }

    #[test]
    fn the_fee_master_key_and_site_address_are_checked() {
        let without = |k: &str| BASE.iter().copied().filter(|(n, _)| *n != k).collect::<Vec<_>>();
        assert!(Config::from_lookup(env(&without("BOT_MASTER_KEY"))).unwrap_err().contains("BOT_MASTER_KEY"));
        let mut v = BASE.to_vec();
        v[2] = ("BOT_MASTER_KEY", "abcd");
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("32 bytes"));
        assert!(Config::from_lookup(env(&without("BOT_BUILDER_ADDRESS"))).unwrap_err().contains("BOT_BUILDER_ADDRESS"));
        let mut v = without("BOT_BUILDER_ADDRESS");
        v.push(("BOT_BUILDER_FEE", "0"));
        let c = Config::from_lookup(env(&v)).unwrap();
        assert!(c.fee.is_none() && c.maker_fee.is_none(), "no fee, no Builder address needed");
        let mut v = BASE.to_vec();
        v.push(("BOT_BUILDER_FEE", "0.002"));
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("0.1%"), "above PopDEX's maximum");
        // market making: 0.002% unless set
        let maker = |extra: &[(&'static str, &'static str)]| {
            let mut v = BASE.to_vec();
            v.extend_from_slice(extra);
            Config::from_lookup(env(&v)).map(|c| c.maker_fee.map(|f| (f.rate, f.rate_fixed)))
        };
        assert_eq!(maker(&[]), Ok(Some(("0.00002".into(), alloy_primitives::U256::from(20_000_000_000_000u64)))), "1e18 is 100%");
        assert_eq!(maker(&[("BOT_MAKER_BUILDER_FEE", "0")]), Ok(None));
        assert_eq!(maker(&[("BOT_MAKER_BUILDER_FEE", "0.0001")]).unwrap().map(|f| f.0), Some("0.0001".into()));
        assert!(maker(&[("BOT_MAKER_BUILDER_FEE", "0.01")]).unwrap_err().contains("0.1%"));
        let mut v = BASE.to_vec();
        v.push(("BOT_PUBLIC_URL", "http://pin.example"));
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("https"));
        let mut v = BASE.to_vec();
        v.push(("BOT_PUBLIC_URL", "https://pinsider.bot/, https://bot.pinsider.org ,https://pinsider.bot"));
        let c = Config::from_lookup(env(&v)).unwrap();
        assert_eq!(
            (c.public_url.as_str(), c.also_urls.as_slice()),
            ("https://pinsider.bot", &["https://bot.pinsider.org".to_string()][..]),
            "the first is the main one, no repeats"
        );
        assert!(Config::from_lookup(env(&BASE)).unwrap().also_urls.is_empty(), "one address by default");
        let mut v = BASE.to_vec();
        v.push(("BOT_PUBLIC_URL", "https://pinsider.bot,http://bot.pinsider.org"));
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("https"), "every address is https");
        let mut v = BASE.to_vec();
        v.push(("BOT_MIN_TRADE_USD", "-1"));
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("BOT_MIN_TRADE_USD"));
    }

    #[test]
    fn x_keys_are_required_and_the_stream_needs_the_bearer_token() {
        let v: Vec<_> = BASE.iter().copied().filter(|(k, _)| *k != "X_ACCESS_SECRET").collect();
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("X_ACCESS_SECRET"));
        let v: Vec<_> = BASE.iter().copied().filter(|(k, _)| *k != "X_CLIENT_SECRET").collect();
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("Connect X"));
        let mut v: Vec<_> = BASE.iter().copied().filter(|(k, _)| *k != "X_BEARER_TOKEN").collect();
        assert!(Config::from_lookup(env(&v)).unwrap_err().contains("X_BEARER_TOKEN"));
        v.push(("BOT_MENTIONS", "poll"));
        assert!(Config::from_lookup(env(&v)).is_ok(), "polling alone needs only the user keys");
    }
}
