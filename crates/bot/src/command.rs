//! The command grammar: two forms, both read deterministically.
//!
//! - **Turbo**, one token in a fixed order (the whole post apart from mentions and links):
//!   open `<l|s><leverage><code><amount>` (`l10b50`, `lb50`), close `c<code>` (`cb`). The
//!   action letter always comes first, so every token has exactly one reading. The code is a
//!   CTC, a TTC, a long name or a full symbol (`codes.rs`).
//! - **Long form**, words in any order and any case: `long btc 50$ 10x`, `10x short eth 25`,
//!   `close tsla`. Codes and symbols both work; `a`, `an` and `at` are English words here.
//!   Leverage is written with an `x` (`25x`, `x25`), after `lev` or `leverage` (`lev 25`), or
//!   as the one bare whole number beside a size written as money or a percent
//!   (`long btc 500$ 25`, `long eth 50% 10`). Otherwise a bare number is an amount.
//!   A limit order is the long form only: `limit` and its price (`long btc 500$ limit 60k`,
//!   `close btc limit 62000` takes profit), and `cancel btc` cancels the open orders there.
//!   Turbo stays market orders, for speed. Never `@60000`: on X that is a mention.
//! - **Market making** (`maker.rs`), the long form only: `make start`, `make start btc 10x`
//!   (any order; no market is the default one, no leverage is 1x) and `make stop` (or
//!   `make stop btc`). It takes no amount: it quotes with the balance. Like an open with no
//!   amount, it runs only from a post that is nothing but the command.
//!
//! Amounts take `k` and `m` in both forms (`l10b200k`, `long btc 1.5m`). Persian and Arabic
//! digits read as digits. PopDEX is the only venue: `pd`, `popdex` and `*` may be written and
//! change nothing (`p` is PEPE); naming another exchange gets the reason it is not active.
//!
//! Strict about values: two different values of one kind (two markets, two sizes) are a
//! problem the parser reports, never a guess. A post that names two exchanges is not treated
//! as a trade at all: it gets no reply (a reply costs money). Only the author's own text is
//! read; @handles and links are skipped. Letters outside ASCII after NFKC (look-alike
//! characters) make a post unreadable rather than half-read.

use unicode_normalization::UnicodeNormalization;

use crate::codes;
use crate::markets::{Catalog, Market};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Long,
    Short,
    Close,
    /// Cancel the open orders in a market (the long form only).
    Cancel,
    /// Start market making (`make start`): in `market`, or the default one; at `leverage`.
    MakeStart,
    /// Stop market making (`make stop`), in `market` when one is named.
    MakeStop,
}

impl Action {
    pub fn word(self) -> &'static str {
        match self {
            Self::Long => "long",
            Self::Short => "short",
            Self::Close => "close",
            Self::Cancel => "cancel",
            Self::MakeStart => "make start",
            Self::MakeStop => "make stop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exchange {
    PopDex,
}

impl Exchange {
    pub fn name(self) -> &'static str {
        match self {
            Self::PopDex => "PopDEX",
        }
    }

    fn from_word(w: &str) -> Option<Self> {
        Some(match w {
            "pd" | "popdex" | "*" => Self::PopDex,
            _ => return None,
        })
    }
}

/// What the parser could read. A field left `None` is for the resolver to settle or refuse.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    pub action: Option<Action>,
    pub market: Option<Market>,
    pub exchange: Option<Exchange>,
    /// USD, rounded to cents.
    pub usd: Option<f64>,
    /// A share of the available balance, in percent (`50p`, or `50%` in the long form).
    pub pct: Option<f64>,
    pub leverage: Option<u32>,
    /// A limit order's price (`limit 60k`); None is a market order.
    pub limit: Option<f64>,
    /// Conflicts and unreadable values, in the words a reply can quote.
    pub problems: Vec<String>,
    /// Two different exchanges named: the post is left unanswered.
    pub exchange_conflict: bool,
    /// Read as a turbo token.
    pub turbo: bool,
    /// The whole post was a turbo token the bot could not read (`lzzz50`, `l0b50`, `cb50`):
    /// why, in the words the site shows. No reply; it counts toward the two-strike block.
    pub mistake: Option<String>,
    /// The long form had a word that is not part of a command (`gonna`, `tonight`, `should`):
    /// an open with no amount, or a close, is then an opinion or a question, not a trade.
    pub extra_words: bool,
}

impl Parsed {
    /// Every field the action needs is present and nothing conflicts.
    pub fn complete(&self) -> bool {
        self.problems.is_empty()
            && !self.opinion()
            && match self.action {
                // the market may be left to the default
                Some(Action::MakeStart | Action::MakeStop) => true,
                // an open with no size uses the whole available balance
                Some(_) => self.market.is_some(),
                None => false,
            }
    }

    /// A command with no amount among other words: an open ("gonna long btc tonight",
    /// "should I long btc?") or a close ("should I close btc?"). These act on the whole
    /// balance or the whole position, so they run only when the post is nothing but the
    /// command; this is never a trade (and never a strike: it is ordinary talk).
    pub fn opinion(&self) -> bool {
        self.extra_words && (self.whole_balance() || matches!(self.action, Some(Action::Close | Action::Cancel | Action::MakeStart | Action::MakeStop)))
    }

    /// A long or short with no amount: it opens with the whole available balance.
    pub fn whole_balance(&self) -> bool {
        matches!(self.action, Some(Action::Long | Action::Short)) && self.usd.is_none() && self.pct.is_none()
    }

