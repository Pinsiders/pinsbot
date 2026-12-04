//! The command template: an action, a market, a size in USD, optional leverage and an
//! optional exchange, in any order and any case. Without an exchange the trade goes to
//!
//!
//! Deterministic and strict about values: two different values of one kind (two markets,
//! two sizes) are a problem the parser reports, never a guess. A post that names two
//! exchanges is not treated as a trade at all: it gets no reply (a reply costs money). Only the author's own text is
//! read; @handles and links are skipped. Letters outside ASCII after NFKC (look-alike
//! characters) make a post unreadable rather than half-read.

use unicode_normalization::UnicodeNormalization;

use crate::markets::Market;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Long,
    Short,
    Close,
}

impl Action {
    pub fn word(self) -> &'static str {
        match self {
            Self::Long => "long",
            Self::Short => "short",
            Self::Close => "close",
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
            "p" | "pd" | "popdex" | "*" => Self::PopDex,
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
    pub leverage: Option<u32>,
    /// Conflicts and unreadable values, in the words a reply can quote.
    pub problems: Vec<String>,
    /// Two different exchanges named: the post is left unanswered.
    pub exchange_conflict: bool,
}

impl Parsed {
    /// Every field the action needs is present and nothing conflicts.
    pub fn complete(&self) -> bool {
        self.problems.is_empty()
            && match self.action {
                Some(Action::Close) => self.market.is_some(),
                Some(_) => self.market.is_some() && self.usd.is_some(),
                None => false,
            }
    }
}

impl Parsed {
    /// A trade, or a try at one: a complete command, or at least two of action, market and
    /// size (one may be missing, misspelled or in conflict). Only these get a reply; every
    /// other mention is left unanswered and is never read again or sent to the model.
    /// A long or short with no size: nothing can be executed, and it is left unanswered
    /// (the size is never guessed).
    pub fn missing_size(&self) -> bool {
        matches!(self.action, Some(Action::Long | Action::Short)) && self.usd.is_none()
    }

