//! One-time schedule times as people write them: `in 20 minutes`,
//! `tomorrow 09:00`, `friday 6pm`, `2026-12-03 14:30`, read in a time zone.
//! What could mean two times, or none, is refused, never guessed.

use anyhow::{Context, Result, bail, ensure};
use chrono::{
    DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc, Weekday,
};

const FORMS: &str = "`in 20 minutes`, `in 2 hours`, `09:00`, `today 17:30`, `tomorrow 9am`, \
     `friday 18:00`, or `2026-12-03 14:30`";

/// The moment `text` names, `now` giving the zone and the day it reads from.
/// Refuses a time already past, a weekday that is today, and a wall time a
/// clock change skips or repeats.
pub fn parse_plain_at<Tz: TimeZone>(text: &str, now: &DateTime<Tz>) -> Result<DateTime<Utc>> {
    let lower = text.trim().to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    ensure!(!words.is_empty(), "No time given: say {FORMS}");
    let now_utc = now.with_timezone(&Utc);
    let at = match words.as_slice() {
        ["in", rest @ ..] => after(rest, now_utc)?,
        [time] => local(now, now.date_naive(), time_of(&[time])?, text)?,
        [day, time @ ..] if day_of(day, now).is_some() => {
            let date = day_of(day, now).transpose()?.expect("checked");
            local(now, date, time_of(time)?, text)?
        }
        _ => bail!("Not a time: {text:?}; say {FORMS}"),
    };
    ensure!(
        at > now_utc,
        "{text:?} is {} here, already past; name a later time, such as `tomorrow {}`",
        at.with_timezone(&now.timezone())
            .naive_local()
            .format("%Y-%m-%d %H:%M"),
        at.with_timezone(&now.timezone())
            .naive_local()
            .format("%H:%M")
    );
    Ok(at)
}

/// `N UNIT`, or `a`/`an UNIT`, after now, in whole seconds.
fn after(words: &[&str], now: DateTime<Utc>) -> Result<DateTime<Utc>> {
    let (count, unit) = match words {
        [count, unit] => (*count, *unit),
        _ => bail!("Say how long: `in 20 minutes`, `in 2 hours`, `in 3 days`"),
    };
    let count: i64 = match count {
        "a" | "an" => 1,
        number => number
            .parse()
            .ok()
            .filter(|n| (1..=100_000).contains(n))
            .with_context(|| format!("{number:?} is not a whole number from 1"))?,
    };
    let unit = match unit {
        "minute" | "minutes" | "min" | "mins" | "m" => Duration::minutes(1),
        "hour" | "hours" | "h" => Duration::hours(1),
        "day" | "days" | "d" => Duration::days(1),
        "week" | "weeks" | "w" => Duration::weeks(1),
        other => bail!("{other:?} is no unit: use minutes, hours, days, or weeks"),
    };
    let whole = now.timestamp();
    Ok(Utc.timestamp_opt(whole, 0).single().expect("valid") + unit * count as i32)
}

/// `today`, `tomorrow`, a weekday (the next one; today's is ambiguous), or
/// an ISO date. None when `word` is none of them.
fn day_of<Tz: TimeZone>(word: &str, now: &DateTime<Tz>) -> Option<Result<NaiveDate>> {
    let today = now.date_naive();
    match word {
        "today" => return Some(Ok(today)),
        "tomorrow" => return Some(Ok(today + Duration::days(1))),
        _ => {}
    }
    if let Ok(date) = NaiveDate::parse_from_str(word, "%Y-%m-%d") {
        return Some(Ok(date));
    }
    let weekday = match word {
        "monday" | "mon" => Weekday::Mon,
        "tuesday" | "tue" => Weekday::Tue,
        "wednesday" | "wed" => Weekday::Wed,
        "thursday" | "thu" => Weekday::Thu,
        "friday" | "fri" => Weekday::Fri,
        "saturday" | "sat" => Weekday::Sat,
        "sunday" | "sun" => Weekday::Sun,
        _ => return None,
    };
    let ahead = (7 + weekday.num_days_from_monday() as i64
        - today.weekday().num_days_from_monday() as i64)
        % 7;
    Some(if ahead == 0 {
        Err(anyhow::anyhow!(
            "{word:?} is today: say `today` or the date ({})",
            (today + Duration::days(7)).format("%Y-%m-%d")
        ))
    } else {
        Ok(today + Duration::days(ahead))
    })
}

