//! A mention as the pipeline takes it, from either official X source: the X Activity API
//! stream (`activity.rs`) or the mentions timeline poll (`xapi.rs`). Plus the two clocks a
//! mention carries: its post id and its `created_at`.

/// A post that mentions the bot (or replies to it).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MentionRef {
    pub id: String,
    pub author_id: String,
    /// Empty when X did not include the author's user object.
    pub author_handle: String,
    pub text: String,
    /// Seconds since the epoch, when the time could be read.
    pub created_secs: Option<i64>,
    /// A repost of someone else's post: never a command from this author.
    pub repost: bool,
    /// A quote post: never a command (the Filtered Stream rule leaves them out too).
    pub quote: bool,
    /// An edited version of an earlier post (X gives it a new id): never traded, or an edit
    /// would trade a second time.
    pub edited: bool,
    /// Everyone else X would put in the reply's "Replying to" list (people the post mentions
    /// or replies to). The reply excludes them, so it reaches only the author.
    pub others: Vec<String>,
    /// The text is known to be the whole post: X sent a long post's note text, or the
    /// request asked for it (`tweet.fields=note_tweet`). When false and the text is not a
    /// complete command, the pipeline reads the post once by id before giving up on it.
    pub full_text: bool,
}

/// X's snowflake epoch (2010-11-04), in ms.
pub const SNOWFLAKE_EPOCH_MS: i64 = 1_288_834_974_657;

/// When a post was created, in ms, from its id: X post ids carry their creation time (the
/// bits above the lowest 22). Exact and independent of any date field's format.
pub fn snowflake_ms(id: &str) -> Option<i64> {
    let n: u64 = id.parse().ok()?;
    let ms = (n >> 22) as i64 + SNOWFLAKE_EPOCH_MS;
    // ids from before snowflakes (2010) carry no time
    (ms > SNOWFLAKE_EPOCH_MS + 86_400_000).then_some(ms)
}

pub fn snowflake_secs(id: &str) -> Option<i64> {
    snowflake_ms(id).map(|ms| ms / 1000)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// X API v2 time (`2026-11-26T11:21:13.000Z`, RFC 3339 in UTC) to seconds since the epoch.
pub fn parse_time(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || !s.ends_with('Z') {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    Some(days_from_civil(n(0..4)?, n(5..7)?, n(8..10)?) * 86_400 + n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?)
}

/// Seconds since the epoch to `2026-11-26T11:21:13Z` (the form X takes in `start_time`).
pub fn format_time(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!("{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn post_ids_carry_their_time() {
        // 1795692073000 ms is 2026-11-26 11:21:13 UTC
        let id = ((1_795_692_073_000_i64 - SNOWFLAKE_EPOCH_MS) << 22) as u64 | 1234;
        assert_eq!(snowflake_secs(&id.to_string()), Some(1_795_692_073));
        assert_eq!(snowflake_secs("20"), None, "pre-snowflake ids carry no time");
        assert_eq!(snowflake_secs("abc"), None);
    }

    #[test]
    fn times_round_trip() {
        assert_eq!(parse_time("2026-11-26T11:21:13.000Z"), Some(1_795_692_073));
        assert_eq!(parse_time("2026-11-26T11:21:13Z"), Some(1_795_692_073));
        assert_eq!(format_time(1_795_692_073), "2026-11-26T11:21:13Z");
        assert_eq!(parse_time("2024-02-29T00:00:00.000Z").map(format_time).as_deref(), Some("2024-02-29T00:00:00Z"));
        assert_eq!(parse_time("Thu Nov 26 11:21:13 +0000 2026"), None);
    }
}
