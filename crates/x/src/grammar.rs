//! The command grammar: fixed words, any order, any case.
//!
//! `@bot vol popdex btc 50k`, `@bot BTC volume 50,000`, `@bot 50000 vol btc` and
//! `@bot volume btc 50k popdex` all parse to the same command. Each word after the bot's
//! handle is recognised by what it is (verb, venue, market, amount, option) rather than by
//! where it stands. Two words of the same kind are refused, naming the second one, and so is
//! any word that is not part of the vocabulary: the bot never guesses what a post meant.
//!
//! Safety (the Grok/Bankr lesson): only the author's own text after the first mention of the
//! bot is read, up to the end of that line; retweets are refused; letters outside ASCII
//! (after NFKC) are refused, so look-alike characters cannot pass as a command word.

use std::fmt;

use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Venue {
    PopDex,
}

impl Venue {
    pub fn name(self) -> &'static str {
        match self {
            Self::PopDex => "PopDEX",
        }
    }
}

/// Venues people may name. Only PopDEX runs today; the others get a clear "not yet" reply,
/// and adding one is an entry here plus its engine adapter.
const VENUES: &[(&str, Option<Venue>)] = &[
    ("popdex", Some(Venue::PopDex)),
    ("pop", Some(Venue::PopDex)),
    ("lighter", None),
    ("aster", None),
    ("binance", None),
    ("bybit", None),
    ("okx", None),
    ("dydx", None),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Market {
    Btc,
    Eth,
    Us500,
    Us100,
}

impl Market {
    pub const ALL: [Market; 4] = [Market::Btc, Market::Eth, Market::Us500, Market::Us100];

    /// From a PopDEX symbol (BTCUSDT, TECH100USDT).
    pub fn from_symbol(symbol: &str) -> Option<Market> {
        Self::ALL.into_iter().find(|m| m.symbol() == symbol)
    }
    /// PopDEX symbol.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Btc => "BTCUSDT",
            Self::Eth => "ETHUSDT",
            Self::Us500 => "US500USDT",
            Self::Us100 => "TECH100USDT",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Btc => "BTC",
            Self::Eth => "ETH",
            Self::Us500 => "US500",
            Self::Us100 => "US100",
        }
    }
}

