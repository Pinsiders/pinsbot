//! PINS market codes, as listed in `docs/market-codes.md`: CTC (Crypto Tag Code, one letter for a
//! well-known coin), TTC (TradFi Tag Code, mostly the first and last letter of a stock, index or
//! commodity symbol), long names people write, reserved letters, and names PopDEX does not list.
//!
//! Tickers PopDEX lists without a code come from its live catalog (`markets::Catalog`), so a new
//! market works by its full symbol the moment PopDEX lists it.
//!
//! In turbo (`l10b50`) every code counts. In the long form (`long btc 50$ 10x`) a code or ticker
//! that is also an everyday word or a single letter is *weak*: it names the market only when the
//! post names no stronger market word, so "long btc 50 near the top" stays a BTC trade while
//! "long p 50" is PEPE.

use crate::markets::{Catalog, Market};

/// Crypto Tag Codes: one letter, the first letter of a well-known coin's symbol.
pub const CTC: &[(&str, &str)] = &[
    ("b", "BTC"),
    ("e", "ETH"),
    ("s", "SOL"),
    ("x", "XRP"),
    ("t", "TRUMP"),
    ("n", "NEAR"),
    ("g", "GRAM"),
    ("h", "HYPE"),
    ("u", "UNI"),
    ("d", "DOGE"),
    ("p", "KPEPE"),
    ("m", "XMR"),
    ("z", "ZEC"),
    ("a", "AAVE"),
    ("l", "LINK"),
    ("w", "WLFI"),
];

/// TradFi Tag Codes: stocks, indices and commodities.
pub const TTC: &[(&str, &str)] = &[
    // indices
    ("sy", "US500"),
    ("qq", "TECH100"),
    ("ej", "JP225"),
    ("kr", "KR200"),
    // commodities
    ("gd", "XAU"),
    ("sr", "XAG"),
    ("cl", "CL"),
    ("bl", "BZ"),
    // stocks, ETFs and pre-IPO
    ("na", "NVDA"),
    ("ta", "TSLA"),
    ("al", "AAPL"),
    ("mt", "MSFT"),
    ("gl", "GOOGL"),
    ("an", "AMZN"),
    ("ma", "META"),
    ("sl", "SOXL"),
    ("skhx", "SKHYNIX"),
    ("sk", "SNDK"),
    ("mu", "MU"),
    ("ic", "INTC"),
    ("ad", "AMD"),
    ("ao", "AVGO"),
    ("ol", "ORCL"),
    ("crcl", "CRCL"),
    ("mr", "MSTR"),
    ("cn", "COIN"),
    ("hd", "HOOD"),
    ("nx", "NFLX"),
    ("ge", "GME"),
    ("va", "V"),
    ("sx", "SPCX"),
    ("at", "ANT"),
    ("cs", "CBRS"),
    ("nb", "NBIS"),
    ("qm", "QCOM"),
    ("ly", "LLY"),
    ("sg", "SAMSUNG"),
    ("xm", "XOM"),
    ("wt", "WMT"),
    ("jm", "JPM"),
    ("pe", "PFE"),
    ("uh", "UNH"),
    ("si", "SMCI"),
];

/// Letters kept for crypto PopDEX does not list. They name nothing: in turbo the post is not a
/// trade, and in the long form the letter is skipped (`k` is more often "ok").
pub const RESERVED: &[(&str, &str)] = &[("k", "KAS"), ("c", "CC"), ("i", "SHIB or ICP"), ("q", "QNT"), ("o", "OKB"), ("j", "JST")];

