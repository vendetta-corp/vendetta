//! When the usage limit a Claude turn ended on resets: from the account's
//! rate-limit windows the Mod read, by the window Claude's message names,
//! else from the time the message says, else the latest exhausted window.

use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeZone, Utc};
use vendetta_harness::native::Usage;

/// The usage limit a turn ended on, as the Mod reports it: Claude's own words.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub(super) struct Hit {
    pub(super) message: String,
}

impl Hit {
    pub(super) fn valid(&self) -> bool {
        self.message.chars().count() <= 200 && !self.message.chars().any(char::is_control)
    }
}

/// When the limit `hit` names resets, after `now`, where known.
pub(super) fn resets_ms(hit: &Hit, usage: Option<&Usage>, now: DateTime<Utc>) -> Option<i64> {
    let future = |at: i64| (at > now.timestamp_millis()).then_some(at);
    let windows: Vec<(&str, f64, i64)> = usage
        .map(|usage| {
            usage
                .limits
                .iter()
                .filter_map(|limit| {
                    let at = DateTime::parse_from_rfc3339(limit.resets_at.as_deref()?).ok()?;
                    Some((
                        limit.kind.as_str(),
                        limit.used_percent,
                        at.timestamp_millis(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let named = named_windows(&hit.message);
    named
        .iter()
        .find_map(|kind| windows.iter().find(|(known, ..)| known == kind))
        .and_then(|(.., at)| future(*at))
        .or_else(|| said(&hit.message, now).and_then(future))
        .or_else(|| {
            windows
                .iter()
                .filter(|(_, used, _)| *used >= 100.0)
                .filter_map(|(.., at)| future(*at))
                .max()
        })
}

/// The rate-limit windows Claude's message names, most specific first.
fn named_windows(message: &str) -> Vec<&'static str> {
    let text = message.to_lowercase();
    if text.contains("5-hour") || text.contains("session limit") {
        vec!["five_hour"]
    } else if text.contains("opus") && text.contains("weekly") {
        vec!["seven_day_opus", "seven_day"]
    } else if text.contains("sonnet") && text.contains("weekly") {
        vec!["seven_day_sonnet", "seven_day"]
    } else if text.contains("weekly") {
        vec!["seven_day"]
    } else {
        Vec::new()
    }
}

/// The reset time Claude's message says, as `resets 5:50pm (Europe/Athens)`,
/// `resets 4pm (Europe/Athens)`, or with a day first, `resets Nov 3, 4pm
/// (Europe/Athens)`: in that zone, the next such time after `now` when the
/// day is not said.
fn said(message: &str, now: DateTime<Utc>) -> Option<i64> {
    let (_, rest) = message.rsplit_once("resets ")?;
    let (when, zone) = rest.split_once(" (")?;
    let zone: chrono_tz::Tz = zone.split_once(')')?.0.parse().ok()?;
    let when = when.trim().replace(" at ", ", ");
    let (day, time) = match when.rsplit_once(", ") {
        Some((day, time)) => (Some(day.trim()), time.trim()),
        None => (None, when.trim()),
    };
    let time = clock(time)?;
    let local_now = now.with_timezone(&zone);
    let at = |date: NaiveDate| {
        zone.from_local_datetime(&date.and_time(time))
            .earliest()
            .map(|at| at.timestamp_millis())
    };
    match day {
        Some(day) => {
            let date = [local_now.year(), local_now.year() + 1]
                .into_iter()
                .filter_map(|year| {
                    NaiveDate::parse_from_str(&format!("{day} {year}"), "%b %e %Y").ok()
                })
                .find(|date| at(*date).is_some_and(|at| at > now.timestamp_millis()))?;
            at(date)
        }
        None => {
            let today = local_now.date_naive();
            [today, today.succ_opt()?]
                .into_iter()
                .filter_map(at)
                .find(|at| *at > now.timestamp_millis())
        }
    }
}

/// `5:50pm`, `4pm`, `11am`.
fn clock(text: &str) -> Option<NaiveTime> {
    let text = text.to_ascii_lowercase();
    let (digits, afternoon) = match (text.strip_suffix("pm"), text.strip_suffix("am")) {
        (Some(digits), _) => (digits, true),
        (_, Some(digits)) => (digits, false),
        _ => return None,
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((hour, minute)) => (hour.parse::<u32>().ok()?, minute.parse::<u32>().ok()?),
        None => (digits.parse::<u32>().ok()?, 0),
    };
    if !(1..=12).contains(&hour) {
        return None;
    }
    let hour = hour % 12 + if afternoon { 12 } else { 0 };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_harness::native::RateLimit;

    fn hit(message: &str) -> Hit {
        Hit {
            message: message.into(),
        }
    }
    fn usage(limits: &[(&str, f64, &str)]) -> Usage {
        Usage {
            limits: limits
                .iter()
                .map(|(kind, used, at)| RateLimit {
                    kind: (*kind).into(),
                    used_percent: *used,
                    resets_at: Some((*at).into()),
                    at_ms: None,
                })
                .collect(),
            cost_usd: None,
            context: None,
        }
    }
    fn at(text: &str) -> i64 {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .timestamp_millis()
    }
    /// 2026-11-18 14:18:59 UTC: 16:18 in Athens.
    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-18T14:18:59Z")
            .unwrap()
            .to_utc()
    }

    #[test]
    fn the_window_the_message_names_says_when() {
        let windows = usage(&[
            ("five_hour", 100.0, "2026-11-18T15:50:00Z"),
            ("seven_day", 100.0, "2026-11-20T14:00:00Z"),
        ]);
        let five = hit("You've hit your 5-hour limit · resets 5:50pm (Europe/Athens)");
        assert_eq!(
            resets_ms(&five, Some(&windows), now()),
            Some(at("2026-11-18T15:50:00Z"))
        );
        let week = hit("You've hit your weekly limit · resets Nov 20, 4pm (Europe/Athens)");
        assert_eq!(
            resets_ms(&week, Some(&windows), now()),
            Some(at("2026-11-20T14:00:00Z"))
        );
    }

    #[test]
    fn without_its_window_the_message_says_the_time_in_its_zone() {
        let five = hit("You've hit your 5-hour limit · resets 5:50pm (Europe/Athens)");
        assert_eq!(
            resets_ms(&five, None, now()),
            Some(at("2026-11-18T15:50:00Z"))
        );
        // A time already past today is tomorrow's.
        let morning = hit("You've hit your session limit · resets 9am (Europe/Athens)");
        assert_eq!(
            resets_ms(&morning, None, now()),
            Some(at("2026-11-19T07:00:00Z"))
        );
        let dated = hit("You've hit your weekly limit · resets Nov 20 at 4pm (America/New_York)");
        assert_eq!(
            resets_ms(&dated, None, now()),
            Some(at("2026-11-20T21:00:00Z"))
        );
    }

    #[test]
    fn otherwise_the_latest_exhausted_window_and_never_a_past_one() {
        let windows = usage(&[
            ("five_hour", 100.0, "2026-11-18T15:50:00Z"),
            ("seven_day", 100.0, "2026-11-21T10:00:00Z"),
            ("seven_day_opus", 40.0, "2026-11-22T10:00:00Z"),
        ]);
        let vague = hit("API Error: Rate limit reached");
        assert_eq!(
            resets_ms(&vague, Some(&windows), now()),
            Some(at("2026-11-21T10:00:00Z"))
        );
        let past = usage(&[("five_hour", 100.0, "2026-11-18T10:00:00Z")]);
        assert_eq!(resets_ms(&vague, Some(&past), now()), None);
        assert_eq!(resets_ms(&vague, None, now()), None);
        assert!(!hit("bad\nline").valid() && hit("You've hit your limit").valid());
    }
}
