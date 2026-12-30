//! What agy says when a turn fails, told in words of our own: its own may repeat anything.

use serde_json::Value;
use std::time::Duration;

/// What is shown of a used-up quota.
pub(crate) const LIMIT: &str = "Antigravity's usage limit is reached.";

#[derive(Debug, PartialEq)]
pub(crate) enum Fault {
    /// The account's quota is used up, and how long until it resets, where agy says it.
    Limit(Option<Duration>),
    /// The provider's servers failed or are too busy, which passes: the cause, as of `Failed`.
    Passing(String),
    /// The cause, for `Agent error · …`.
    Failed(String),
}

/// agy's own words for servers that can't answer now, as its program tells them apart.
const BUSY: &[&str] = &[
    "capacity",
    "congest",
    "high demand",
    "high traffic",
    "overload",
    "maintenance",
    "outage",
    "temporarily unavailable",
    "temporarily disabled",
];

/// `said` only warns of a quota that is not used up yet: `quota reached 80%`.
pub(crate) fn warns(said: &str) -> bool {
    let lower = said.to_lowercase();
    let share = lower.split_once("quota reached ").map(|(_, rest)| rest);
    share
        .and_then(|rest| rest.split_once('%')?.0.parse::<f64>().ok())
        .is_some_and(|share| share < 100.0)
}

/// What `said` means, a notice in a reply or an error's text.
pub(crate) fn fault(said: &str) -> Fault {
    let lower = said.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if let Some(limit) = limit(said) {
        return limit;
    }
    let cause = if any(&[
        "authentication",
        "unauthenticated",
        "api key",
        "not signed in",
        "not logged in",
        "error 401",
        "invalid_grant",
    ]) {
        "login refused, sign in with `agy login`".into()
    } else if let Some(code) = code(&lower) {
        let cause = format!("the provider answered with error {code}");
        if code.starts_with('5') {
            return Fault::Passing(cause);
        }
        cause
    } else if any(BUSY) {
        return Fault::Passing("the provider is too busy".into());
    } else if any(&[
        "network",
        "request failed",
        "connection",
        "dial tcp",
        "no such host",
        "timeout",
        "deadline exceeded",
    ]) {
        "the connection to the provider failed".into()
    } else {
        "Antigravity could not go on".into()
    };
    Fault::Failed(cause)
}

/// The used-up quota `said` tells of, if it does. A full disk's is none of the provider's, and its
/// busy servers use the same status.
pub(crate) fn limit(said: &str) -> Option<Fault> {
    let lower = said.to_lowercase();
    let lower = lower.replace("disk quota", "").replace("disc quota", "");
    let busy = BUSY.iter().any(|word| lower.contains(word));
    let resets = resets(&lower);
    // "Limit reached" alone may be the context's, which no reset ends.
    let used_up = ["quota", "usage limit", "spending limit"]
        .iter()
        .any(|word| lower.contains(word))
        || lower.contains("limit reached") && resets.is_some()
        || lower.contains("resource_exhausted") && !busy;
    used_up.then_some(Fault::Limit(resets))
}

/// An error agy answered a request with.
pub(crate) fn answered(error: &Value) -> Fault {
    if error["code"] == -32000 {
        return fault("authentication");
    }
    let said = |value: &Value| match value.as_str() {
        Some(text) => text.to_owned(),
        None => value.to_string(),
    };
    fault(&format!(
        "{} {}",
        said(&error["message"]),
        said(&error["data"])
    ))
}

/// `503` of `error 503, message: …`, `unavailable (code 503)` or `failed with status 503`.
fn code(lower: &str) -> Option<&str> {
    let after = ["error ", "code ", "status "];
    after
        .iter()
        .flat_map(|word| lower.split(word).skip(1))
        .find_map(|rest| {
            let code = rest.get(..3)?;
            let number = code.bytes().all(|byte| byte.is_ascii_digit());
            let ends = !rest[3..].starts_with(|c: char| c.is_ascii_digit());
            (number && ends && matches!(code.as_bytes()[0], b'4' | b'5')).then_some(code)
        })
}

