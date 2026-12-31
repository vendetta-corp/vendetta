//! The plan's limits the API states on its answers, kept for the login as last
//! stated: the one source of them for the Usage page and every agent.

use std::sync::Mutex;
use vendetta_protocol::relayed::Limit;

/// Each window's part of the headers' names, its name, and its minutes.
const WINDOWS: [(&str, &str, u64); 2] = [("5h", "5-hour", 300), ("7d", "weekly", 10_080)];

#[derive(Default)]
pub struct PlanLimits(Mutex<Vec<Limit>>);

impl PlanLimits {
    /// Goes on with what was kept before.
    pub fn new(kept: Vec<Limit>) -> Self {
        Self(Mutex::new(kept))
    }

    pub fn all(&self) -> Vec<Limit> {
        self.0.lock().unwrap().clone()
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
        let mut kept = self.0.lock().unwrap();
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