const MARKETS: &[(&str, Market)] = &[
    ("btc", Market::Btc),
    ("bitcoin", Market::Btc),
    ("xbt", Market::Btc),
    ("eth", Market::Eth),
    ("ether", Market::Eth),
    ("ethereum", Market::Eth),
    ("us500", Market::Us500),
    ("spx", Market::Us500),
    ("sp500", Market::Us500),
    ("s&p", Market::Us500),
    ("s&p500", Market::Us500),
    ("us100", Market::Us100),
    ("ndx", Market::Us100),
    ("nasdaq", Market::Us100),
    ("nas100", Market::Us100),
    ("tech100", Market::Us100),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Range {
    Today,
    Week,
    Epoch,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Long,
    Short,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Link this X account to the wallet that made the code on the site.
    Link {
        code: String,
    },
    /// A maker volume session that stops itself at `target_usd`.
    Volume {
        venue: Venue,
        market: Market,
        target_usd: u64,
        order_usd: Option<u64>,
    },
    /// How much volume the user has made (an image reply).
    Stats {
        venue: Venue,
        market: Option<Market>,
        range: Option<Range>,
    },
    /// What the last finished session did and cost (an image reply).
    Report,
    Status,
    Stop,
    Tickets,
    Help,
    Mute,
    Unmute,
    Unlink,
    /// Phase C: a market order within the user's caps.
    Trade {
        venue: Venue,
        market: Market,
        side: Side,
        usd: u64,
        leverage: Option<u8>,
    },
    /// Phase C: reduce-only close of one market, or of all of them.
    Close {
        venue: Venue,
        market: Option<Market>,
    },
}

impl Command {
    /// Whether running it changes anything (a link, a session, an order, a setting). Dry run
    /// runs only the commands that do not.
    pub fn changes_state(&self) -> bool {
        !matches!(self, Self::Stats { .. } | Self::Report | Self::Status | Self::Tickets | Self::Help)
    }
}

impl fmt::Display for Command {
    /// Canonical form, for logs and the audit trail.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Link { code } => write!(f, "link {code}"),
            Self::Volume { venue, market, target_usd, order_usd } => {
                write!(f, "volume {} {} {target_usd}", venue.name(), market.name())?;
                if let Some(s) = order_usd {
                    write!(f, " size {s}")?;
                }
                Ok(())
            }
            Self::Stats { venue, market, range } => {
                write!(f, "stats {}", venue.name())?;
                if let Some(m) = market {
                    write!(f, " {}", m.name())?;
                }
                if let Some(r) = range {
                    write!(f, " {r:?}")?;
                }
                Ok(())
            }
            Self::Trade { venue, market, side, usd, leverage } => {
                write!(f, "{} {} {} {usd}", if *side == Side::Long { "long" } else { "short" }, venue.name(), market.name())?;
                if let Some(l) = leverage {
                    write!(f, " {l}x")?;
                }
                Ok(())
            }
            Self::Close { venue, market } => write!(f, "close {} {}", venue.name(), market.map_or("all", Market::name)),
            other => write!(f, "{}", format!("{other:?}").to_lowercase()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
    /// The post does not mention the bot.
    NotForUs,
    Retweet,
    /// A word the bot does not know.
    Unknown(String),
    /// Two words of the same kind; holds the kind and the second word.
    Ambiguous {
        kind: &'static str,
        word: String,
    },
    MissingMarket,
    MissingAmount,
    MissingCode,
    BadAmount(String),
    /// A known venue that Pinmaker does not support yet.
    UnsupportedVenue(String),
    /// Letters outside ASCII in a command word.
    NonAscii(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotForUs => write!(f, "not a command for this bot"),
            Self::Retweet => write!(f, "retweets are not commands"),
            Self::Unknown(w) => write!(f, "unknown word \"{w}\""),
            Self::Ambiguous { kind, word } => write!(f, "more than one {kind} (\"{word}\")"),
            Self::MissingMarket => write!(f, "which market? BTC, ETH, US500 or US100"),
            Self::MissingAmount => write!(f, "how much? for example 50k"),
            Self::MissingCode => write!(f, "the link code is missing"),
            Self::BadAmount(w) => write!(f, "\"{w}\" is not an amount (for example 50k, 50000 or 50,000)"),
            Self::UnsupportedVenue(v) => write!(f, "{v} is not supported yet, only PopDEX for now"),
            Self::NonAscii(w) => write!(f, "\"{w}\" has letters the bot does not accept"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    Volume,
    Stats,
    Report,
    Status,
    Stop,
    Tickets,
    Help,
    Mute,
    Unmute,
    Unlink,
    Link,
    Long,
    Short,
    Close,
}

fn verb(w: &str) -> Option<Verb> {
    Some(match w {
        "volume" | "vol" | "v" => Verb::Volume,
        "stats" | "stat" | "statistics" => Verb::Stats,
        "report" | "summary" | "result" | "results" => Verb::Report,
        "status" => Verb::Status,
        "stop" | "end" | "halt" => Verb::Stop,
        "tickets" | "ticket" => Verb::Tickets,
        "help" | "commands" | "?" => Verb::Help,
        "mute" | "quiet" => Verb::Mute,
        "unmute" => Verb::Unmute,
        "unlink" => Verb::Unlink,
        "link" => Verb::Link,
        "long" | "buy" => Verb::Long,
        "short" | "sell" => Verb::Short,
        "close" | "exit" => Verb::Close,
        _ => return None,
    })
}

fn range(w: &str) -> Option<Range> {
    Some(match w {
        "today" | "day" | "24h" => Range::Today,
        "week" | "7d" => Range::Week,
        "epoch" => Range::Epoch,
        "all" | "alltime" | "all-time" | "total" => Range::All,
        _ => return None,
    })
}

/// Words that carry no meaning in a command and are skipped.
/// Question words let "how much vol did I make today?" read as the stats question.
const FILLER: &[&str] = &[
    "please", "pls", "plz", "for", "me", "my", "on", "of", "in", "a", "an", "the", "worth", "usd", "usdt", "$", "do", "make", "run", "start", "gm", "how",
    "much", "did", "i", "have", "has", "done", "made", "what", "whats", "is", "was", "so", "far", "mine",
];

/// Dollar amount, rounded up to a whole dollar: `50k`, `50,000`, `$1.5m`, `50000usd`, `12,345.2`.
fn amount(w: &str) -> Result<Option<u64>, ParseError> {
    let mut s = w.strip_prefix('$').unwrap_or(w);
    for unit in ["usdt", "usd", "$"] {
        if let Some(rest) = s.strip_suffix(unit) {
            s = rest;
            break;
        }
    }
    let mult: u128 = match s.chars().last() {
        Some('k') => 1_000,
        Some('m') => 1_000_000,
        _ => 1,
    };
    if mult > 1 {
        s = &s[..s.len() - 1];
    }
    if s.is_empty() || !s.starts_with(|c: char| c.is_ascii_digit()) {
        return Ok(None);
    }
    if !s.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.') {
        return Ok(None);
    }
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i, f),
        None => (s, ""),
    };
    if frac.contains('.') || frac.contains(',') {
        return Err(ParseError::BadAmount(w.to_string()));
    }
    // commas only as thousands separators: 1 to 3 digits, then groups of exactly 3
    if int.contains(',') {
        let groups: Vec<&str> = int.split(',').collect();
        let ok = groups[0].len() <= 3 && !groups[0].is_empty() && groups[1..].iter().all(|g| g.len() == 3);
        if !ok {
            return Err(ParseError::BadAmount(w.to_string()));
        }
    }
    let digits: String = int.chars().filter(char::is_ascii_digit).chain(frac.chars()).collect();
    if digits.len() > 24 {
        return Err(ParseError::BadAmount(w.to_string()));
    }
    let n: u128 = digits.parse().map_err(|_| ParseError::BadAmount(w.to_string()))?;
    let scale = 10u128.pow(frac.len() as u32);
    let dollars = (n * mult).div_ceil(scale);
    if dollars == 0 {
        return Err(ParseError::BadAmount(w.to_string()));
    }
    u64::try_from(dollars).map(Some).map_err(|_| ParseError::BadAmount(w.to_string()))
}

fn leverage(w: &str) -> Option<u8> {
    let n = w.strip_suffix('x')?;
    (!n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit())).then(|| n.parse().ok()).flatten()
}