    /// A trade, or a try at one: a complete command, or at least two of action, market and
    /// size (one may be missing, misspelled or in conflict). Only these get a reply; every
    /// other mention is left unanswered and is never read again or sent to the model. A post
    /// naming two exchanges is never one: it is left unanswered, like chatter.
    pub fn is_trade(&self) -> bool {
        !self.exchange_conflict
            && !self.opinion()
            && (self.complete()
                || [self.action.is_some(), self.market.is_some(), self.usd.is_some() || self.pct.is_some()].into_iter().filter(|b| *b).count() >= 2)
    }
}

/// Words that carry no value: they may appear anywhere and are skipped.
const FILLER: &[&str] = &[
    "open", "position", "pos", "a", "an", "the", "my", "on", "at", "with", "for", "of", "to", "please", "pls", "market", "size", "usd", "usdt", "lev",
    "leverage", "now", "me", "i", "want", "go", "in", "and", "trade", "order", "all",
];

fn set<T: PartialEq>(slot: &mut Option<T>, v: T, kind: &str, word: &str, problems: &mut Vec<String>) {
    match slot {
        Some(old) if *old != v => problems.push(format!("two {kind}s (\"{word}\")")),
        _ => *slot = Some(v),
    }
}

/// `10x` or `x10`.
fn leverage(w: &str) -> Option<u32> {
    let n = w.strip_suffix('x').or_else(|| w.strip_prefix('x'))?;
    whole_leverage(n)
}

/// A bare whole number that can be a leverage: 1 to 3 digits (`25`).
fn whole_leverage(n: &str) -> Option<u32> {
    (!n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit())).then(|| n.parse().ok()).flatten().filter(|l| *l > 0)
}

/// A limit price: digits with an optional decimal part, thousands commas, `k` or `m`, and a
/// `$` on either side (`60000`, `60k`, `$61,250.5`, `0.00001234`). Not rounded: a price can
/// need more places than a cent.
fn price_value(w: &str) -> Option<f64> {
    let s = w.trim_start_matches('$').trim_end_matches('$');
    let (s, mult) = match s.as_bytes().last() {
        Some(b'k') => (&s[..s.len() - 1], 1_000.0),
        Some(b'm') => (&s[..s.len() - 1], 1_000_000.0),
        _ => (s, 1.0),
    };
    if s.is_empty() || !s.as_bytes()[0].is_ascii_digit() || !s.bytes().all(|b| b.is_ascii_digit() || b == b',' || b == b'.') {
        return None;
    }
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    if frac.contains(['.', ',']) {
        return None;
    }
    if int.contains(',') {
        let groups: Vec<&str> = int.split(',').collect();
        if groups[0].is_empty() || groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3) {
            return None;
        }
    }
    let n: f64 = format!("{}.{}", int.replace(',', ""), if frac.is_empty() { "0" } else { frac }).parse().ok()?;
    let price = n * mult;
    (price > 0.0 && price.is_finite()).then_some(price)
}

/// An amount written as money, not a bare number: `$500`, `500$`, `500usd`, `2k`, `1.5m`.
fn marked_money(w: &str) -> bool {
    w.contains('$') || w.ends_with("usd") || w.ends_with("usdt") || w.ends_with('k') || w.ends_with('m')
}

/// `10`, `10$`, `$10`, `10usd`, `1.5k`, `50,000`, `12.5`. `Err` for a number that cannot be
/// read safely (`50,5`); `Ok(None)` for a word that is not an amount.
fn amount(w: &str) -> Result<Option<f64>, ()> {
    let s = w.trim_start_matches('$').trim_end_matches('$');
    let s = s.strip_suffix("usdt").or_else(|| s.strip_suffix("usd")).unwrap_or(s);
    let (s, mult) = match s.as_bytes().last() {
        Some(b'k') => (&s[..s.len() - 1], 1_000.0),
        Some(b'm') => (&s[..s.len() - 1], 1_000_000.0),
        _ => (s, 1.0),
    };
    if s.is_empty() || !s.as_bytes()[0].is_ascii_digit() {
        return Ok(None);
    }
    if !s.bytes().all(|b| b.is_ascii_digit() || b == b',' || b == b'.') {
        return Ok(None);
    }
    let (int, frac) = s.split_once('.').unwrap_or((s, ""));
    if frac.contains(',') || frac.contains('.') {
        return Err(());
    }
    // commas only as thousands separators, in groups of three
    if int.contains(',') {
        let groups: Vec<&str> = int.split(',').collect();
        if groups[0].is_empty() || groups[0].len() > 3 || groups[1..].iter().any(|g| g.len() != 3) {
            return Err(());
        }
    }
    let n: f64 = format!("{}.{}", int.replace(',', ""), if frac.is_empty() { "0" } else { frac }).parse().map_err(|_| ())?;
    let usd = (n * mult * 100.0).round() / 100.0;
    if usd <= 0.0 || !usd.is_finite() {
        return Err(());
    }
    Ok(Some(usd))
}

/// Persian and Arabic digits and separators as ASCII, then NFKC (full-width forms), lowercase.
fn normalize(text: &str) -> String {
    let ascii: String = text
        .chars()
        .map(|c| match c {
            '\u{06F0}'..='\u{06F9}' => char::from(b'0' + (c as u32 - 0x06F0) as u8),
            '\u{0660}'..='\u{0669}' => char::from(b'0' + (c as u32 - 0x0660) as u8),
            '\u{066B}' => '.',
            '\u{066C}' => ',',
            _ => c,
        })
        .collect();
    ascii.nfkc().collect::<String>().to_lowercase()
}

