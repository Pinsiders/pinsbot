//! What the bot says. Short English text for every reply; the Report and Stats replies also
//! carry an image card (cards.rs) and use their line as its alt text. Every line fits in a
//! post (280 characters), never holds a wallet address, and never a link (a post with a link
//! costs 20 times more on X's API; the site's address is in the bot's bio).

use crate::cards::group;
use crate::grammar::{Market, ParseError};

pub const MAX_LEN: usize = 280;

fn usd(v: f64) -> String {
    // rounded first, so -0.004 reads $0.00, never -$0.00
    let neg = v <= -0.005;
    let r = v.abs();
    let s = if r >= 100.0 { group(r.round() as u64) } else { format!("{r:.2}") };
    format!("{}${s}", if neg { "-" } else { "" })
}

pub fn usd_whole(v: f64) -> String {
    format!("${}", group(v.max(0.0).round() as u64))
}

fn hours(h: f64) -> String {
    if h < 1.0 {
        format!("{} min", (h * 60.0).ceil().max(1.0) as u64)
    } else if h < 48.0 {
        format!("{h:.0} h")
    } else {
        format!("{:.1} days", h / 24.0)
    }
}

pub fn help() -> String {
    "Post: vol btc 50k to make $50k of volume on BTC (any order works). Also: status, stop, stats, report, tickets, mute, unlink, and if you turn trades on: long eth 100, short btc 50 3x, close all. Link your wallet first on the Pinmaker site, link in bio.".into()
}

pub fn not_linked() -> String {
    "Link your wallet first: open the Pinmaker site (link in bio), choose Link X, and post the code it gives you. Nothing on X is shared with Pinmaker.".into()
}

pub fn linked() -> String {
    "Linked. Your posts now control the wallet you linked on the Pinmaker site, within the limits you set there. Try: vol btc 50k".into()
}

pub fn link_failed() -> String {
    "That link code is unknown, used or expired. Make a new one on the Pinmaker site (link in bio); codes last 15 minutes.".into()
}

pub fn unlinked() -> String {
    "Unlinked. Any running session is stopping, and I will not act on your posts until you link again.".into()
}

pub fn muted() -> String {
    "Muted: I will not reply to your posts. Post unmute to hear from me again.".into()
}

pub fn unmuted() -> String {
    "Unmuted. Post help to see the commands.".into()
}

#[derive(Debug, Clone, Copy)]
pub struct Started {
    pub market: Market,
    pub target_usd: u64,
    pub paper: bool,
    /// Estimated hours to reach the target at the measured fill rate, when known.
    pub est_hours: Option<f64>,
    /// Estimated full cost range (fees after cashback plus execution), USD.
    pub est_cost: Option<(f64, f64)>,
    pub loss_limit_usd: f64,
}

pub fn started(s: &Started) -> String {
    let mode = if s.paper { " (paper)" } else { "" };
    let mut out = format!("Started: {} volume to {}{mode}.", s.market.name(), usd_whole(s.target_usd as f64));
    if let Some(h) = s.est_hours {
        out.push_str(&format!(" About {} at today's fill rate", hours(h)));
        if let Some((lo, hi)) = s.est_cost {
            out.push_str(&format!("; estimated cost {} to {} with fees", usd(lo), usd(hi)));
        }
        out.push('.');
    }
    out.push_str(&format!(" It stops itself at the target; loss limit {}. Post stop to end it.", usd(s.loss_limit_usd)));
    out
}

pub fn already_running() -> String {
    "A session is already running. Post status to see it, or stop to end it.".into()
}

pub fn no_session() -> String {
    "No session is running. Start one with: vol btc 50k".into()
}

pub fn status(market: &str, volume_usd: f64, target_usd: Option<f64>, fees_usd: f64, cost_per_million: Option<f64>, running: &str) -> String {
    let progress = match target_usd {
        Some(t) if t > 0.0 => format!("{} of {} ({:.0}%)", usd_whole(volume_usd), usd_whole(t), (volume_usd / t * 100.0).min(100.0)),
        _ => usd_whole(volume_usd),
    };
    let cost = cost_per_million.map_or("still measuring".to_string(), |c| format!("{} per $1M", usd_whole(c)));
    format!("{market}: {progress}. Fees {}, cost {cost}. Running {running}. Post stop to end it.", usd(fees_usd))
}

pub fn stopping() -> String {
    "Stopping: cancelling every order and closing what is open. Post report in a minute for the full result.".into()
}

pub fn tickets(tickets: Option<f64>, paper: bool, pool_usd: Option<f64>, draw: Option<&str>, per_ticket_usd: f64) -> String {
    let mine = match (tickets, paper) {
        (Some(t), false) => format!("Your Pop Tickets this epoch: {t:.0}"),
        (Some(t), true) => format!("Your paper volume would earn about {t:.1} Pop Tickets this epoch"),
        (None, _) => "No Pop Tickets yet this epoch".to_string(),
    };
    let mut out = format!("{mine} (one per {}).", usd_whole(per_ticket_usd));
    if let Some(p) = pool_usd {
        out.push_str(&format!(" Prize pool {}", usd_whole(p)));
        if let Some(d) = draw {
            out.push_str(&format!(", draw {d}"));
        }
        out.push('.');
    }
    out
}

