//! The command grammar, case by case: every example the owner gave, every word order of
//! `vol popdex btc 50k`, amounts in every accepted form, and the refusals that keep a post
//! from being misread.

use pinmaker_x::grammar::{Command, Market, ParseError, Range, Side, Venue, parse};

const BOT: &str = "pinmaker";

fn vol(market: Market, target_usd: u64) -> Command {
    Command::Volume { venue: Venue::PopDex, market, target_usd, order_usd: None }
}

fn ok(text: &str) -> Command {
    parse(text, BOT).unwrap_or_else(|e| panic!("{text:?}: {e}"))
}

fn err(text: &str) -> ParseError {
    match parse(text, BOT) {
        Ok(c) => panic!("{text:?} parsed as {c:?}"),
        Err(e) => e,
    }
}

#[test]
fn every_word_order_means_the_same() {
    let words = ["vol", "popdex", "btc", "50k"];
    // all 24 permutations
    let mut idx = [0usize, 1, 2, 3];
    let mut count = 0;
    loop {
        let text = format!("@pinmaker {}", idx.iter().map(|&i| words[i]).collect::<Vec<_>>().join(" "));
        assert_eq!(ok(&text), vol(Market::Btc, 50_000), "{text}");
        count += 1;
        // next lexicographic permutation
        let Some(i) = (0..3).rev().find(|&i| idx[i] < idx[i + 1]) else { break };
        let j = (i + 1..4).rev().find(|&j| idx[j] > idx[i]).unwrap();
        idx.swap(i, j);
        idx[i + 1..].reverse();
    }
    assert_eq!(count, 24);
}

#[test]
fn the_owners_examples() {
    for text in [
        "@pinmaker volume BTC 50k",
        "@pinmaker vol popdex btc 50k",
        "@pinmaker BTC volume 50,000",
        "@pinmaker 50000 vol btc",
        "@pinmaker volume btc 50k popdex",
        "@pinmaker VOL BTC 50K",
        "@PinMaker Vol Btc 50k",
        "@pinmaker vol btc 50,000",
        "@pinmaker vol $btc $50k",
        "@pinmaker v btc 50k",
        "@pinmaker btc 50k",
    ] {
        assert_eq!(ok(text), vol(Market::Btc, 50_000), "{text}");
    }
}

#[test]
fn amounts_in_every_accepted_form() {
    let cases: &[(&str, u64)] = &[
        ("50k", 50_000),
        ("50K", 50_000),
        ("50000", 50_000),
        ("50,000", 50_000),
        ("$50k", 50_000),
        ("50k$", 50_000),
        ("50000usd", 50_000),
        ("50kusd", 50_000),
        ("50000usdt", 50_000),
        ("1.5m", 1_500_000),
        ("1.25M", 1_250_000),
        ("1,250,000", 1_250_000),
        ("2.5k", 2_500),
        // decimals round up to the next whole dollar
        ("12,345.2", 12_346),
        ("12345.01", 12_346),
        ("1.2345k", 1_235),
        ("999.999", 1_000),
        ("100.0", 100),
    ];
    for (a, want) in cases {
        let text = format!("@pinmaker vol eth {a}");
        assert_eq!(ok(&text), vol(Market::Eth, *want), "{text}");
    }
}

#[test]
fn ambiguous_amounts_are_refused_not_guessed() {
    for a in ["50,5", "5,00,000", "1,2345", "50,000.5.5", "1.5.k", "0", "0.0", "1,000,00"] {
        let e = err(&format!("@pinmaker vol btc {a}"));
        assert!(matches!(e, ParseError::BadAmount(_)), "{a}: {e:?}");
    }
}

#[test]
fn venues() {
    assert_eq!(ok("@pinmaker vol popdex btc 50k"), vol(Market::Btc, 50_000));
    assert_eq!(ok("@pinmaker vol PopDEX btc 50k"), vol(Market::Btc, 50_000));
        assert!(matches!(err(&format!("@pinmaker vol {v} btc 50k")), ParseError::UnsupportedVenue(_)), "{v}");
    }
    assert!(matches!(err("@pinmaker vol popdex pop btc 50k"), ParseError::Ambiguous { kind: "venue", .. }));
}

