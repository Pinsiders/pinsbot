//! The command grammar: two forms, both read deterministically.
//!
//! - **Turbo**, one token in a fixed order (the whole post apart from mentions and links):
//!   open `<l|s><leverage><code><amount>` (`l10b50`, `lb50`), close `c<code>` (`cb`). The
//!   action letter always comes first, so every token has exactly one reading. The code is a
//!   CTC, a TTC, a long name or a full symbol (`codes.rs`).
//! - **Long form**, words in any order and any case: `long btc 50$ 10x`, `10x short eth 25`,
//!   `close tsla`. Codes and symbols both work; `a`, `an` and `at` are English words here.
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
    pub leverage: Option<u32>,
    /// Conflicts and unreadable values, in the words a reply can quote.
    pub problems: Vec<String>,
    /// Two different exchanges named: the post is left unanswered.
    pub exchange_conflict: bool,
    /// Read as a turbo token.
    pub turbo: bool,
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

    /// A long or short with no size: nothing can be executed, and it is left unanswered
    /// (the size is never guessed).
    pub fn missing_size(&self) -> bool {
        matches!(self.action, Some(Action::Long | Action::Short)) && self.usd.is_none()
    }

    /// A trade, or a try at one: a complete command, or at least two of action, market and
    /// size (one may be missing, misspelled or in conflict). Only these get a reply; every
    /// other mention is left unanswered and is never read again or sent to the model. A post
    /// naming two exchanges is never one: it is left unanswered, like chatter.
    pub fn is_trade(&self) -> bool {
        !self.exchange_conflict
            && (self.complete() || [self.action.is_some(), self.market.is_some(), self.usd.is_some()].into_iter().filter(|b| *b).count() >= 2)
    }
}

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

/// A turbo token, or None when the word is not one. Read strictly by position: the action
/// letter, the leverage digits, the code letters, the amount.
fn turbo(w: &str, cat: &dyn Catalog) -> Option<Parsed> {
    if !w.is_ascii() || w.len() < 2 {
        return None;
    }
    let (first, rest) = w.split_at(1);
    match first {
        "c" => {
            if !rest.bytes().all(|b| b.is_ascii_lowercase()) {
                return None;
            }
            let market = codes::turbo_market(rest, cat)?;
            Some(Parsed { action: Some(Action::Close), market: Some(market), turbo: true, ..Parsed::default() })
        }
        "l" | "s" => {
            let lev_end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            let (lev, rest) = rest.split_at(lev_end);
            let code_end = rest.find(|c: char| !c.is_ascii_lowercase()).unwrap_or(rest.len());
            let (code, amt) = rest.split_at(code_end);
            if code.is_empty() || amt.is_empty() {
                return None;
            }
            let leverage = if lev.is_empty() {
                None
            } else {
                let l: u32 = lev.parse().ok().filter(|l| *l > 0 && lev.len() <= 3)?;
                Some(l)
            };
            let usd = amount(amt).ok().flatten()?;
            let market = codes::turbo_market(code, cat)?;
            let action = if first == "l" { Action::Long } else { Action::Short };
            Some(Parsed { action: Some(action), market: Some(market), usd: Some(usd), leverage, turbo: true, ..Parsed::default() })
        }
        _ => None,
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
    if let [only] = words.as_slice()
        && let Some(p) = turbo(only, cat)
    {
        return p;
    }
    let mut p = Parsed::default();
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
        if !w.chars().any(|c| c.is_alphanumeric()) {
            continue; // punctuation, emoji
        }
        if w.chars().any(|c| c.is_alphabetic() && !c.is_ascii()) {
            p.problems.push(format!("an unreadable word (\"{w}\")"));
            continue;
        }
        let cashtag = w.starts_with('$') && w[1..].starts_with(|c: char| c.is_ascii_alphabetic());
        let word = if cashtag { &w[1..] } else { w };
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
        } else if FILLER.contains(&word) {
        } else if let Some((m, is_strong)) = codes::word_market(word, cashtag, cat) {
            let list = if is_strong { &mut strong } else { &mut weak };
            if !list.iter().any(|(old, _)| *old == m) {
                list.push((m, word));
            }
        } else if let Some(l) = leverage(word) {
            set(&mut p.leverage, l, "leverage", word, &mut p.problems);
        } else {
            match amount(w) {
                Ok(Some(usd)) => set(&mut p.usd, usd, "size", w, &mut p.problems),
                Err(()) => p.problems.push(format!("an unreadable amount (\"{w}\")")),
                // other words are skipped: the resolver decides whether what is left is enough
                Ok(None) => {}
            }
        }
    }
    let named = if strong.is_empty() { weak } else { strong };
    match named.as_slice() {
        [] => {}
        [(m, _)] => p.market = Some(m.clone()),
        [_, (_, second), ..] => p.problems.push(format!("two markets (\"{second}\")")),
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
    fn what_is_not_a_turbo_token() {
        for t in ["lk50", "lzzz50", "lb", "c", "l0b50", "l1000b50", "cb50", "lb50 lfg", "long", "close", "short"] {
            assert!(!p(t).turbo, "{t}");
        }
        assert!(!p("lk50").is_trade(), "reserved letters name nothing");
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
        assert!(p("long btc").missing_size() && p("short eth pd").missing_size(), "an open with no size");
        assert!(!p("close btc").missing_size() && !p("long btc 20$").missing_size() && !p("btc").missing_size());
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
        assert!(!p("long btc").complete(), "an open needs a size");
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