/// The line under the Stats card (also its alt text).
pub fn stats_line(epoch_usd: f64, all_usd: f64, cost_per_million: Option<f64>) -> String {
    let cost = cost_per_million.map_or(String::new(), |c| format!(" Cost {} per $1M.", usd_whole(c)));
    format!("Your volume: {} this epoch, {} all time.{cost}", usd_whole(epoch_usd), usd_whole(all_usd))
}

/// The line under the Report card (also its alt text).
pub fn report_line(market: &str, volume_usd: f64, total_cost_usd: f64, cost_per_million: Option<f64>, ended: &str) -> String {
    let per = cost_per_million.map_or(String::new(), |c| format!(" ({} per $1M)", usd_whole(c)));
    format!("Session report: {market} {} volume, total cost {}{per}. Ended: {ended}.", usd_whole(volume_usd), usd(total_cost_usd))
}

pub fn no_report() -> String {
    "No finished session yet. Start one with: vol btc 50k".into()
}

pub fn parse_failed(e: &ParseError) -> String {
    format!("I could not read that: {e}. Try: vol btc 50k, stats, status or stop.")
}

pub fn over_cap(what: &str, cap_usd: f64) -> String {
    format!("That is above your limit of {} {what}, set on the Pinmaker site. Raise it there, or ask for less.", usd_whole(cap_usd))
}

pub fn below_min(min_usd: f64) -> String {
    format!("The smallest volume target is {}.", usd_whole(min_usd))
}

pub fn live_locked() -> String {
    "Your settings ask for live sessions, which are not open yet. Switch to paper on the Pinmaker site to try it now.".into()
}