fn trim_punct(raw: &str) -> &str {
    raw.trim_matches(|c: char| matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '"' | '\'' | '(' | ')' | '[' | ']'))
}

/// `50p` (and `50%` in the long form): a share of the available balance, more than 0 and at
/// most 100. `Err` for a number out of range; `Ok(None)` for a word that is not a percent.
fn percent(w: &str, sign_too: bool) -> Result<Option<f64>, ()> {
    let Some(n) = w.strip_suffix('p').or_else(|| if sign_too { w.strip_suffix('%') } else { None }) else { return Ok(None) };
    if n.is_empty() || !n.as_bytes()[0].is_ascii_digit() || !n.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return Ok(None);
    }
    let v: f64 = n.parse().map_err(|_| ())?;
    if v > 0.0 && v <= 100.0 { Ok(Some(v)) } else { Err(()) }
}

/// What one token is to the turbo grammar.
enum Turbo {
    Trade(Parsed),
    /// A turbo try (it has a digit) the bot cannot read, and why.
    Mistake(String),
    /// Not a turbo token: a word.
    Not,
}

/// Reads a token strictly by position: the action letter, the leverage digits, the code
/// letters, the amount (none: the whole balance; `p`: a percent of it). A token with a digit
/// that does not read is a mistake; one without (`lmao`, `cool`) is just a word.
fn turbo(w: &str, cat: &dyn Catalog) -> Turbo {
    if !w.is_ascii() || w.len() < 2 {
        return Turbo::Not;
    }
    let attempt = w.bytes().any(|b| b.is_ascii_digit());
    let miss = |why: String| if attempt { Turbo::Mistake(why) } else { Turbo::Not };
    let (first, rest) = w.split_at(1);
    match first {
        "c" => {
            if !rest.bytes().all(|b| b.is_ascii_lowercase()) {
                return miss(format!("a close takes only a market code (\"{w}\")"));
            }
            match codes::turbo_market(rest, cat) {
                Some(market) => Turbo::Trade(Parsed { action: Some(Action::Close), market: Some(market), turbo: true, ..Parsed::default() }),
                None => Turbo::Not,
            }
        }
        "l" | "s" => {
            let lev_end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            let (lev, rest) = rest.split_at(lev_end);
            let code_end = rest.find(|c: char| !c.is_ascii_lowercase()).unwrap_or(rest.len());
            let (code, amt) = rest.split_at(code_end);
            if code.is_empty() {
                return miss(format!("no market code (\"{w}\")"));
            }
            let leverage = if lev.is_empty() {
                None
            } else {
                match lev.parse::<u32>() {
                    Ok(l) if l > 0 && lev.len() <= 3 => Some(l),
                    _ => return miss(format!("leverage {lev} cannot be used (\"{w}\")")),
                }
            };
            let Some(market) = codes::turbo_market(code, cat) else {
                return if codes::RESERVED.iter().any(|(k, _)| *k == code) {
                    miss(format!("\"{code}\" is a reserved code (\"{w}\")"))
                } else {
                    miss(format!("unknown market code \"{code}\" (\"{w}\")"))
                };
            };
            let (usd, pct) = if amt.is_empty() {
                (None, None)
            } else if amt.ends_with('p') {
                match percent(amt, false) {
                    Ok(Some(v)) => (None, Some(v)),
                    _ => return miss(format!("the percent must be more than 0 and at most 100 (\"{w}\")")),
                }
            } else {
                match amount(amt) {
                    Ok(Some(v)) => (Some(v), None),
                    _ => return miss(format!("unreadable amount \"{amt}\" (\"{w}\")")),
                }
            };
            let action = if first == "l" { Action::Long } else { Action::Short };
            Turbo::Trade(Parsed { action: Some(action), market: Some(market), usd, pct, leverage, turbo: true, ..Parsed::default() })
        }
        _ => Turbo::Not,
    }
}

