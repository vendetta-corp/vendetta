//! What agy says when a turn fails, told in words of our own: its own may repeat anything.

use serde_json::Value;

#[derive(Debug, PartialEq)]
pub(super) enum Fault {
    /// The account's quota is used up; what is shown of it.
    Limit(String),
    /// The cause, for `Agent error · …`.
    Failed(String),
}

/// What `said` means, a notice in a reply or an error's text.
pub(super) fn fault(said: &str) -> Fault {
    let lower = said.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if any(&["quota", "limit reached", "resource_exhausted"]) {
        let resets = resets(said).map_or(String::new(), |time| format!(" Resets in {time}."));
        return Fault::Limit(format!("Antigravity's usage limit is reached.{resets}"));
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
        format!("the provider answered with error {code}")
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

/// An error agy answered a request with.
pub(super) fn answered(error: &Value) -> Fault {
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

/// `503` of `error 503, message: …`.
fn code(lower: &str) -> Option<&str> {
    lower.split("error ").skip(1).find_map(|rest| {
        let code = rest.get(..3)?;
        let number = code.bytes().all(|byte| byte.is_ascii_digit());
        let ends = !rest[3..].starts_with(|c: char| c.is_ascii_digit());
        (number && ends && matches!(code.as_bytes()[0], b'4' | b'5')).then_some(code)
    })
}

/// `2h30m0s` of `Resets in 2h30m0s.`
fn resets(said: &str) -> Option<&str> {
    let (_, rest) = said.split_once("Resets in ")?;
    let time = |c: char| c.is_ascii_digit() || matches!(c, 'd' | 'h' | 'm' | 's');
    let end = rest.find(|c| !time(c)).unwrap_or(rest.len());
    (1..=16).contains(&end).then(|| &rest[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_fault_is_told_by_its_kind_and_never_in_agys_words() {
        let failed = |said: &str| match fault(said) {
            Fault::Failed(cause) => cause,
            Fault::Limit(_) => panic!("{said}"),
        };
        let network = failed("agent executor error: request failed: Post \"https://x/secret\": no");
        assert_eq!(network, "the connection to the provider failed");
        assert_eq!(
            failed("agent executor error: Error 503, Message: secret, Status: UNAVAILABLE"),
            "the provider answered with error 503"
        );
        assert!(failed("API key not valid. secret").contains("`agy login`"));
        assert_eq!(failed("secret"), "Antigravity could not go on");
    }

    #[test]
    fn a_used_up_quota_is_a_limit_with_its_reset() {
        assert_eq!(
            fault("Individual quota reached. Contact x. Resets in 2h30m0s."),
            Fault::Limit("Antigravity's usage limit is reached. Resets in 2h30m0s.".into())
        );
        assert_eq!(
            fault("RESOURCE_EXHAUSTED (code 429): secret"),
            Fault::Limit("Antigravity's usage limit is reached.".into())
        );
    }

    #[test]
    fn an_answer_without_a_login_says_so() {
        let error = json!({"code": -32000, "message": "Authentication required"});
        assert!(matches!(answered(&error), Fault::Failed(why) if why.contains("agy login")));
    }
}