/// Base quantity with no trailing zeros (0.0016, 0.032, 2).
fn qty(q: f64) -> String {
    let s = format!("{:.6}", q.abs());
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn trades_off() -> String {
    "Trades by post are off for your account. Turn them on in your settings on the Pinmaker site, where you also set the largest trade.".into()
}

pub fn leverage_cap(max: u8) -> String {
    format!("Your leverage limit is {max}x, set on the Pinmaker site. Ask for {max}x or less, or raise it there.")
}

#[derive(Debug, Clone, Copy)]
pub struct TradeSent {
    pub market: Market,
    pub long: bool,
    pub qty: f64,
    pub notional_usd: f64,
    pub leverage: u8,
    pub paper: bool,
}

pub fn trade_sent(t: &TradeSent) -> String {
    let mode = if t.paper { " (paper)" } else { "" };
    let (side, verb) = if t.long { ("Long", "buying") } else { ("Short", "selling") };
    let m = t.market.name();
    format!(
        "{side} {m}{mode}: {verb} {} {m} (about {}) at market, {}x. Post close {} to exit, or status to see it.",
        qty(t.qty),
        usd(t.notional_usd),
        t.leverage,
        m.to_lowercase()
    )
}

pub fn trade_refused(reason: &str) -> String {
    let r: String = reason.chars().take(150).collect();
    format!("Trade not sent: {r}. Nothing was changed.")
}

/// `closing` holds (market name, signed base quantity).
pub fn closing(closing: &[(&str, f64)], all: bool) -> String {
    let what: Vec<String> = closing.iter().map(|(m, q)| format!("{} {} {m}", if *q > 0.0 { "selling" } else { "buying back" }, qty(*q))).collect();
    match (all, what.is_empty()) {
        (true, true) => "No open positions. Your trades session is ending; post report in a minute for the result.".into(),
        (true, false) => {
            format!("Closing all: {} at market, reduce-only, then checking you are flat. Post report in a minute for the result.", what.join(", "))
        }
        (false, _) => format!("Closing: {} at market, reduce-only. Post status to see what is still open.", what.join(", ")),
    }
}

pub fn no_trades() -> String {
    "No open trades. Open one with: long eth 100".into()
}

pub fn no_position(market: &str) -> String {
    format!("No open {market} position. Post status to see what is open.")
}

pub fn volume_not_trades() -> String {
    "A volume session is running, so trades by post wait until it ends. Post stop to end it first.".into()
}

pub fn trades_running() -> String {
    "You have a trades session open. Post close all to end it first, then start volume.".into()
}

/// `open` holds (market name, signed base quantity, position in USD).
pub fn trades_status(open: &[(&str, f64, f64)], pnl_usd: f64, fees_usd: f64, paper: bool) -> String {
    let mode = if paper { " (paper)" } else { "" };
    if open.is_empty() {
        return format!("Trades{mode}: nothing open. P&L {}, fees {}. Post close all to end the session.", usd(pnl_usd), usd(fees_usd));
    }
    let list: Vec<String> =
        open.iter().map(|(m, q, u)| format!("{} {m} {} (about {})", if *q > 0.0 { "long" } else { "short" }, qty(*q), usd(u.abs()))).collect();
    format!("Trades{mode}: {}. P&L {}, fees {}. Post close all to exit.", list.join(", "), usd(pnl_usd), usd(fees_usd))
}

/// Dry run only: logged in place of acting, never posted.
pub fn dry_run(canon: &str) -> String {
    let c: String = canon.chars().take(120).collect();
    format!("Dry run: I would run \"{c}\" now. Nothing was done.")
}

pub fn failed(reason: &str) -> String {
    let r: String = reason.chars().take(160).collect();
    format!("That did not work: {r}. Nothing was changed.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_samples() -> Vec<String> {
        let s = Started {
            market: Market::Us500,
            target_usd: 9_999_999,
            paper: true,
            est_hours: Some(123.4),
            est_cost: Some((12_345.67, 98_765.43)),
            loss_limit_usd: 12_345.0,
        };
        vec![
            help(),
            not_linked(),
            linked(),
            link_failed(),
            unlinked(),
            muted(),
            unmuted(),
            started(&s),
            already_running(),
            no_session(),
            status("TECH100USDT", 9_999_999.0, Some(10_000_000.0), 99_999.99, Some(99_999.0), "47 h 59 min"),
            stopping(),
            tickets(Some(9_999.0), false, Some(9_999_999.0), Some("Nov 30, 03:00 UTC"), 30_000.0),
            stats_line(9_999_999.0, 99_999_999.0, Some(999.0)),
            report_line("TECH100USDT", 9_999_999.0, -99_999.0, Some(999.0), "daily loss limit reached"),
            no_report(),
            parse_failed(&ParseError::Ambiguous { kind: "market", word: "x".repeat(40) }),
            over_cap("per command", 10_000_000.0),
            below_min(100.0),
            live_locked(),
            trades_off(),
            leverage_cap(10),
            trade_sent(&TradeSent { market: Market::Us100, long: false, qty: 123.456789, notional_usd: 99_999.0, leverage: 10, paper: true }),
            trade_refused(&"x".repeat(500)),
            closing(&[("US500", 12.3456), ("US100", -99.123), ("BTC", 0.0016), ("ETH", -1.234567)], true),
            closing(&[], true),
            closing(&[("US500", 12.3456)], false),
            no_trades(),
            no_position("US500"),
            volume_not_trades(),
            trades_running(),
            trades_status(
                &[("US500", 12.3456, 99_999.0), ("US100", -99.123, -99_999.0), ("BTC", 0.0016, 99_999.0), ("ETH", -1.234567, -99_999.0)],
                -99_999.0,
                9_999.0,
                true,
            ),
            dry_run(&"x".repeat(500)),
            failed(&"x".repeat(500)),
        ]
    }

    #[test]
    fn every_reply_fits_a_post_and_carries_no_address_or_link() {
        for r in all_samples() {
            assert!(r.chars().count() <= MAX_LEN, "{} chars: {r}", r.chars().count());
            // no hex address (a leverage like 10x is fine)
            assert!(!r.as_bytes().windows(3).any(|w| w[0] == b'0' && w[1] == b'x' && w[2].is_ascii_hexdigit()), "{r}");
            assert!(!r.contains("http"), "{r}");
            assert!(!r.chars().any(|c| c == '\u{2013}' || c == '\u{2014}'), "{r}");
            assert!(!r.contains('!'), "no exclamation marks: {r}");
        }
    }

    #[test]
    fn trade_lines_read_well() {
        let t = TradeSent { market: Market::Eth, long: true, qty: 0.032, notional_usd: 99.84, leverage: 3, paper: true };
        assert_eq!(trade_sent(&t), "Long ETH (paper): buying 0.032 ETH (about $99.84) at market, 3x. Post close eth to exit, or status to see it.");
        assert_eq!(closing(&[("BTC", -0.0016)], false), "Closing: buying back 0.0016 BTC at market, reduce-only. Post status to see what is still open.");
        assert_eq!(
            trades_status(&[("BTC", 0.0016, 97.6)], -0.12, 0.05, false),
            "Trades: long BTC 0.0016 (about $97.60). P&L -$0.12, fees $0.05. Post close all to exit."
        );
        assert_eq!(qty(2.0), "2");
    }

    #[test]
    fn started_reads_well() {
        let s = Started { market: Market::Btc, target_usd: 50_000, paper: true, est_hours: Some(6.8), est_cost: Some((9.3, 14.3)), loss_limit_usd: 25.0 };
        assert_eq!(
            started(&s),
            "Started: BTC volume to $50,000 (paper). About 7 h at today's fill rate; estimated cost $9.30 to $14.30 with fees. It stops itself at the target; loss limit $25.00. Post stop to end it."
        );
        assert_eq!(usd(-0.004), "$0.00");
        assert_eq!(usd(-1.5), "-$1.50");
        assert_eq!(usd(1234.5), "$1,235");
        assert_eq!(usd_whole(50_000.0), "$50,000");
    }
}
