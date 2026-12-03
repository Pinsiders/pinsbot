//! Trading-session calendar for RWA markets (pure, deterministic). One definition of
//! "is US500 open?" shared by the backtester, paper trading and the live engine.

use std::collections::HashMap;

use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc};
use chrono_tz::Tz;

/// Open interval in ms since local midnight, `[start, end)`; "24:00" is 86,400,000.
pub type Interval = (i64, i64);

const DAY_MS: i64 = 86_400_000;
const WEEKDAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

fn parse_hhmm(s: &str) -> Result<i64, String> {
    let (h, m) = s.trim().split_once(':').ok_or_else(|| format!("bad time {s:?}"))?;
    let h: i64 = h.parse().map_err(|_| format!("bad hour in {s:?}"))?;
    let m: i64 = m.parse().map_err(|_| format!("bad minute in {s:?}"))?;
    if !(0..=24).contains(&h) || !(0..60).contains(&m) || (h == 24 && m != 0) {
        return Err(format!("time out of range: {s:?}"));
    }
    Ok((h * 60 + m) * 60_000)
}

/// Parses "HH:MM-HH:MM".
pub fn parse_interval(s: &str) -> Result<Interval, String> {
    let (a, b) = s.split_once('-').ok_or_else(|| format!("bad interval {s:?}"))?;
    let (a, b) = (parse_hhmm(a)?, parse_hhmm(b)?);
    if a >= b {
        return Err(format!("empty interval {s:?}"));
    }
    Ok((a, b))
}

#[derive(Debug, Clone)]
pub struct SessionCalendar {
    tz: Tz,
    weekly: [Vec<Interval>; 7],
    holidays: HashMap<NaiveDate, Vec<Interval>>,
}

impl SessionCalendar {
    /// `weekly`: (weekday, intervals) with weekday as "mon".."sun" or "0".."6" (Monday = 0).
    /// `holidays`: ("YYYY-MM-DD", intervals); an empty list means closed all day.
    pub fn from_spec(tz: &str, weekly: &[(&str, Vec<&str>)], holidays: &[(&str, Vec<&str>)]) -> Result<Self, String> {
        let tz: Tz = tz.parse().map_err(|_| format!("unknown time zone {tz:?}"))?;
        let mut w: [Vec<Interval>; 7] = Default::default();
        for (day, ivs) in weekly {
            let idx = WEEKDAYS
                .iter()
                .position(|d| d.eq_ignore_ascii_case(day))
                .or_else(|| day.parse::<usize>().ok().filter(|i| *i < 7))
                .ok_or_else(|| format!("bad weekday {day:?}"))?;
            w[idx] = ivs.iter().map(|s| parse_interval(s)).collect::<Result<_, _>>()?;
        }
        let mut h = HashMap::new();
        for (date, ivs) in holidays {
            let d = NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| format!("bad date {date:?}"))?;
            h.insert(d, ivs.iter().map(|s| parse_interval(s)).collect::<Result<_, _>>()?);
        }
        Ok(Self { tz, weekly: w, holidays: h })
    }

    fn intervals_for(&self, date: NaiveDate) -> &[Interval] {
        self.holidays
            .get(&date)
            .map_or_else(|| self.weekly[date.weekday().num_days_from_monday() as usize].as_slice(), Vec::as_slice)
    }

    pub fn is_open(&self, t_ms: i64) -> bool {
        let Some(utc) = DateTime::<Utc>::from_timestamp_millis(t_ms) else {
            return false;
        };
        let local = utc.with_timezone(&self.tz);
        let ms = i64::from(local.num_seconds_from_midnight()) * 1000 + i64::from(local.nanosecond() / 1_000_000);
        let ms = ms.min(DAY_MS - 1);
        self.intervals_for(local.date_naive()).iter().any(|&(a, b)| a <= ms && ms < b)
    }

    /// Open now, open `buffer_ms` ago (not just reopened) and open `buffer_ms` from now
    /// (not about to close).
    pub fn tradeable(&self, t_ms: i64, buffer_ms: i64) -> bool {
        self.is_open(t_ms) && self.is_open(t_ms - buffer_ms) && self.is_open(t_ms + buffer_ms)
    }

    /// Next minute boundary at which open/closed flips, scanning up to `horizon_ms`.
    pub fn next_change(&self, t_ms: i64, horizon_ms: i64) -> Option<i64> {
        let state = self.is_open(t_ms);
        let mut t = (t_ms.div_euclid(60_000) + 1) * 60_000;
        while t <= t_ms + horizon_ms {
            if self.is_open(t) != state {
                return Some(t);
            }
            t += 60_000;
        }
        None
    }
}

/// The US index perps' schedule (PopDEX docs, holiday table 2026-08-01 to 2026-12-31).
pub fn us_index_2026() -> SessionCalendar {
    let wk = vec!["00:00-17:00", "18:00-24:00"];
    SessionCalendar::from_spec(
        "America/New_York",
        &[
            ("mon", wk.clone()),
            ("tue", wk.clone()),
            ("wed", wk.clone()),
            ("thu", wk),
            ("fri", vec!["00:00-17:00"]),
            ("sat", vec![]),
            ("sun", vec!["18:00-24:00"]),
        ],
        &[
            ("2026-09-07", vec!["00:00-13:00", "18:00-24:00"]),
            ("2026-11-26", vec!["00:00-13:00", "18:00-24:00"]),
            ("2026-11-27", vec!["00:00-13:15"]),
            ("2026-12-24", vec!["00:00-13:15"]),
            ("2026-12-25", vec![]),
            ("2026-12-31", vec!["00:00-17:00"]),
        ],
    )
    .expect("static calendar is valid")
}
