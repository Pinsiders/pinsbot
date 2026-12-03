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
    "Post: vol btc 50k to make $50k of volume on BTC (any order: btc 50k vol works too). Also: status, stop, stats, report, tickets, mute, unlink. Link your wallet first on the Pinmaker site, link in bio.".into()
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

pub fn trades_soon() -> String {
    "Trades by post (long, short, close) are coming soon. Volume sessions work now: vol btc 50k".into()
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
            trades_soon(),
            failed(&"x".repeat(500)),
        ]
    }

    #[test]
    fn every_reply_fits_a_post_and_carries_no_address_or_link() {
        for r in all_samples() {
            assert!(r.chars().count() <= MAX_LEN, "{} chars: {r}", r.chars().count());
            assert!(!r.contains("0x"), "{r}");
            assert!(!r.contains("http"), "{r}");
            assert!(!r.chars().any(|c| c == '\u{2013}' || c == '\u{2014}'), "{r}");
            assert!(!r.contains('!'), "no exclamation marks: {r}");
        }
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