/// Long names people write for a market.
pub const ALIASES: &[(&str, &str)] = &[
    ("bitcoin", "BTC"),
    ("xbt", "BTC"),
    ("ether", "ETH"),
    ("ethereum", "ETH"),
    ("solana", "SOL"),
    ("ripple", "XRP"),
    ("tron", "TRX"),
    ("dogecoin", "DOGE"),
    ("pepe", "KPEPE"),
    ("monero", "XMR"),
    ("zcash", "ZEC"),
    ("chainlink", "LINK"),
    ("uniswap", "UNI"),
    ("cardano", "ADA"),
    ("avalanche", "AVAX"),
    ("litecoin", "LTC"),
    ("stellar", "XLM"),
    ("arbitrum", "ARB"),
    ("optimism", "OP"),
    ("aptos", "APT"),
    ("bittensor", "TAO"),
    ("worldcoin", "WLD"),
    ("dogwifhat", "WIF"),
    ("ethena", "ENA"),
    ("starknet", "STRK"),
    ("layerzero", "ZRO"),
    ("polygon", "POL"),
    ("spx", "US500"),
    ("spy", "US500"),
    ("sp500", "US500"),
    ("s&p", "US500"),
    ("s&p500", "US500"),
    ("us100", "TECH100"),
    ("ndx", "TECH100"),
    ("nasdaq", "TECH100"),
    ("nas100", "TECH100"),
    ("nasdaq100", "TECH100"),
    ("nikkei", "JP225"),
    ("nikkei225", "JP225"),
    ("kospi", "KR200"),
    ("kospi200", "KR200"),
    ("gold", "XAU"),
    ("silver", "XAG"),
    ("oil", "CL"),
    ("wti", "CL"),
    ("crude", "CL"),
    ("brent", "BZ"),
    ("spacex", "SPCX"),
    ("nvidia", "NVDA"),
    ("tesla", "TSLA"),
    ("apple", "AAPL"),
    ("microsoft", "MSFT"),
    ("google", "GOOGL"),
    ("alphabet", "GOOGL"),
    ("amazon", "AMZN"),
    ("facebook", "META"),
    ("netflix", "NFLX"),
    ("intel", "INTC"),
    ("broadcom", "AVGO"),
    ("oracle", "ORCL"),
    ("microstrategy", "MSTR"),
    ("coinbase", "COIN"),
    ("robinhood", "HOOD"),
    ("gamestop", "GME"),
    ("visa", "V"),
    ("sandisk", "SNDK"),
    ("micron", "MU"),
    ("hynix", "SKHYNIX"),
    ("qualcomm", "QCOM"),
    ("lilly", "LLY"),
    ("exxon", "XOM"),
    ("walmart", "WMT"),
    ("jpmorgan", "JPM"),
    ("pfizer", "PFE"),
    ("unitedhealth", "UNH"),
    ("moderna", "MRNA"),
    ("nebius", "NBIS"),
    ("cerebras", "CBRS"),
    ("supermicro", "SMCI"),
];

/// Names of markets PopDEX does not list. A post naming one is answered "X is not traded on
/// PopDEX" instead of being skipped.
pub const NOT_LISTED: &[&str] = &["kas", "shib", "icp", "qnt", "okb", "jst", "openai", "tsm", "pltr", "iren", "baba", "copper", "natgas", "platinum"];

/// Tickers and long names that are also everyday words: weak in the long form.
const WORDLIKE: &[&str] = &[
    "near", "link", "hype", "gram", "coin", "hood", "meta", "lit", "pump", "mon", "ant", "pol", "trump", "uni", "dram", "tao", "wif", "gold", "silver", "oil",
    "crude", "apple", "oracle", "intel", "visa", "spy",
];

/// Which TTC group a market is in, for the site's tables.
pub fn ttc_group(ticker: &str) -> &'static str {
    match ticker {
        "US500" | "TECH100" | "JP225" | "KR200" => "Indices",
        "XAU" | "XAG" | "CL" | "BZ" => "Commodities",
        _ => "Stocks, ETFs and pre-IPO",
    }
}

/// The CTC and TTC tables as the site shows them: `{"ctc": [[code, ticker]], "ttc": [[code,
/// ticker, group]], "reserved": [[letter, kept for]]}`.
pub fn site_tables() -> serde_json::Value {
    serde_json::json!({
        // PopDEX writes PEPE's market kPEPE (a thousand PEPE); the canonical ticker is uppercase
        "ctc": CTC.iter().map(|(c, t)| [*c, if *t == "KPEPE" { "kPEPE" } else { *t }]).collect::<Vec<_>>(),
        "ttc": TTC.iter().map(|(c, t)| [*c, *t, ttc_group(t)]).collect::<Vec<_>>(),
        "reserved": RESERVED.iter().map(|(c, t)| [*c, *t]).collect::<Vec<_>>(),
    })
}