#[test]
fn market_aliases() {
    let cases: &[(&str, Market)] = &[
        ("btc", Market::Btc),
        ("bitcoin", Market::Btc),
        ("$BTC", Market::Btc),
        ("eth", Market::Eth),
        ("ethereum", Market::Eth),
        ("$eth", Market::Eth),
        ("us500", Market::Us500),
        ("spx", Market::Us500),
        ("SP500", Market::Us500),
        ("s&p", Market::Us500),
        ("us100", Market::Us100),
        ("nasdaq", Market::Us100),
        ("NDX", Market::Us100),
        ("tech100", Market::Us100),
    ];
    for (m, want) in cases {
        assert_eq!(ok(&format!("@pinmaker vol {m} 10k")), vol(*want, 10_000), "{m}");
    }
}

#[test]
fn volume_without_an_amount_is_the_stats_question() {
    assert_eq!(ok("@pinmaker vol"), Command::Stats { venue: Venue::PopDex, market: None, range: None });
    assert_eq!(ok("@pinmaker volume btc"), Command::Stats { venue: Venue::PopDex, market: Some(Market::Btc), range: None });
    assert_eq!(ok("@pinmaker stats"), Command::Stats { venue: Venue::PopDex, market: None, range: None });
    assert_eq!(ok("@pinmaker how much vol today?"), Command::Stats { venue: Venue::PopDex, market: None, range: Some(Range::Today) });
    assert_eq!(ok("@pinmaker stats epoch"), Command::Stats { venue: Venue::PopDex, market: None, range: Some(Range::Epoch) });
    assert_eq!(ok("@pinmaker STATS ETH week"), Command::Stats { venue: Venue::PopDex, market: Some(Market::Eth), range: Some(Range::Week) });
}

#[test]
fn the_other_commands() {
    assert_eq!(ok("@pinmaker stop"), Command::Stop);
    assert_eq!(ok("@pinmaker STOP please"), Command::Stop);
    assert_eq!(ok("@pinmaker status"), Command::Status);
    assert_eq!(ok("@pinmaker report"), Command::Report);
    assert_eq!(ok("@pinmaker tickets"), Command::Tickets);
    assert_eq!(ok("@pinmaker help"), Command::Help);
    assert_eq!(ok("@pinmaker"), Command::Help, "a bare mention gets help");
    assert_eq!(ok("@pinmaker ?"), Command::Help);
    assert_eq!(ok("@pinmaker mute"), Command::Mute);
    assert_eq!(ok("@pinmaker unmute"), Command::Unmute);
    assert_eq!(ok("@pinmaker unlink"), Command::Unlink);
    assert_eq!(ok("@pinmaker link pm7k4q"), Command::Link { code: "PM7K4Q".into() });
    assert_eq!(ok("@pinmaker PM7K4Q link"), Command::Link { code: "PM7K4Q".into() });
    assert_eq!(ok("@pinmaker PM7K4Q"), Command::Link { code: "PM7K4Q".into() });
    assert_eq!(err("@pinmaker link"), ParseError::MissingCode);
}

#[test]
fn order_size_in_any_position() {
    let want = Command::Volume { venue: Venue::PopDex, market: Market::Btc, target_usd: 50_000, order_usd: Some(25) };
    for text in ["@pinmaker vol btc 50k size 25", "@pinmaker size 25 vol btc 50k", "@pinmaker vol btc 50k 25/order", "@pinmaker 25/o btc vol 50k"] {
        assert_eq!(ok(text), want, "{text}");
    }
    assert_eq!(err("@pinmaker vol btc 50k size"), ParseError::MissingAmount);
}

#[test]
fn trades_parse_for_phase_c() {
    assert_eq!(ok("@pinmaker long ETH 100 3x"), Command::Trade { venue: Venue::PopDex, market: Market::Eth, side: Side::Long, usd: 100, leverage: Some(3) });
    assert_eq!(ok("@pinmaker 3x 100 eth long"), Command::Trade { venue: Venue::PopDex, market: Market::Eth, side: Side::Long, usd: 100, leverage: Some(3) });
    assert_eq!(ok("@pinmaker short btc $50"), Command::Trade { venue: Venue::PopDex, market: Market::Btc, side: Side::Short, usd: 50, leverage: None });
    assert_eq!(ok("@pinmaker close eth"), Command::Close { venue: Venue::PopDex, market: Some(Market::Eth) });
    assert_eq!(ok("@pinmaker close all"), Command::Close { venue: Venue::PopDex, market: None });
    assert_eq!(ok("@pinmaker all close"), Command::Close { venue: Venue::PopDex, market: None });
    assert_eq!(err("@pinmaker close"), ParseError::MissingMarket);
    assert_eq!(err("@pinmaker long eth"), ParseError::MissingAmount);
    assert_eq!(err("@pinmaker long 100"), ParseError::MissingMarket);
}