/// Reads a post's own text. Never fails: what it cannot read goes into `problems`. `cat` is
/// PopDEX's catalog, for symbols that have no code.
pub fn parse(text: &str, cat: &dyn Catalog) -> Parsed {
    let norm = normalize(text);
    let words: Vec<&str> = norm
        .split_whitespace()
        .filter(|w| !(w.starts_with('@') || w.starts_with("http://") || w.starts_with("https://")))
        .map(trim_punct)
        .filter(|w| !w.is_empty())
        .collect();
    // a turbo token is the whole post; emoji and hashtags beside it do not count
    let core: Vec<&str> = words.iter().copied().filter(|w| w.chars().any(|c| c.is_alphanumeric()) && !w.starts_with('#')).collect();
    if let [only] = core.as_slice() {
        match turbo(only, cat) {
            Turbo::Trade(p) => return p,
            Turbo::Mistake(why) => return Parsed { mistake: Some(why), turbo: true, ..Parsed::default() },
            Turbo::Not => {}
        }
    }
    let mut p = Parsed::default();
    // `@60000` reads like a limit price but is a mention on X (and is skipped as one): never
    // let it pass for a market order. Only after the handles a reply starts with: X writes the
    // thread's handles there, and a handle may be all digits (`@2024`).
    for w in norm.split_whitespace().map(trim_punct).skip_while(|w| w.starts_with('@')) {
        if let Some(n) = w.strip_prefix('@').filter(|n| price_value(n).is_some()) {
            p.problems.push(format!("a limit price is written as limit {n}, not @{n}"));
        }
    }
    // amounts as read, (usd, written as money, word): a bare one may turn out to be the leverage
    let mut amounts: Vec<(f64, bool, &str)> = Vec::new();
    // the word before was `lev` or `leverage`: a bare number now is the leverage
    let mut after_lev = false;
    // the word before was `limit`: the next word is the price
    let mut after_limit = false;
    // `make` with `start` or `stop`: market making
    let (mut make_word, mut start_word, mut stop_word) = (false, false, false);
    // market words, strong and weak (codes.rs): a weak one counts only without a strong one
    let mut strong: Vec<(Market, &str)> = Vec::new();
    let mut weak: Vec<(Market, &str)> = Vec::new();
    for &w in &words {
        if w == "*" {
            // the one symbol the template reads: PopDEX
            p.exchange_conflict |= p.exchange.is_some_and(|e| e != Exchange::PopDex);
            set(&mut p.exchange, Exchange::PopDex, "exchange", w, &mut p.problems);
            continue;
        }
        if !w.chars().any(|c| c.is_alphanumeric()) || w.starts_with('#') {
            continue; // punctuation, emoji, hashtags
        }
        if w.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) {
            p.problems.push(format!("an unreadable word (\"{w}\")"));
            continue;
        }
        let cashtag = w.starts_with('$') && w[1..].starts_with(|c: char| c.is_ascii_alphabetic());
        let word = if cashtag { &w[1..] } else { w };
        let lev_word = matches!(word, "lev" | "leverage");
        let lev_follows = std::mem::replace(&mut after_lev, lev_word);
        let limit_follows = std::mem::replace(&mut after_limit, word == "limit");
        if limit_follows {
            match price_value(w) {
                Some(price) => set(&mut p.limit, price, "price", w, &mut p.problems),
                None => p.problems.push(format!("a limit needs its price right after it (\"limit {w}\")")),
            }
            continue;
        }
        if word == "limit" {
            continue;
        }
        match word {
            "make" => make_word = true,
            "start" => start_word = true,
            "stop" => stop_word = true,
            _ => {}
        }
        if matches!(word, "make" | "start" | "stop") {
            continue;
        }
        if let Some(a) = match word {
            "long" => Some(Action::Long),
            "short" => Some(Action::Short),
            "close" => Some(Action::Close),
            "cancel" => Some(Action::Cancel),
            _ => None,
        } {
            set(&mut p.action, a, "action", word, &mut p.problems);
        } else if let Some(e) = Exchange::from_word(word) {
            p.exchange_conflict |= p.exchange.is_some_and(|old| old != e);
            set(&mut p.exchange, e, "exchange", word, &mut p.problems);
        } else if matches!(word, "usd" | "usdt") {
            // `500 usd`: the number before is money
            if let Some(last) = amounts.last_mut() {
                last.1 = true;
            }
        } else if FILLER.contains(&word) {
        } else if let Some(l) = lev_follows.then(|| whole_leverage(word)).flatten() {
            set(&mut p.leverage, l, "leverage", word, &mut p.problems);
        } else if let Some((m, is_strong)) = codes::word_market(word, cashtag, cat) {
            let list = if is_strong { &mut strong } else { &mut weak };
            if !list.iter().any(|(old, _)| *old == m) {
                list.push((m, word));
            }
        } else if let Some(l) = leverage(word) {
            set(&mut p.leverage, l, "leverage", word, &mut p.problems);
        } else if let Some(pct) = percent(w, true).unwrap_or_else(|()| {
            p.problems.push(format!("a percent must be more than 0 and at most 100 (\"{w}\")"));
            None
        }) {
            set(&mut p.pct, pct, "size", w, &mut p.problems);
        } else {
            match amount(w) {
                Ok(Some(usd)) => amounts.push((usd, marked_money(w), w)),
                Err(()) => p.problems.push(format!("an unreadable amount (\"{w}\")")),
                // other words are skipped: the resolver decides whether what is left is enough,
                // but an open with no amount among them is not a command (`opinion`)
                Ok(None) => p.extra_words = true,
            }
        }
    }
    if after_limit {
        p.problems.push("a limit needs its price right after it (\"limit\")".into());
    }
    // A size written as money or a percent, and one bare whole number beside it: that number
    // is the leverage (`long btc 500$ 25`, `long eth 50% 10`). Two bare numbers stay two sizes.
    let marked_size = p.pct.is_some() || amounts.iter().any(|a| a.1);
    let bare: Vec<usize> = amounts.iter().enumerate().filter(|(_, a)| !a.1).map(|(i, _)| i).collect();
    if p.leverage.is_none()
        && marked_size
        && let [only] = bare.as_slice()
        && let Some(l) = whole_leverage(amounts[*only].2)
    {
        amounts.remove(*only);
        p.leverage = Some(l);
    }
    for (usd, _, w) in amounts {
        set(&mut p.usd, usd, "size", w, &mut p.problems);
    }
    if p.usd.is_some() && p.pct.is_some() {
        p.problems.push("two sizes (an amount and a percent)".into());
    }
    // a weak word passed over for a stronger one is an extra word too ("long btc for me n u")
    if !strong.is_empty() && !weak.is_empty() {
        p.extra_words = true;
    }
    let named = if strong.is_empty() { weak } else { strong };
    match named.as_slice() {
        [] => {}
        [(m, _)] => p.market = Some(m.clone()),
        [_, (_, second), ..] => p.problems.push(format!("two markets (\"{second}\")")),
    }
    if make_word && (start_word || stop_word) {
        if start_word && stop_word {
            p.problems.push("make start or make stop, not both".into());
        }
        match p.action {
            None => {
                p.action = Some(if stop_word { Action::MakeStop } else { Action::MakeStart });
                if p.usd.is_some() || p.pct.is_some() || p.limit.is_some() {
                    p.problems.push("market making quotes with your balance, so it takes no amount; write the leverage as 10x".into());
                }
                if p.action == Some(Action::MakeStop) && p.leverage.is_some() {
                    p.problems.push("make stop takes a market at most".into());
                }
            }
            // beside another command they are only words, as they always were
            Some(_) => p.extra_words = true,
        }
    } else {
        // `make`, `start` and `stop` are commands only together
        p.extra_words |= make_word || start_word || stop_word;
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markets::tests::Listed;

    const CAT: Listed =
        Listed(&["BTC", "ETH", "SOL", "SUI", "NEAR", "PUMP", "KPEPE", "US500", "TECH100", "TSLA", "NVDA", "XAU", "CL", "LINK", "SOXL", "SPCX", "XRP"]);

    fn p(t: &str) -> Parsed {
        parse(t, &CAT)
    }

    fn m(t: &str) -> Option<Market> {
        Some(Market::new(t))
    }

    #[test]
    fn turbo_reads_strictly_by_position() {
        let x = p("@pinsbot l10b50");
        assert_eq!((x.action, x.market.clone(), x.leverage, x.usd, x.turbo), (Some(Action::Long), m("BTC"), Some(10), Some(50.0), true));
        assert!(x.complete());
        let x = p("lb50");
        assert_eq!((x.action, x.market.clone(), x.leverage, x.usd), (Some(Action::Long), m("BTC"), None, Some(50.0)), "leverage left out");
        assert_eq!(p("l10btc50"), p("l10b50"), "the full symbol is the same trade");
        let x = p("s5na250");
        assert_eq!((x.action, x.market.clone(), x.leverage, x.usd), (Some(Action::Short), m("NVDA"), Some(5), Some(250.0)));
        assert_eq!(p("lsui50").market, m("SUI"), "a listed symbol with no code");
        assert_eq!(p("lp50").market, m("KPEPE"), "p is PEPE");
        assert_eq!(p("lan50").market, m("AMZN"), "an is a code in turbo");
        let x = p("cb");
        assert_eq!((x.action, x.market.clone(), x.usd), (Some(Action::Close), m("BTC"), None));
        assert!(x.complete());
        assert_eq!(p("ccl").market, m("CL"));
        // read by position (docs/market-codes.md)
        assert_eq!((p("sx500").action, p("sx500").market), (Some(Action::Short), m("XRP")));
        assert_eq!((p("sl500").action, p("sl500").market), (Some(Action::Short), m("LINK")));
        assert_eq!((p("cl").action, p("cl").market), (Some(Action::Close), m("LINK")));
        assert_eq!(p("ssx500").market, m("SPCX"));
        assert_eq!(p("lsl500").market, m("SOXL"));
    }

    #[test]
    fn turbo_amounts_take_k_m_dollars_and_persian_digits() {
        assert_eq!(p("l10b200k").usd, Some(200_000.0));
        assert_eq!(p("lb1.5m").usd, Some(1_500_000.0));
        assert_eq!(p("lb$50").usd, Some(50.0));
        assert_eq!(p("lb50$").usd, Some(50.0));
        assert_eq!(p("LB50").usd, Some(50.0), "any case");
        assert_eq!(p("l10b۵۰").usd, Some(50.0), "Persian digits");
        assert_eq!(p("lb٥٠").usd, Some(50.0), "Arabic digits");
        assert_eq!(p("lb50!").usd, Some(50.0), "trailing punctuation");
    }

    #[test]
    fn the_whole_balance_and_percent_forms() {
        // every form, on BTC (a CTC) and NVDA (a TTC), long and short
        // (token, action, market, leverage, amount, percent)
        type Case = (&'static str, Action, &'static str, Option<u32>, Option<f64>, Option<f64>);
        let cases: [Case; 24] = [
            ("lb", Action::Long, "BTC", None, None, None),
            ("sb", Action::Short, "BTC", None, None, None),
            ("lna", Action::Long, "NVDA", None, None, None),
            ("sna", Action::Short, "NVDA", None, None, None),
            ("l10b", Action::Long, "BTC", Some(10), None, None),
            ("s10b", Action::Short, "BTC", Some(10), None, None),
            ("l5na", Action::Long, "NVDA", Some(5), None, None),
            ("s5na", Action::Short, "NVDA", Some(5), None, None),
            ("lb50", Action::Long, "BTC", None, Some(50.0), None),
            ("sb50", Action::Short, "BTC", None, Some(50.0), None),
            ("lna250", Action::Long, "NVDA", None, Some(250.0), None),
            ("sna250", Action::Short, "NVDA", None, Some(250.0), None),
            ("l10b50", Action::Long, "BTC", Some(10), Some(50.0), None),
            ("s10b50", Action::Short, "BTC", Some(10), Some(50.0), None),
            ("l5na250", Action::Long, "NVDA", Some(5), Some(250.0), None),
            ("s5na250", Action::Short, "NVDA", Some(5), Some(250.0), None),
            ("lb50p", Action::Long, "BTC", None, None, Some(50.0)),
            ("sb50p", Action::Short, "BTC", None, None, Some(50.0)),
            ("lna25p", Action::Long, "NVDA", None, None, Some(25.0)),
            ("sna25p", Action::Short, "NVDA", None, None, Some(25.0)),
            ("l10b50p", Action::Long, "BTC", Some(10), None, Some(50.0)),
            ("s10b50p", Action::Short, "BTC", Some(10), None, Some(50.0)),
            ("l5na25p", Action::Long, "NVDA", Some(5), None, Some(25.0)),
            ("s5na25p", Action::Short, "NVDA", Some(5), None, Some(25.0)),
        ];
        for (t, action, market, lev, usd, pct) in cases {
            let x = p(t);
            assert_eq!((x.action, x.market.clone(), x.leverage, x.usd, x.pct, x.turbo), (Some(action), m(market), lev, usd, pct, true), "{t}");
            assert!(x.complete() && x.is_trade() && x.mistake.is_none(), "{t}");
            assert_eq!(x.whole_balance(), usd.is_none() && pct.is_none(), "{t}");
        }
        assert_eq!(p("l10btc").market, m("BTC"), "full symbols too");
        assert_eq!((p("lp50p").market, p("lp50p").pct), (m("KPEPE"), Some(50.0)), "p is PEPE before the digits and percent after");
        assert_eq!(p("lb12.5p").pct, Some(12.5));
        assert_eq!(p("lb100p").pct, Some(100.0));
        assert_eq!(p("l10b50 🚀").usd, Some(50.0), "emoji beside the token do not count");
        assert_eq!(p("l10b50 #btc").usd, Some(50.0), "nor hashtags");
        // the long form: no amount is the whole balance, % or p a share of it
        let x = p("long btc 10x");
        assert!(x.complete() && x.whole_balance() && x.leverage == Some(10));
        assert_eq!(p("long btc 50% 10x").pct, Some(50.0));
        assert_eq!(p("short nvda 25p").pct, Some(25.0));
        assert_eq!(p("long p 50").market, m("KPEPE"), "p alone is still PEPE");
        assert!(p("long btc 50$ 20%").problems[0].contains("two sizes"));
        assert!(p("long btc 150%").problems[0].contains("at most 100"));
    }

    #[test]
    fn the_whole_balance_only_for_a_post_that_is_nothing_but_a_command() {
        // opinions and questions with an action and a market but no amount: never a trade
        for t in [
            "@pinsbot gonna long btc tonight",
            "@pinsbot I'd never short eth",
            "@pinsbot should I long btc?",
            "@pinsbot long btc for me n u",
            "@pinsbot long btc near the top",
            "@pinsbot short eth lol",
        ] {
            let x = p(t);
            assert!(x.opinion() && !x.is_trade() && !x.complete() && x.mistake.is_none(), "talk, not a trade, not a strike: {t}");
        }
        // a post of command words only: the whole balance
        for t in [
            "@pinsbot long btc",
            "@pinsbot long btc 10x",
            "@pinsbot please open long btc 10x",
            "@pinsbot long $btc 10x pd",
            "@pinsbot long btc 🚀",
            "@pinsbot long btc #pins",
        ] {
            let x = p(t);
            assert!(x.complete() && x.whole_balance() && !x.opinion(), "a command: {t}");
        }
        // a close acts on the whole position: the same rule
        for t in ["@pinsbot should I close btc?", "@pinsbot never close eth", "@pinsbot close btc lol", "@pinsbot gonna close btc tonight"] {
            let x = p(t);
            assert!(x.opinion() && !x.is_trade() && x.mistake.is_none(), "talk, not a close: {t}");
        }
        for t in ["@pinsbot close btc", "@pinsbot please close my btc position now", "@pinsbot close all btc", "@pinsbot close btc pd", "@pinsbot cb"] {
            let x = p(t);
            assert!(x.complete() && x.action == Some(Action::Close) && !x.opinion(), "a close: {t}");
        }
        // a written amount or percent makes the intent clear: extra words are fine
        assert_eq!(p("@pinsbot long btc 50$ tonight").usd, Some(50.0));
        assert!(p("@pinsbot long btc 50$ tonight").complete());
        assert!(p("@pinsbot long btc 50% tonight").complete());
        // turbo is one token anyway
        assert!(p("@pinsbot l10b").complete() && !p("@pinsbot l10b").opinion());
    }

    #[test]
    fn mistakes_are_turbo_tries_with_a_digit_that_do_not_read() {
        for (t, why) in [
            ("lzzz50", "unknown market code"),
            ("lk50", "reserved code"),
            ("l0b50", "leverage 0"),
            ("l1000b50", "leverage 1000"),
            ("cb50", "a close takes only a market code"),
            ("lb5o", "unreadable amount"),
            ("lb150p", "the percent"),
            ("lb0p", "the percent"),
            ("s2", "no market code"),
            ("l10zz", "unknown market code"),
            ("l8r", "unknown market code"),
        ] {
            let x = p(t);
            assert!(x.mistake.as_deref().is_some_and(|m| m.contains(why)), "{t}: {:?}", x.mistake);
            assert!(!x.is_trade() && x.action.is_none(), "{t}: never executed");
        }
        for t in ["lmao", "sure", "cool", "cute", "lfg", "c", "lb50 lfg", "long", "close", "short", "gm"] {
            let x = p(t);
            assert!(x.mistake.is_none(), "a word, not a mistake: {t}");
        }
        assert!(!p("lb50 lfg").is_trade(), "a turbo token inside a sentence is not read");
    }

    #[test]
    fn the_long_form_examples() {
        let x = p("@pinsbot open long 10x btc 10$");
        assert_eq!((x.action, x.market.clone(), x.leverage, x.usd, x.exchange), (Some(Action::Long), m("BTC"), Some(10), Some(10.0), None));
        assert!(x.complete() && !x.turbo);
        let x = p("@pinsbot short eth 50 PD");
        assert_eq!((x.action, x.market.clone(), x.usd, x.exchange), (Some(Action::Short), m("ETH"), Some(50.0), Some(Exchange::PopDex)));
        assert_eq!(p("close tsla").market, m("TSLA"));
        assert_eq!(p("long p 50").market, m("KPEPE"), "p is PEPE, not PopDEX");
        assert_eq!(p("long sui 50").market, m("SUI"), "any listed symbol");
        assert_eq!(p("long us500 50").market, m("US500"), "symbols with digits in the long form");
        assert_eq!(p("long nasdaq 50").market, m("TECH100"));
        assert_eq!(p("long gold 50").market, m("XAU"));
        assert_eq!(p("long btc 200k").usd, Some(200_000.0));
        assert_eq!(p("long btc 1.5m").usd, Some(1_500_000.0));
        assert_eq!(p("long btc ۵۰").usd, Some(50.0));
    }

    #[test]
    fn a_limit_price_follows_limit_in_the_long_form() {
        let read = |t: &str| {
            let x = p(t);
            assert!(x.problems.is_empty(), "{t}: {:?}", x.problems);
            (x.action, x.usd, x.leverage, x.limit)
        };
        assert_eq!(read("long btc 500$ limit 60k"), (Some(Action::Long), Some(500.0), None, Some(60_000.0)));
        assert_eq!(read("long btc limit 60000 500$ 25x"), (Some(Action::Long), Some(500.0), Some(25), Some(60_000.0)), "any order");
        assert_eq!(read("long btc 500$ 25 limit 60k"), (Some(Action::Long), Some(500.0), Some(25), Some(60_000.0)), "with a bare leverage");
        assert_eq!(read("short eth 100$ limit 1,650.5"), (Some(Action::Short), Some(100.0), None, Some(1_650.5)));
        assert_eq!(read("long kpepe 50$ limit 0.00001234"), (Some(Action::Long), Some(50.0), None, Some(0.000_012_34)), "small prices keep their places");
        assert_eq!(read("close btc limit 62000"), (Some(Action::Close), None, None, Some(62_000.0)), "a take-profit close");
        assert_eq!(read("long btc 500$"), (Some(Action::Long), Some(500.0), None, None), "no limit: a market order");
        let refused = |t: &str| p(t).problems.join("; ");
        assert!(refused("long btc 500$ limit").contains("limit needs its price"));
        assert!(refused("long btc 500$ limit soon").contains("limit needs its price"));
        assert!(refused("long btc 500$ limit 60k limit 61k").contains("two prices"));
        assert!(refused("long btc 500$ @60000").contains("written as limit 60000, not @60000"), "a mention never passes for a market order");
        assert!(p("@2024 @pinsbot long btc 500$").problems.is_empty(), "a reply under an account with a handle of digits still trades");
        // the turbo form stays market orders
        assert_eq!((p("l25b500").limit, p("l25b500").turbo), (None, true));
    }

    #[test]
    fn cancel_takes_a_market_in_the_long_form() {
        let x = p("cancel btc");
        assert_eq!((x.action, x.market.clone(), x.complete(), x.is_trade()), (Some(Action::Cancel), m("BTC"), true, true));
        assert!(p("should I cancel btc").opinion(), "talk about cancelling is not a command");
        assert!(!p("cancel").complete(), "cancel names its market");
    }

    #[test]
    fn make_start_and_make_stop_in_any_order() {
        let read = |t: &str| {
            let x = p(t);
            assert!(x.problems.is_empty() && x.complete() && x.is_trade() && !x.opinion(), "{t}: {x:?}");
            (x.action, x.market.clone(), x.leverage)
        };
        assert_eq!(read("@pinsbot make start"), (Some(Action::MakeStart), None, None), "the default market, 1x");
        assert_eq!(read("make start 10x btc"), (Some(Action::MakeStart), m("BTC"), Some(10)));
        assert_eq!(read("make start btc 10x"), (Some(Action::MakeStart), m("BTC"), Some(10)));
        assert_eq!(read("make start btc"), (Some(Action::MakeStart), m("BTC"), None));
        assert_eq!(read("Make Start ETH lev 5 pd"), (Some(Action::MakeStart), m("ETH"), Some(5)));
        assert_eq!(read("@pinsbot make stop"), (Some(Action::MakeStop), None, None));
        assert_eq!(read("make stop btc"), (Some(Action::MakeStop), m("BTC"), None));
        // talk, never a command and never a strike
        for t in ["@pinsbot make sure you stop", "make it stop lol", "gonna make start btc tonight", "start btc", "stop", "make btc 10x"] {
            let x = p(t);
            assert!(!x.is_trade() && x.mistake.is_none(), "{t}: {x:?}");
        }
        // what it cannot take, with the reason
        let refused = |t: &str| p(t).problems.join("; ");
        assert!(refused("make start btc 500$").contains("takes no amount; write the leverage as 10x"));
        assert!(refused("make start btc 10").contains("takes no amount"), "a bare number is not a leverage here");
        assert!(refused("make start stop").contains("not both"));
        assert!(!p("long btc make start").is_trade(), "beside another command, make and start are words: talk");
        assert_eq!(p("long btc 50$ make it stop").usd, Some(50.0), "a trade with them in it trades as before");
        assert!(p("long btc 50$ make it stop").complete());
        assert!(refused("make stop btc 10x").contains("make stop takes a market at most"));
        // no short form: these are plain words
        for t in ["v10k", "vb10k", "v0", "mb"] {
            assert!(!p(t).is_trade() && p(t).mistake.is_none(), "{t}");
        }
    }

    #[test]
    fn a_bare_number_beside_a_marked_size_is_the_leverage() {
        let read = |t: &str| {
            let x = p(t);
            assert!(x.problems.is_empty(), "{t}: {:?}", x.problems);
            (x.usd, x.pct, x.leverage)
        };
        // a size written as money, and one bare whole number: the leverage, in any order
        for t in ["long btc 500$ 25", "long btc $500 25", "long btc 25 500$", "25 long btc 500usd", "long btc 500 usd 25"] {
            assert_eq!(read(t), (Some(500.0), None, Some(25)), "{t}");
        }
        assert_eq!(read("long btc 2k 10"), (Some(2_000.0), None, Some(10)));
        assert_eq!(read("long eth 50% 10"), (None, Some(50.0), Some(10)), "a percent is a marked size too");
        // a number after lev or leverage is the leverage
        assert_eq!(read("long btc 500 lev 25"), (Some(500.0), None, Some(25)));
        assert_eq!(read("long btc leverage 5 100$"), (Some(100.0), None, Some(5)));
        assert_eq!(read("long btc lev 25"), (None, None, Some(25)), "no amount: the whole balance, at 25x");
        assert_eq!(read("long btc 50$ 10x"), (Some(50.0), None, Some(10)), "the x form is unchanged");
        assert_eq!(read("long btc 50"), (Some(50.0), None, None), "a bare number alone is an amount");
        // still two sizes: nothing tells which is which, or the leverage is already written
        for t in ["long btc 10 20", "long btc 500$ 25 10x", "long btc 500$ 2.5", "long btc 500$ 1000$", "long btc 500$ 2,000"] {
            assert!(p(t).problems.iter().any(|e| e.contains("two sizes")), "{t}: {:?}", p(t).problems);
        }
        assert!(p("long btc 500$ 25 30").problems.iter().any(|e| e.contains("two sizes")), "two bare numbers beside the size");
    }

    #[test]
    fn any_order_any_case_and_amount_forms() {
        for t in ["BTC 10$ LONG 10X", "10x $10 long Bitcoin", "long btc x10 10usd", "Long $BTC 10 10x popdex"] {
            let x = p(t);
            assert_eq!((x.action, x.market, x.usd, x.leverage), (Some(Action::Long), m("BTC"), Some(10.0), Some(10)), "{t}");
        }
        assert_eq!(p("long eth 1.5k").usd, Some(1_500.0));
        assert_eq!(p("long eth 1,500").usd, Some(1_500.0));
        assert_eq!(p("long eth 12.345").usd, Some(12.35));
        for t in ["short eth 50 *", "* short eth 50", "short eth 50 popdex", "short eth 50 pd"] {
            let x = p(t);
            assert_eq!((x.exchange, x.action, x.usd), (Some(Exchange::PopDex), Some(Action::Short), Some(50.0)), "{t}");
            assert!(x.complete(), "{t}");
        }
        assert_eq!(p("short eth 50").exchange, None);
            assert!(p(t).exchange_conflict && !p(t).is_trade(), "two exchanges: no reply at all: {t}");
        }
        assert!(!p("long btc 10 pd popdex *").exchange_conflict, "PopDEX named three ways is one exchange");
        assert!(p("long btc").whole_balance() && p("short eth pd").whole_balance(), "an open with no size uses the whole balance");
        assert!(!p("close btc").whole_balance() && !p("long btc 20$").whole_balance() && !p("btc").whole_balance());
    }

    #[test]
    fn weak_words_never_beat_a_real_market() {
        assert_eq!(p("long btc 50 near the top").market, m("BTC"));
        assert_eq!(p("long btc 50 for me n u, lets pump it").market, m("BTC"));
        assert_eq!(p("long near 50").market, m("NEAR"), "alone, a weak word names its market");
        assert_eq!(p("long $pump 50 near").market, m("PUMP"), "a cashtag is strong");
        assert!(p("long near pump 50").problems[0].contains("two markets"), "two weak words and nothing stronger");
        assert_eq!(p("long amzn 50 at 10x").market, None, "amzn is not in this catalog; at is a word");
    }

    #[test]
    fn conflicts_and_gaps_are_reported_not_guessed() {
        let x = p("long btc eth 10$");
        assert!(!x.complete() && x.problems[0].contains("two markets"));
        assert!(p("long btc 10 20").problems[0].contains("two sizes"));
        assert!(p("long btc 50,5").problems[0].contains("unreadable amount"));
        assert!(p("lоng btc 10").problems[0].contains("unreadable word"), "a Cyrillic o");
        let x = p("btc 10$ 2x");
        assert!(x.action.is_none() && !x.complete(), "no action: for the resolver");
        assert!(p("long btc").complete(), "an open with no size is complete: the whole balance");
        assert!(p("close eth").complete(), "a close needs none");
        assert_eq!(p("long btc 10 10").problems, Vec::<String>::new(), "the same value twice is fine");
        assert!(p("gm 🚀 https://t.co/x @someone").problems.is_empty());
        assert_eq!(p("long pltr 50").market, m("PLTR"), "a name PopDEX does not list is kept, so the reply can say so");
    }

    #[test]
    fn only_trades_and_tries_at_one_count() {
        for t in ["@pinsbot long btc 10$", "close eth", "long btc", "buy some btc 20$", "long btc eth 20$", "short 50", "lb50", "cb"] {
            assert!(p(t).is_trade(), "{t}");
        }
        for t in ["@pinsbot gm", "thanks!", "btc to the moon", "long day", "what is 50x?", "@pinsbot how do I start", "ok", "lfg"] {
            assert!(!p(t).is_trade(), "{t}");
        }
    }
}
