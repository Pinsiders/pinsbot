//! The Report and Stats cards: deterministic SVG (snapshots under tests/snapshots, rewritten
//! with UPDATE_SNAPSHOTS=1), a PNG of the right size from the embedded fonts, and the
//! extremes (tiny and huge values, a profit, a long end reason) still fitting.

use std::path::PathBuf;

use pinmaker_x::cards::{HEIGHT, ReportCard, StatsCard, WIDTH, render_png, report_svg, stats_svg};

const AT: i64 = 1_796_000_000_000; // a fixed time, so snapshots are stable

fn report() -> ReportCard {
    ReportCard {
        handle: "alice".into(),
        market: "BTC".into(),
        paper: true,
        volume_usd: 50_214.3,
        fills: 2_014,
        maker_share: 0.62,
        fees_usd: 5.02,
        cashback_usd: 0.0,
        total_cost_usd: 9.8,
        cost_per_million_usd: Some(195.2),
        tickets: 1.67,
        duration_ms: 7 * 3_600_000 + 12 * 60_000,
        ended: "target reached".into(),
        finished_ms: AT,
    }
}

fn stats() -> StatsCard {
    StatsCard {
        handle: "alice".into(),
        paper: false,
        market: None,
        today_usd: 12_480.0,
        week_usd: 40_120.0,
        epoch_usd: 86_200.0,
        all_usd: 240_000.0,
        fees_usd: 24.0,
        cashback_usd: 5.76,
        cost_per_million_usd: Some(201.0),
        fills: 9_612,
        tickets: 2.0,
        per_ticket_usd: 30_000.0,
        vip_level: Some(0),
        generated_ms: AT,
    }
}

fn snapshot(name: &str, svg: &str) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots");
    let path = dir.join(format!("{name}.svg"));
    if std::env::var("UPDATE_SNAPSHOTS").is_ok() || !path.exists() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, svg).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap();
    assert_eq!(svg, want, "{name} changed; review it and rerun with UPDATE_SNAPSHOTS=1");
    // the rendered PNG goes next to the build output for a look
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/cards");
    std::fs::create_dir_all(&out).unwrap();
    let png = render_png(svg).unwrap();
    std::fs::write(out.join(format!("{name}.png")), &png).unwrap();
    // PNG header with the card's size
    assert_eq!(&png[1..4], b"PNG");
    assert_eq!(u32::from_be_bytes(png[16..20].try_into().unwrap()), WIDTH);
    assert_eq!(u32::from_be_bytes(png[20..24].try_into().unwrap()), HEIGHT);
}

#[test]
fn report_card() {
    snapshot("report", &report_svg(&report()));
}

#[test]
fn report_card_extremes() {
    let huge = ReportCard {
        volume_usd: 9_999_999.0,
        fills: 9_999_999,
        fees_usd: 99_999.0,
        total_cost_usd: 99_999.0,
        cost_per_million_usd: Some(9_999.0),
        market: "US100".into(),
        paper: false,
        ended: "daily loss limit reached".into(),
        ..report()
    };
    snapshot("report-huge", &report_svg(&huge));
    let profit = ReportCard {
        total_cost_usd: -1.23,
        volume_usd: 412.0,
        fills: 9,
        cost_per_million_usd: None,
        ended: "you stopped it".into(),
        duration_ms: 90_000,
        ..report()
    };
    let svg = report_svg(&profit);
    assert!(svg.contains(">Result<") || svg.contains(">RESULT<"));
    assert!(svg.contains("+$1.23"));
    snapshot("report-profit", &svg);
}

#[test]
fn stats_card() {
    snapshot("stats", &stats_svg(&stats()));
    let paper = StatsCard { paper: true, market: Some("ETH".into()), tickets: 0.43, vip_level: None, cost_per_million_usd: None, ..stats() };
    let svg = stats_svg(&paper);
    assert!(svg.contains("ESTIMATED") && svg.contains("Paper sessions"));
    snapshot("stats-paper", &svg);
}

#[test]
fn cards_escape_text_and_hold_no_address() {
    let odd = ReportCard { handle: "a<b>&c".into(), ..report() };
    let svg = report_svg(&odd);
    assert!(svg.contains("@a&lt;b&gt;&amp;c"));
    assert!(!svg.contains("0x"), "no wallet address on a card");
    render_png(&svg).unwrap();
}