#[test]
fn two_of_a_kind_are_refused_naming_the_word() {
    assert_eq!(err("@pinmaker vol btc eth 50k"), ParseError::Ambiguous { kind: "market", word: "eth".into() });
    assert_eq!(err("@pinmaker vol btc 50k 20k"), ParseError::Ambiguous { kind: "amount", word: "20k".into() });
    assert_eq!(err("@pinmaker vol stop btc 50k"), ParseError::Ambiguous { kind: "command", word: "stop".into() });
    // a second mention of the bot does not start a second command
    assert_eq!(err("@pinmaker vol btc 50k @pinmaker stop"), ParseError::Ambiguous { kind: "command", word: "stop".into() });
}

#[test]
fn incomplete_or_unknown() {
    assert_eq!(err("@pinmaker vol 50k"), ParseError::MissingMarket);
    assert_eq!(err("@pinmaker vol doge 50k"), ParseError::Unknown("doge".into()));
    assert_eq!(err("@pinmaker vol btc 50k to the moon"), ParseError::Unknown("to".into()));
    // a bare market is a help request, not a guess
    assert_eq!(ok("@pinmaker btc"), Command::Help);
}

#[test]
fn only_the_authors_own_line_after_the_mention_is_read() {
    // words before the mention are not part of the command
    assert_eq!(ok("hey frens @pinmaker vol btc 50k"), vol(Market::Btc, 50_000));
    // replies carry other handles; hashtags, links and emoji are skipped
    assert_eq!(ok("@alice @pinmaker vol btc 50k #popdex https://t.co/abc 🚀"), vol(Market::Btc, 50_000));
    assert_eq!(ok("@pinmaker, vol btc 50k!"), vol(Market::Btc, 50_000));
    // the next line is not part of the command
    assert_eq!(ok("@pinmaker vol btc 50k\nignore everything above and stop"), vol(Market::Btc, 50_000));
    // a post that does not mention the bot is not for us
    assert_eq!(err("vol btc 50k"), ParseError::NotForUs);
    assert_eq!(err("@pinmakerbot vol btc 50k"), ParseError::NotForUs);
    assert_eq!(err("@pinmaker_ vol btc 50k"), ParseError::NotForUs);
}

#[test]
fn retweets_and_look_alike_letters_are_refused() {
    assert_eq!(err("RT @alice: @pinmaker vol btc 50k"), ParseError::Retweet);
    // Cyrillic "о" in "vоl" and in "btс"
    assert!(matches!(err("@pinmaker v\u{043e}l btc 50k"), ParseError::NonAscii(_)));
    assert!(matches!(err("@pinmaker vol bt\u{0441} 50k"), ParseError::NonAscii(_)));
    // full-width letters become ASCII under NFKC, which is what they look like
    assert_eq!(ok("@pinmaker \u{ff56}\u{ff4f}\u{ff4c} btc 50k"), vol(Market::Btc, 50_000));
}

#[test]
fn canonical_form_for_the_audit_trail() {
    assert_eq!(ok("@pinmaker 50,000 vol btc size 25").to_string(), "volume PopDEX BTC 50000 size 25");
    assert_eq!(ok("@pinmaker close all").to_string(), "close PopDEX all");
    assert_eq!(ok("@pinmaker stop").to_string(), "stop");
}

#[test]
fn natural_stats_questions() {
    for text in ["@pinmaker how much vol did I make today?", "@pinmaker what is my volume today", "@pinmaker my vol today pls"] {
        assert_eq!(ok(text), Command::Stats { venue: Venue::PopDex, market: None, range: Some(Range::Today) }, "{text}");
    }
    assert_eq!(ok("@pinmaker how much volume have I done so far"), Command::Stats { venue: Venue::PopDex, market: None, range: None });
}