/// The time of `resets in 118h52m39s.`, which agy may break over a line.
fn resets(lower: &str) -> Option<Duration> {
    let (_, rest) = lower.split_once("resets in")?;
    let (mut seconds, mut number) = (0_u64, None);
    for c in rest.trim_start().chars() {
        if let Some(digit) = c.to_digit(10) {
            number = Some(number.unwrap_or(0_u64).checked_mul(10)? + u64::from(digit));
            continue;
        }
        let unit = match c {
            'd' => 86_400,
            'h' => 3_600,
            'm' => 60,
            's' => 1,
            _ => break,
        };
        seconds = seconds.checked_add(number.take()?.checked_mul(unit)?)?;
    }
    // Past a year it is no reset of a quota.
    (1..=366 * 86_400)
        .contains(&seconds)
        .then(|| Duration::from_secs(seconds))
}

/// When a quota that resets in `after` does, in milliseconds since 1970.
pub(crate) fn resets_ms(after: Duration) -> i64 {
    chrono::Utc::now().timestamp_millis() + i64::try_from(after.as_millis()).unwrap_or(i64::MAX / 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_fault_is_told_by_its_kind_and_never_in_agys_words() {
        let failed = |said: &str| match fault(said) {
            Fault::Failed(cause) => cause,
            other => panic!("{said}: {other:?}"),
        };
        let network = failed("agent executor error: request failed: Post \"https://x/secret\": no");
        assert_eq!(network, "the connection to the provider failed");
        assert_eq!(
            failed("Error 400, Message: secret"),
            "the provider answered with error 400"
        );
        assert!(failed("API key not valid. secret").contains("`agy login`"));
        assert_eq!(failed("secret"), "Antigravity could not go on");
    }

    #[test]
    fn what_the_providers_servers_fail_with_passes() {
        for said in [
            "agent executor error: Error 503, Message: secret, Status: UNAVAILABLE",
            "UNAVAILABLE (code 503): secret",
            "request failed with status 503: secret",
        ] {
            let cause = "the provider answered with error 503".into();
            assert_eq!(fault(said), Fault::Passing(cause), "{said}");
        }
        for said in [
            "Our servers are experiencing high traffic right now, please try again in a minute.",
            "RESOURCE_EXHAUSTED: No capacity available for secret",
        ] {
            let cause = "the provider is too busy".into();
            assert_eq!(fault(said), Fault::Passing(cause), "{said}");
        }
    }

    #[test]
    fn a_used_up_quota_is_a_limit_with_its_reset() {
        let hours = |hours: f64| Some(Duration::from_secs_f64(hours * 3_600.0));
        for (said, resets) in [
            (
                "Individual quota reached. Contact x. Resets in 2h30m0s.",
                hours(2.5),
            ),
            ("Model quota reached. Resets in\n  1d1h", hours(25.0)),
            ("Model quota exhausted. Resets in a while", None),
            ("RESOURCE_EXHAUSTED (code 429): secret", None),
            ("5-hour usage limit reached", None),
            ("Spending limit reached", None),
            ("Weekly limit reached. Resets in 2h30m0s.", hours(2.5)),
        ] {
            assert_eq!(fault(said), Fault::Limit(resets), "{said}");
        }
        for said in ["Context limit reached", "Token limit reached: 1048576"] {
            assert!(matches!(fault(said), Fault::Failed(_)), "{said}");
        }
        assert_eq!(limit("write /x: disk quota exceeded"), None);
        assert!(warns(
            "Your third-party quota reached 80%; it resets in 2h."
        ));
        assert!(!warns("Your quota reached 100%; it resets in 2h."));
        assert!(!warns("Individual quota reached. Resets in 2h30m0s."));
    }

    #[test]
    fn an_answer_without_a_login_says_so() {
        let error = json!({"code": -32000, "message": "Authentication required"});
        assert!(matches!(answered(&error), Fault::Failed(why) if why.contains("agy login")));
    }
}
