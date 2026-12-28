//! Which Antigravity readings of several computers are one login's. A reading
//! names no login, so its windows tell: one login's end at the same moment
//! wherever they are read.

use super::{ANTIGRAVITY, accounts::add_harness, agy_from_limits, caches::merge_limits};
use crate::model::{AgyReading, AgyUsage, LimitWindow, UsageSnapshot};

/// How far two readings of one window's end may lie apart.
const SAME: i64 = 60_000;
/// How far two computers' clocks may.
const CLOCKS: i64 = 5 * 60_000;

/// One card for each Antigravity login: the computers that read it, this one
/// first, and the freshest of what they read.
pub fn logins(snapshot: &UsageSnapshot) -> Vec<(Vec<String>, AgyUsage)> {
    struct Login {
        computers: Vec<String>,
        harnesses: Vec<String>,
        limits: Vec<LimitWindow>,
    }
    let here = &snapshot.agy;
    let mut logins = Vec::new();
    if !here.tiers.is_empty() {
        logins.push(Login {
            computers: vec![snapshot.computer.clone()],
            harnesses: here.harnesses.clone(),
            limits: here.tiers.iter().flat_map(|t| t.limits.clone()).collect(),
        });
    }
    for reading in &snapshot.agy_elsewhere {
        let AgyReading {
            computer,
            harness,
            limits,
        } = reading;
        let mut limits = limits.clone();
        let known = (logins.iter_mut()).find(|login| one_login(&login.limits, &limits));
        let Some(login) = known else {
            logins.push(Login {
                computers: vec![computer.clone()],
                harnesses: vec![harness.clone()],
                limits,
            });
            continue;
        };
        if !login.computers.contains(computer) {
            login.computers.push(computer.clone());
        }
        add_harness(&mut login.harnesses, harness);
        // omp may name the same pools otherwise: only those known are its to renew.
        if harness != ANTIGRAVITY {
            limits.retain(|limit| login.limits.iter().any(|known| known.scope == limit.scope));
        }
        merge_limits(&mut login.limits, limits);
    }
    logins
        .into_iter()
        .map(|login| {
            (
                login.computers,
                agy_from_limits(login.limits, login.harnesses),
            )
        })
        .collect()
}

/// No window of the two says that they are of different logins.
fn one_login(a: &[LimitWindow], b: &[LimitWindow]) -> bool {
    !a.iter().any(|x| {
        b.iter()
            .filter(|y| x.scope == y.scope && x.window_minutes == y.window_minutes)
            .filter(|y| x.window_minutes.is_some() || x.name == y.name)
            .any(|y| differ(x, y))
    })
}

/// Two readings of a window that one login can't have given: it ends at two
/// moments, or one was read unused while the other's was running.
fn differ(a: &LimitWindow, b: &LimitWindow) -> bool {
    let (running, unused) = match (a.resets_at_ms, b.resets_at_ms) {
        (Some(a), Some(b)) => return (a - b).abs() > SAME,
        (Some(_), None) => (a, b),
        (None, Some(_)) => (b, a),
        (None, None) => return false,
    };
    let (Some(ends), Some(minutes), Some(read)) = (
        running.resets_at_ms,
        running.window_minutes,
        unused.as_of_ms,
    ) else {
        return false;
    };
    read > ends - minutes as i64 * 60_000 + CLOCKS
}
