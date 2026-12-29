//! The Antigravity limits of the owner's other computers, and which readings are
//! one login's. A reading names no login, so its windows tell: one login's end
//! at the same moment wherever they are read.

use super::{accounts::add_harness, agy_from_limits, caches::parse_limits, one_line};
use crate::model::{AgyReading, AgyUsage, LimitWindow, UsageSnapshot};
use serde_json::Value;

const ANTIGRAVITY: &str = "Antigravity";
/// How far two readings of one window's end may lie apart.
const SAME: i64 = 60_000;
/// How far two computers' clocks may.
const CLOCKS: i64 = 5 * 60_000;

/// `harness_limits`' answer: what the other computers read, and this one's name.
#[derive(Clone, Debug, Default)]
pub struct Elsewhere {
    computer: String,
    readings: Vec<AgyReading>,
}

impl Elsewhere {
    pub fn of(answer: &Value, now_ms: i64) -> Self {
        let name = |value: &Value| value["name"].as_str().and_then(|name| one_line(name, 64));
        let reading = |worker: &Value| AgyReading {
            computer: name(worker).unwrap_or_default(),
            harness: ANTIGRAVITY.to_owned(),
            limits: parse_limits(&worker["limits"], now_ms),
        };
        let workers = answer["workers"].as_array().into_iter().flatten();
        Self {
            computer: name(answer).unwrap_or_default(),
            readings: workers.map(reading).collect(),
        }
    }

    /// One has read nothing yet: it reads its limits once asked.
    pub fn awaited(&self) -> bool {
        self.readings.iter().any(|read| read.limits.is_empty())
    }

    /// Puts what still holds beside this computer's own.
    pub fn add_to(&self, snapshot: &mut UsageSnapshot) {
        snapshot.computer.clone_from(&self.computer);
        let now = snapshot.as_of_ms;
        let mut readings = self.readings.clone();
        for reading in &mut readings {
            (reading.limits).retain(|limit| limit.resets_at_ms.is_none_or(|resets| resets > now));
        }
        readings.retain(|reading| !reading.limits.is_empty());
        // Before what each one's omp says of the same login.
        snapshot.agy_elsewhere.splice(0..0, readings);
    }
}

/// One card's login.
struct Login {
    computers: Vec<String>,
    /// Those whose agy itself read it.
    agy_of: Vec<String>,
    harnesses: Vec<String>,
    limits: Vec<LimitWindow>,
}

/// One card for each Antigravity login, with the computers that read it, this
/// one's first.
pub fn logins(snapshot: &UsageSnapshot) -> Vec<(Vec<String>, AgyUsage)> {
    let here = &snapshot.agy;
    let mut logins = Vec::new();
    if !here.tiers.is_empty() {
        logins.push(Login {
            computers: vec![snapshot.computer.clone()],
            agy_of: Vec::new(),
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
        let at = card_of(&logins, reading).unwrap_or_else(|| {
            logins.push(Login {
                computers: Vec::new(),
                agy_of: Vec::new(),
                harnesses: Vec::new(),
                limits: limits.clone(),
            });
            logins.len() - 1
        });
        let login = &mut logins[at];
        if !login.computers.contains(computer) {
            login.computers.push(computer.clone());
        }
        if harness == ANTIGRAVITY {
            login.agy_of.push(computer.clone());
        }
        add_harness(&mut login.harnesses, harness);
        // The same pools under other names, when no window is in common.
        if one_login(&login.limits, limits).is_some() {
            merge(&mut login.limits, limits);
        }
    }
    logins
        .into_iter()
        .map(|login| {
            let agy = agy_from_limits(login.limits, login.harnesses);
            (login.computers, agy)
        })
        .collect()
}

/// The card a reading belongs to: that of its computer's agy, unless a window
/// says otherwise, else the only one with its windows.
fn card_of(logins: &[Login], reading: &AgyReading) -> Option<usize> {
    let fits = |login: &Login| one_login(&login.limits, &reading.limits);
    let its = |login: &Login| login.agy_of.contains(&reading.computer);
    if let Some(at) = (logins.iter()).position(|login| its(login) && fits(login) != Some(false)) {
        return Some(at);
    }
    let mut same = (0..logins.len()).filter(|at| fits(&logins[*at]) == Some(true));
    let only = same.next();
    only.filter(|_| same.next().is_none())
}

/// Whether two readings can be one login's; none with no window in common.
fn one_login(a: &[LimitWindow], b: &[LimitWindow]) -> Option<bool> {
    let pairs = a.iter().flat_map(|x| b.iter().map(move |y| (x, y)));
    pairs
        .filter(|(x, y)| same_window(x, y))
        .map(|(x, y)| !differ(x, y))
        .reduce(|all, one| all && one)
}

fn same_window(a: &LimitWindow, b: &LimitWindow) -> bool {
    a.scope == b.scope
        && a.window_minutes == b.window_minutes
        && (a.window_minutes.is_some() || a.name == b.name)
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

/// Use only grows in a window, and two clocks may differ: the higher reading
/// stands, whenever it was read, but one that knows its window's end before
/// one that doesn't.
fn merge(limits: &mut Vec<LimitWindow>, readings: &[LimitWindow]) {
    let rank = |limit: &LimitWindow| (limit.resets_at_ms.is_some(), limit.used_percent);
    for reading in readings {
        match limits.iter_mut().find(|known| same_window(known, reading)) {
            Some(known) if rank(reading) > rank(known) => *known = reading.clone(),
            Some(_) => {}
            None => limits.push(reading.clone()),
        }
    }
}