/// `HH:MM`, `HH:MM:SS`, `9am`, `9:30pm`, `9 am`.
fn time_of(words: &[&str]) -> Result<NaiveTime> {
    let text = words.concat();
    ensure!(!text.is_empty(), "Name a time of day too, such as `09:00`");
    let (clock, half) = if let Some(clock) = text.strip_suffix("am") {
        (clock, Some(false))
    } else if let Some(clock) = text.strip_suffix("pm") {
        (clock, Some(true))
    } else {
        (text.as_str(), None)
    };
    let parts: Vec<&str> = clock.split(':').collect();
    let number = |part: &str| -> Result<u32> {
        ensure!(
            !part.is_empty() && part.len() <= 2 && part.bytes().all(|b| b.is_ascii_digit()),
            "Not a time of day: {text:?}; say `09:00` or `9am`"
        );
        Ok(part.parse()?)
    };
    let (hour, minute, second) = match (parts.as_slice(), half) {
        ([hour], Some(_)) => (number(hour)?, 0, 0),
        ([hour, minute], _) if minute.len() == 2 => (number(hour)?, number(minute)?, 0),
        ([hour, minute, second], None) if minute.len() == 2 && second.len() == 2 => {
            (number(hour)?, number(minute)?, number(second)?)
        }
        _ => bail!("Not a time of day: {text:?}; say `09:00` or `9am`"),
    };
    let hour = match half {
        None => hour,
        Some(pm) => {
            ensure!(
                (1..=12).contains(&hour),
                "{text:?}: with am or pm, the hour is 1 to 12"
            );
            hour % 12 + if pm { 12 } else { 0 }
        }
    };
    NaiveTime::from_hms_opt(hour, minute, second)
        .with_context(|| format!("Not a time of day: {text:?}"))
}

/// The wall time `date` `time` in `now`'s zone, refused when a clock change
/// skips it or makes it happen twice.
fn local<Tz: TimeZone>(
    now: &DateTime<Tz>,
    date: NaiveDate,
    time: NaiveTime,
    text: &str,
) -> Result<DateTime<Utc>> {
    match now.timezone().from_local_datetime(&date.and_time(time)) {
        LocalResult::Single(at) => Ok(at.with_timezone(&Utc)),
        LocalResult::Ambiguous(..) => {
            bail!("{text:?} happens twice here as the clocks change; name another time")
        }
        LocalResult::None => {
            bail!("{text:?} does not exist here as the clocks change; name another time")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Europe::Athens;

    fn at(text: &str) -> Result<String> {
        // Wednesday 2026-11-25 10:15:30 in Athens (UTC+2).
        let now = Athens.with_ymd_and_hms(2026, 11, 25, 10, 15, 30).unwrap();
        parse_plain_at(text, &now).map(|at| at.to_rfc3339())
    }

    #[test]
    fn reads_plain_times_in_the_zone() {
        assert_eq!(at("in 20 minutes").unwrap(), "2026-11-25T08:35:30+00:00");
        assert_eq!(at("in an hour").unwrap(), "2026-11-25T09:15:30+00:00");
        assert_eq!(at("in 2 days").unwrap(), "2026-11-27T08:15:30+00:00");
        assert_eq!(at("17:30").unwrap(), "2026-11-25T15:30:00+00:00");
        assert_eq!(at("Today 17:30").unwrap(), "2026-11-25T15:30:00+00:00");
        assert_eq!(at("tomorrow 09:00").unwrap(), "2026-11-26T07:00:00+00:00");
        assert_eq!(at("tomorrow 9am").unwrap(), "2026-11-26T07:00:00+00:00");
        assert_eq!(at("tomorrow 12am").unwrap(), "2026-11-25T22:00:00+00:00");
        assert_eq!(at("friday 6:30 pm").unwrap(), "2026-11-27T16:30:00+00:00");
        assert_eq!(
            at("2026-12-03 14:30:15").unwrap(),
            "2026-12-03T12:30:15+00:00"
        );
    }

    #[test]
    fn refuses_what_is_past_ambiguous_or_not_a_time() {
        let past = at("09:00").unwrap_err().to_string();
        assert!(
            past.contains("already past") && past.contains("tomorrow 09:00"),
            "{past}"
        );
        assert!(at("in 0 minutes").is_err());
        assert!(
            at("wednesday 18:00")
                .unwrap_err()
                .to_string()
                .contains("is today")
        );
        for bad in [
            "soon",
            "tomorrow",
            "in 5",
            "in 5 fortnights",
            "25:00",
            "13pm",
            "9",
            "next friday 9am",
        ] {
            assert!(at(bad).is_err(), "{bad}");
        }
        // Athens's clocks go back at 04:00 on 2026-10-25 and forward at 03:00 on 2027-03-28.
        let now = Athens.with_ymd_and_hms(2026, 10, 1, 12, 0, 0).unwrap();
        let twice = parse_plain_at("2026-10-25 03:30", &now)
            .unwrap_err()
            .to_string();
        assert!(twice.contains("twice"), "{twice}");
        let none = parse_plain_at("2027-03-28 03:30", &now)
            .unwrap_err()
            .to_string();
        assert!(none.contains("does not exist"), "{none}");
    }
}
