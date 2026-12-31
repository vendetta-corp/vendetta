//! The plan's limits the API states on its answers, kept for the login as last
//! stated: the one source of them for the Usage page and every agent. They go
//! when another login takes its place.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use vendetta_protocol::relayed::{Limit, account_mark};

/// Each window's part of the headers' names, its name, and its minutes.
const WINDOWS: [(&str, &str, u64); 2] = [("5h", "5-hour", 300), ("7d", "weekly", 10_080)];

/// The limits, and the login they are of (`token::Login::account`).
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Heard {
    account: Option<String>,
    limits: Vec<Limit>,
    /// Until then an answer may still be to the login before.
    #[serde(skip)]
    settles_ms: i64,
}

#[derive(Default)]
pub struct PlanLimits(Mutex<Heard>);

impl PlanLimits {
    /// Goes on with what was kept before.
    pub fn new(kept: Heard) -> Self {
        Self(Mutex::new(kept))
    }

    pub fn all(&self) -> Vec<Limit> {
        self.0.lock().unwrap().limits.clone()
    }

    /// The marks of the account and organization they are of, where the login names them.
    pub fn marks(&self) -> [Option<String>; 2] {
        let heard = self.0.lock().unwrap();
        let named = heard
            .account
            .as_deref()
            .and_then(|name| name.strip_prefix("account "));
        let mut ids = named
            .unwrap_or_default()
            .split(' ')
            .filter(|id| !id.is_empty());
        [ids.next(), ids.next()].map(|id| id.map(account_mark))
    }

    /// What to keep across restarts.
    pub fn heard(&self) -> Heard {
        self.0.lock().unwrap().clone()
    }

    /// Says whose login this is now. Another's limits are forgotten, and none
    /// learned until the keychain, read only so often, surely gave its token.
    pub fn belong_to(&self, account: String, now_ms: i64) {
        let mut heard = self.0.lock().unwrap();
        if heard.account.as_ref() != Some(&account) {
            let settles_ms = match heard.account {
                Some(_) => now_ms + crate::token::KEYCHAIN_AGAIN.as_millis() as i64,
                None => 0,
            };
            *heard = Heard {
                account: Some(account),
                limits: Vec::new(),
                settles_ms,
            };
        }
    }

    /// Takes the windows an answer's `headers` state; one they say nothing
    /// about, or nothing readable, stays as it was.
    pub fn learn(&self, headers: &[(String, Vec<u8>)], now_ms: i64) {
        let stated: Vec<Limit> = WINDOWS
            .iter()
            .filter_map(|(part, name, minutes)| {
                let number = |what: &str| {
                    let wanted = format!("anthropic-ratelimit-unified-{part}-{what}");
                    let (_, value) = headers
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case(&wanted))?;
                    let number: f64 = std::str::from_utf8(value).ok()?.trim().parse().ok()?;
                    (number.is_finite() && number >= 0.0).then_some(number)
                };
                Some(Limit {
                    name: (*name).into(),
                    scope: None,
                    used_percent: (number("utilization")? * 1000.0).round() / 10.0,
                    window_minutes: Some(*minutes),
                    resets_at_ms: Some((number("reset")? * 1000.0) as i64),
                    as_of_ms: Some(now_ms),
                })
            })
            .collect();
        if stated.is_empty() {
            return;
        }
        let mut heard = self.0.lock().unwrap();
        if now_ms < heard.settles_ms {
            return;
        }
        let kept = &mut heard.limits;
        kept.retain(|old| stated.iter().all(|new| new.name != old.name));
        kept.extend(stated);
        kept.sort_by_key(|limit| limit.window_minutes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(pairs: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
        pairs
            .iter()
            .map(|(name, value)| {
                (
                    format!("Anthropic-Ratelimit-Unified-{name}"),
                    value.as_bytes().to_vec(),
                )
            })
            .collect()
    }

    fn shown(limits: &PlanLimits) -> Vec<(String, f64, Option<i64>, Option<i64>)> {
        limits
            .all()
            .into_iter()
            .map(|one| (one.name, one.used_percent, one.resets_at_ms, one.as_of_ms))
            .collect()
    }

    #[test]
    fn the_account_is_told_by_marks_alone() {
        let limits = PlanLimits::default();
        assert_eq!(limits.marks(), [None, None]);
        limits.belong_to("account one two".into(), 0);
        assert_eq!(
            limits.marks(),
            [Some(account_mark("one")), Some(account_mark("two"))]
        );
        limits.belong_to("account one ".into(), 0);
        assert_eq!(limits.marks(), [Some(account_mark("one")), None]);
        for unnamed in ["synced 5", "unnamed", "signed out"] {
            limits.belong_to(unnamed.into(), 0);
            assert_eq!(limits.marks(), [None, None], "{unnamed}");
        }
    }

    #[test]
    fn an_answer_changes_only_the_windows_it_states() {
        let limits = PlanLimits::default();
        limits.learn(
            &answer(&[
                ("7d-utilization", "0.07"),
                ("7d-reset", "2000"),
                ("5h-utilization", "0.42"),
                ("5h-reset", "1000"),
            ]),
            10,
        );
        let weekly = ("weekly".into(), 7.0, Some(2_000_000), Some(10));
        assert_eq!(
            shown(&limits),
            [
                ("5-hour".into(), 42.0, Some(1_000_000), Some(10)),
                weekly.clone()
            ]
        );
        // One window alone, then answers that state none, or nothing readable.
        limits.learn(
            &answer(&[("5h-utilization", "0.5"), ("5h-reset", "1000")]),
            20,
        );
        for nothing in [
            answer(&[]),
            answer(&[("7d-utilization", "0.9")]),
            answer(&[("7d-utilization", "NaN"), ("7d-reset", "3000")]),
            answer(&[("7d-utilization", "-1"), ("7d-reset", "3000")]),
        ] {
            limits.learn(&nothing, 30);
        }
        assert_eq!(
            shown(&limits),
            [("5-hour".into(), 50.0, Some(1_000_000), Some(20)), weekly]
        );
    }
}