fn link_code(w: &str) -> Option<String> {
    let up = w.to_ascii_uppercase();
    (up.len() >= 6 && up.len() <= 10 && up.starts_with("PM") && up.chars().all(|c| c.is_ascii_alphanumeric())).then_some(up)
}

/// Trailing and leading punctuation that is not part of a word.
fn trim(w: &str) -> &str {
    w.trim_matches(|c: char| matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '"' | '\'' | '(' | ')' | '[' | ']'))
}

#[derive(Default)]
struct Parts {
    verb: Option<Verb>,
    venue: Option<Venue>,
    market: Option<Market>,
    amount: Option<u64>,
    size: Option<u64>,
    leverage: Option<u8>,
    range: Option<Range>,
    code: Option<String>,
    all: bool,
}

fn set<T>(slot: &mut Option<T>, v: T, kind: &'static str, word: &str) -> Result<(), ParseError> {
    if slot.is_some() {
        return Err(ParseError::Ambiguous { kind, word: word.to_string() });
    }
    *slot = Some(v);
    Ok(())
}

/// Parses the command in a post that mentions `bot_handle` (without the `@`).
pub fn parse(text: &str, bot_handle: &str) -> Result<Command, ParseError> {
    let text: String = text.nfkc().collect();
    if text.trim_start().starts_with("RT @") {
        return Err(ParseError::Retweet);
    }
    let handle = format!("@{}", bot_handle.to_ascii_lowercase());
    // the line that holds the first mention of the bot, from the mention on
    let mut line_words = None;
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let Some(i) = words.iter().position(|w| trim(w).to_lowercase() == handle) {
            line_words = Some(words[i + 1..].to_vec());
            break;
        }
    }
    let words = line_words.ok_or(ParseError::NotForUs)?;

    let mut p = Parts::default();
    let mut expect_size = false;
    let mut expect_code = false;
    for raw in words {
        let w = trim(raw).to_lowercase();
        if w.is_empty() || w.starts_with('@') || w.starts_with('#') || w.starts_with("http") {
            continue;
        }
        if w.chars().any(|c| !c.is_ascii() && c.is_alphabetic()) {
            return Err(ParseError::NonAscii(trim(raw).to_string()));
        }
        if !w.is_ascii() {
            continue; // emoji and symbols carry no meaning
        }
        if expect_code {
            expect_code = false;
            set(&mut p.code, link_code(&w).ok_or_else(|| ParseError::Unknown(w.clone()))?, "link code", &w)?;
            continue;
        }
        if expect_size {
            expect_size = false;
            let a = amount(&w)?.ok_or_else(|| ParseError::BadAmount(w.clone()))?;
            set(&mut p.size, a, "order size", &w)?;
            continue;
        }
        if w == "size" || w == "order" {
            expect_size = true;
            continue;
        }
        if let Some(n) = w.strip_suffix("/order").or_else(|| w.strip_suffix("/o")) {
            let a = amount(n)?.ok_or_else(|| ParseError::BadAmount(w.clone()))?;
            set(&mut p.size, a, "order size", &w)?;
            continue;
        }
        if let Some(v) = verb(&w) {
            if v == Verb::Link {
                expect_code = true;
            }
            set(&mut p.verb, v, "command", &w)?;
            continue;
        }
        if let Some(&(_, venue)) = VENUES.iter().find(|(name, _)| *name == w) {
            match venue {
                Some(v) => set(&mut p.venue, v, "venue", &w)?,
                None => return Err(ParseError::UnsupportedVenue(trim(raw).to_string())),
            }
            continue;
        }
        let bare = w.strip_prefix('$').unwrap_or(&w);
        if let Some(&(_, m)) = MARKETS.iter().find(|(name, _)| *name == bare) {
            set(&mut p.market, m, "market", &w)?;
            continue;
        }
        if w == "all" && p.verb == Some(Verb::Close) {
            p.all = true;
            continue;
        }
        if let Some(r) = range(&w) {
            set(&mut p.range, r, "time range", &w)?;
            continue;
        }
        if let Some(l) = leverage(&w) {
            set(&mut p.leverage, l, "leverage", &w)?;
            continue;
        }
        if let Some(a) = amount(&w)? {
            set(&mut p.amount, a, "amount", &w)?;
            continue;
        }
        if link_code(&w).is_some() && p.verb.is_none() {
            // a bare code with no verb is still a link request
            set(&mut p.code, link_code(&w).expect("checked"), "link code", &w)?;
            continue;
        }
        if FILLER.contains(&w.as_str()) {
            continue;
        }
        return Err(ParseError::Unknown(trim(raw).to_string()));
    }
    if expect_size {
        return Err(ParseError::MissingAmount);
    }
    let venue = p.venue.unwrap_or(Venue::PopDex);
    let verb = match (p.verb, &p.code) {
        (Some(v), _) => Some(v),
        (None, Some(_)) => Some(Verb::Link),
        (None, None) if p.market.is_some() && p.amount.is_some() => Some(Verb::Volume),
        (None, None) => None,
    };
    Ok(match verb {
        None => Command::Help,
        Some(Verb::Link) => Command::Link { code: p.code.ok_or(ParseError::MissingCode)? },
        Some(Verb::Volume) => match p.amount {
            Some(target_usd) => Command::Volume { venue, market: p.market.ok_or(ParseError::MissingMarket)?, target_usd, order_usd: p.size },
            None => Command::Stats { venue, market: p.market, range: p.range },
        },
        Some(Verb::Stats) => Command::Stats { venue, market: p.market, range: p.range },
        Some(Verb::Report) => Command::Report,
        Some(Verb::Status) => Command::Status,
        Some(Verb::Stop) => Command::Stop,
        Some(Verb::Tickets) => Command::Tickets,
        Some(Verb::Help) => Command::Help,
        Some(Verb::Mute) => Command::Mute,
        Some(Verb::Unmute) => Command::Unmute,
        Some(Verb::Unlink) => Command::Unlink,
        Some(v @ (Verb::Long | Verb::Short)) => Command::Trade {
            venue,
            market: p.market.ok_or(ParseError::MissingMarket)?,
            side: if v == Verb::Long { Side::Long } else { Side::Short },
            usd: p.amount.ok_or(ParseError::MissingAmount)?,
            leverage: p.leverage,
        },
        Some(Verb::Close) => {
            // "close all" in either order ("all" before the verb reads as a time range)
            let all = p.all || p.range == Some(Range::All);
            if p.market.is_none() && !all {
                return Err(ParseError::MissingMarket);
            }
            Command::Close { venue, market: p.market }
        }
    })
}