    /// A post naming two exchanges is never one: it is left unanswered, like chatter.
    pub fn is_trade(&self) -> bool {
        !self.exchange_conflict
            && (self.complete() || [self.action.is_some(), self.market.is_some(), self.usd.is_some()].into_iter().filter(|b| *b).count() >= 2)
    }
}

/// The words the parser reads as an action, for the Filtered Stream rule.
pub const ACTION_WORDS: [&str; 3] = ["long", "short", "close"];

/// Words that carry no value: they may appear anywhere and are skipped.
const FILLER: &[&str] = &[
    "open", "position", "pos", "a", "an", "the", "my", "on", "at", "with", "for", "of", "to", "please", "pls", "market", "size", "usd", "usdt", "lev",
    "leverage", "now", "me", "i", "want", "go", "in", "and", "trade", "order",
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
    (!n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit())).then(|| n.parse().ok()).flatten()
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

/// Reads a post's own text. Never fails: what it cannot read goes into `problems`.
pub fn parse(text: &str) -> Parsed {
    let norm: String = text.nfkc().collect::<String>().to_lowercase();
    let mut p = Parsed::default();
    for raw in norm.split_whitespace() {
        if raw.starts_with('@') || raw.starts_with("http://") || raw.starts_with("https://") {
            continue;
        }
        let w = raw.trim_matches(|c: char| matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '"' | '\'' | '(' | ')' | '[' | ']'));
        if w == "*" {
            // the one symbol the template reads: PopDEX
            p.exchange_conflict |= p.exchange.is_some_and(|e| e != Exchange::PopDex);
            set(&mut p.exchange, Exchange::PopDex, "exchange", w, &mut p.problems);
            continue;
        }
        if w.is_empty() || !w.chars().any(|c| c.is_alphanumeric()) {
            continue; // punctuation, emoji
        }
        if w.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) {
            p.problems.push(format!("an unreadable word (\"{w}\")"));
            continue;
        }
        let word = w.strip_prefix('$').filter(|r| r.starts_with(|c: char| c.is_ascii_alphabetic())).unwrap_or(w);
        if let Some(a) = match word {
            "long" => Some(Action::Long),
            "short" => Some(Action::Short),
            "close" => Some(Action::Close),
            _ => None,
        } {
            set(&mut p.action, a, "action", word, &mut p.problems);
        } else if let Some(e) = Exchange::from_word(word) {
            p.exchange_conflict |= p.exchange.is_some_and(|old| old != e);
            set(&mut p.exchange, e, "exchange", word, &mut p.problems);
        } else if let Some(m) = Market::from_word(word) {
            set(&mut p.market, m, "market", word, &mut p.problems);
        } else if let Some(l) = leverage(word) {
            set(&mut p.leverage, l, "leverage", word, &mut p.problems);
        } else if FILLER.contains(&word) {
        } else {
            match amount(w) {
                Ok(Some(usd)) => set(&mut p.usd, usd, "size", w, &mut p.problems),
                Err(()) => p.problems.push(format!("an unreadable amount (\"{w}\")")),
                // other words are skipped: the resolver decides whether what is left is enough
                Ok(None) => {}
            }
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spec_examples() {
        let p = parse("@pinbot open long 10x btc 10$");
        assert_eq!((p.action, p.market.clone(), p.leverage, p.usd, p.exchange), (Some(Action::Long), Some(Market::new("BTC")), Some(10), Some(10.0), None));
        assert!(p.complete());
        let p = parse("@pinbot short eth 50 PD");
        assert_eq!(
            (p.action, p.market.clone(), p.usd, p.exchange, p.leverage),
            (Some(Action::Short), Some(Market::new("ETH")), Some(50.0), Some(Exchange::PopDex), None)
        );
        assert!(p.complete());
        assert!(p.complete());
    }

    #[test]
    fn any_order_any_case_and_amount_forms() {
        for t in ["BTC 10$ LONG 10X", "10x $10 long Bitcoin", "long btc x10 10usd", "Long $BTC 10 10x popdex"] {
            let p = parse(t);
            assert_eq!((p.action, p.market, p.usd, p.leverage), (Some(Action::Long), Some(Market::new("BTC")), Some(10.0), Some(10)), "{t}");
        }
        assert_eq!(parse("long eth 1.5k").usd, Some(1_500.0));
        assert_eq!(parse("long eth 1,500").usd, Some(1_500.0));
        assert_eq!(parse("long eth 12.345").usd, Some(12.35));
        for t in ["short eth 50 p", "short eth 50 P", "short eth 50 *", "* short eth 50", "short eth 50 popdex", "short eth 50 pd"] {
            let p = parse(t);
            assert_eq!((p.exchange, p.action, p.usd), (Some(Exchange::PopDex), Some(Action::Short), Some(50.0)), "{t}");
            assert!(p.complete(), "{t}");
        }
        assert_eq!(parse("short eth 50").exchange, None, "none named: the default venue");
            let p = parse(t);
            assert!(p.exchange_conflict && !p.is_trade(), "two exchanges: no reply at all: {t}");
        }
        assert!(!parse("long btc 10 p pd *").exchange_conflict, "PopDEX named three ways is one exchange");
        assert!(parse("long btc").missing_size() && parse("short eth p").missing_size(), "an open with no size");
        assert!(!parse("close btc").missing_size() && !parse("long btc 20$").missing_size() && !parse("btc").missing_size());
    }

    #[test]
    fn conflicts_and_gaps_are_reported_not_guessed() {
        let p = parse("long btc eth 10$");
        assert!(!p.complete() && p.problems[0].contains("two markets"));
        assert!(parse("long btc 10 20").problems[0].contains("two sizes"));
        assert!(parse("long btc 50,5").problems[0].contains("unreadable amount"));
        assert!(parse("lоng btc 10").problems[0].contains("unreadable word"), "a Cyrillic o");
        let p = parse("btc 10$ 2x");
        assert!(p.action.is_none() && !p.complete(), "no action: for the resolver");
        assert!(!parse("long btc").complete(), "an open needs a size");
        assert!(parse("close eth").complete(), "a close needs none");
        assert_eq!(parse("long btc 10 10").problems, Vec::<String>::new(), "the same value twice is fine");
        assert!(parse("gm 🚀 https://t.co/x @someone").problems.is_empty());
    }

    #[test]
    fn only_trades_and_tries_at_one_count() {
        for t in ["@pinbot long btc 10$", "close eth", "long btc", "buy some btc 20$", "long btc eth 20$", "short 50"] {
            assert!(parse(t).is_trade(), "{t}");
        }
        for t in ["@pinbot gm", "thanks!", "btc to the moon", "long day", "what is 50x?", "@pinbot how do I start"] {
            assert!(!parse(t).is_trade(), "{t}");
        }
    }
}