fn table(t: &[(&str, &'static str)], w: &str) -> Option<&'static str> {
    t.iter().find(|(k, _)| *k == w).map(|(_, v)| *v)
}

/// The market a code slot names in turbo: a CTC, a TTC, a long name or a full symbol PopDEX
/// lists (or a name it does not list, so the reply can say so). Reserved letters and unknown
/// words name nothing.
pub fn turbo_market(code: &str, cat: &dyn Catalog) -> Option<Market> {
    if let Some(t) = table(CTC, code).or_else(|| table(TTC, code)).or_else(|| table(ALIASES, code)) {
        return Some(Market::new(t));
    }
    if table(RESERVED, code).is_some() {
        return None;
    }
    let up = code.to_ascii_uppercase();
    (cat.lists(&up) || NOT_LISTED.contains(&code)).then(|| Market::new(&up))
}

/// The market a long-form word names, and whether it is strong (see the module docs). `a`,
/// `an` and `at` are English words there, not codes; reserved letters name nothing. A cashtag
/// (`$near`) is always strong.
pub fn word_market(w: &str, cashtag: bool, cat: &dyn Catalog) -> Option<(Market, bool)> {
    if matches!(w, "a" | "an" | "at") || table(RESERVED, w).is_some() {
        return None;
    }
    let weak_shape = w.len() <= 2 || WORDLIKE.contains(&w);
    if let Some(t) = table(CTC, w).or_else(|| table(TTC, w)) {
        return Some((Market::new(t), cashtag || w.len() > 2));
    }
    if let Some(t) = table(ALIASES, w) {
        return Some((Market::new(t), cashtag || !weak_shape));
    }
    let up = w.to_ascii_uppercase();
    if cat.lists(&up) {
        return Some((Market::new(&up), cashtag || !weak_shape));
    }
    NOT_LISTED.contains(&w).then(|| (Market::new(&up), true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markets::tests::Listed;

    #[test]
    fn no_code_names_two_markets() {
        let mut seen = std::collections::HashMap::new();
        for (k, v) in CTC.iter().chain(TTC).chain(ALIASES) {
            assert_eq!(*seen.entry(*k).or_insert(*v), *v, "{k} names two markets");
        }
        for (k, _) in RESERVED {
            assert!(!seen.contains_key(k), "{k} is reserved and a code");
        }
        assert!(CTC.iter().all(|(k, _)| k.len() == 1) && TTC.iter().all(|(k, _)| k.len() >= 2 && k.bytes().all(|b| b.is_ascii_lowercase())));
    }

    #[test]
    fn the_site_gets_the_parser_tables() {
        let t = site_tables();
        assert_eq!((t["ctc"].as_array().unwrap().len(), t["ttc"].as_array().unwrap().len()), (CTC.len(), TTC.len()));
        assert_eq!(t["ctc"][0], serde_json::json!(["b", "BTC"]));
        assert_eq!(t["ttc"][0], serde_json::json!(["sy", "US500", "Indices"]));
        assert_eq!(TTC.iter().filter(|(_, m)| ttc_group(m) == "Indices").count(), 4);
        assert_eq!(TTC.iter().filter(|(_, m)| ttc_group(m) == "Commodities").count(), 4);
    }

    #[test]
    fn turbo_takes_every_code_and_full_symbols() {
        let cat = Listed(&["BTC", "SUI", "KPEPE", "TECH100", "AMZN"]);
        assert_eq!(turbo_market("b", &cat), Some(Market::new("BTC")));
        assert_eq!(turbo_market("btc", &cat), Some(Market::new("BTC")));
        assert_eq!(turbo_market("sui", &cat), Some(Market::new("SUI")), "a listed symbol with no code");
        assert_eq!(turbo_market("an", &cat), Some(Market::new("AMZN")), "a, an and at are codes in turbo");
        assert_eq!(turbo_market("p", &cat), Some(Market::new("KPEPE")));
        assert_eq!(turbo_market("kpepe", &cat), Some(Market::new("KPEPE")));
        assert_eq!(turbo_market("k", &cat), None, "reserved");
        assert_eq!(turbo_market("zzz", &cat), None, "unknown");
        assert_eq!(turbo_market("pltr", &cat), Some(Market::new("PLTR")), "not listed, so the reply can say so");
    }

    #[test]
    fn long_form_words_are_strong_or_weak() {
        let cat = Listed(&["BTC", "NEAR", "PUMP", "US500"]);
        assert_eq!(word_market("btc", false, &cat), Some((Market::new("BTC"), true)));
        assert_eq!(word_market("bitcoin", false, &cat), Some((Market::new("BTC"), true)));
        assert_eq!(word_market("us500", false, &cat), Some((Market::new("US500"), true)));
        assert_eq!(word_market("near", false, &cat), Some((Market::new("NEAR"), false)));
        assert_eq!(word_market("near", true, &cat), Some((Market::new("NEAR"), true)), "$near is a cashtag");
        assert_eq!(word_market("pump", false, &cat), Some((Market::new("PUMP"), false)));
        assert_eq!(word_market("p", false, &cat), Some((Market::new("KPEPE"), false)));
        assert_eq!(word_market("na", false, &cat), Some((Market::new("NVDA"), false)));
        assert_eq!(word_market("skhx", false, &cat), Some((Market::new("SKHYNIX"), true)));
        assert_eq!(word_market("an", false, &cat), None);
        assert_eq!(word_market("k", false, &cat), None);
        assert_eq!(word_market("moon", false, &cat), None);
    }
}
