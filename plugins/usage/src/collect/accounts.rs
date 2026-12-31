//! Account identity matching, deterministic grouping, and cache merging for usage snapshots.

use super::caches::{merge_limits, parse_limits, read_omp_limits};
use super::{agy_from_limits, email_of};
use crate::model::{
    AccountKey, AccountSource, ClaudeAccount, LimitWindow, OmpAccount, UsageSnapshot,
};
use serde_json::Value;
use std::path::Path;

pub(super) fn add_harness(harnesses: &mut Vec<String>, name: &str) {
    if !harnesses.iter().any(|h| h == name) {
        harnesses.push(name.to_owned());
    }
    harnesses.sort_by_key(|h| match h.as_str() {
        "Claude Code" => (0, h.clone()),
        "Antigravity" => (1, h.clone()),
        "Codex" => (2, h.clone()),
        "omp" => (3, h.clone()),
        _ => (4, h.clone()),
    });
}

fn plan_tokens(plan: &str) -> Vec<String> {
    plan.split_whitespace()
        .map(|w| w.to_ascii_lowercase())
        .collect()
}

fn plans_compatible(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return true;
    };
    let ta = plan_tokens(a);
    let tb = plan_tokens(b);
    if ta.is_empty() || tb.is_empty() || ta == tb {
        return true;
    }
    // `"max"` (as omp reports) matches `"max 20x"` or `"max 5x"` (as Claude Code reports),
    // whereas `"max 5x"` and `"max 20x"` or `"pro"` and `"max"` do not match.
    ta.first() == tb.first() && (ta.len() == 1 || tb.len() == 1)
}

pub(super) fn merge_plan(target: &mut Option<String>, incoming: Option<String>) {
    let Some(inc) = incoming.filter(|s| !s.trim().is_empty()) else {
        return;
    };
    match target {
        None => *target = Some(inc),
        Some(cur) => {
            if plan_tokens(&inc).len() > plan_tokens(cur).len()
                && plans_compatible(Some(cur), Some(&inc))
            {
                *cur = inc;
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct AccountReading {
    pub(super) source: AccountSource,
    pub(super) person_label: Option<String>,
    pub(super) plan: Option<String>,
    pub(super) harnesses: Vec<String>,
    pub(super) account_key: AccountKey,
    pub(super) email: Option<String>,
    pub(super) limits: Vec<LimitWindow>,
}

/// Checks whether two limit sets share a non-scoped window whose reset times match.
/// Returns `Some(true)` if they match, `Some(false)` if they conflict, `None` if no common window has reset times.
fn reset_times_match(a: &[LimitWindow], b: &[LimitWindow]) -> Option<bool> {
    const SLACK_MS: i64 = 60_000;
    const CADENCE_MINUTES: u64 = 24 * 60;
    let windows = |limits: &[LimitWindow]| -> Vec<(u64, i64)> {
        limits
            .iter()
            .filter(|l| l.scope.is_none())
            .filter_map(|l| Some((l.window_minutes?, l.resets_at_ms?)))
            .collect()
    };
    let bw = windows(b);
    let (mins, ra, rb) = windows(a)
        .into_iter()
        .filter_map(|(mins, ra)| {
            let (_, rb) = bw.iter().find(|(mb, _)| *mb == mins)?;
            Some((mins, ra, *rb))
        })
        .max_by_key(|&(mins, _, _)| mins)?;
    let apart = (ra - rb).abs();
    let off = if mins >= CADENCE_MINUTES {
        let window = (mins as i64) * 60_000;
        (apart % window).min(window - apart % window)
    } else {
        apart
    };
    Some(off <= SLACK_MS)
}

fn plans_equal_non_empty(a: Option<&str>, b: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    let ta = plan_tokens(a);
    let tb = plan_tokens(b);
    !ta.is_empty() && ta == tb
}

pub(super) fn same_account(a: &AccountReading, b: &AccountReading) -> bool {
    if a.source != b.source || a.person_label != b.person_label {
        return false;
    }
    // The coordinator has one Claude login, whichever computer read it.
    if a.source == AccountSource::Coordinator {
        return true;
    }
    if let Some(same) = a.account_key.same(&b.account_key) {
        return same;
    }
    if !plans_compatible(a.plan.as_deref(), b.plan.as_deref()) {
        return false;
    }
    match reset_times_match(&a.limits, &b.limits) {
        Some(matched) => matched,
        None => {
            (a.limits.is_empty() && b.limits.is_empty())
                || plans_equal_non_empty(a.plan.as_deref(), b.plan.as_deref())
        }
    }
}

fn sort_claude_accounts(accounts: &mut [ClaudeAccount]) {
    accounts.sort_by_key(|a| match a.source {
        AccountSource::Own => 0,
        AccountSource::Coordinator => 1,
        AccountSource::Person => 2,
    });
}

fn merge_into_claude_account(acc: &mut ClaudeAccount, reading: AccountReading) {
    merge_plan(&mut acc.plan, reading.plan);
    for harness in reading.harnesses {
        add_harness(&mut acc.harnesses, &harness);
    }
    if acc.account_key.account_hash.is_none() {
        acc.account_key.account_hash = reading.account_key.account_hash;
    }
    if acc.account_key.org_hash.is_none() {
        acc.account_key.org_hash = reading.account_key.org_hash;
    }
    acc.email = acc.email.take().or(reading.email);
    merge_limits(&mut acc.limits, reading.limits);
}

fn claude_as_reading(acc: &ClaudeAccount) -> AccountReading {
    AccountReading {
        source: acc.source,
        person_label: acc.person.clone(),
        plan: acc.plan.clone(),
        harnesses: acc.harnesses.clone(),
        account_key: acc.account_key,
        email: acc.email.clone(),
        limits: acc.limits.clone(),
    }
}

fn merge_claude_reading(accounts: &mut Vec<ClaudeAccount>, reading: AccountReading) {
    if let Some(existing) = accounts
        .iter_mut()
        .find(|acc| same_account(&claude_as_reading(acc), &reading))
    {
        merge_into_claude_account(existing, reading);
        return;
    }
    let mut harnesses = Vec::new();
    for h in reading.harnesses {
        add_harness(&mut harnesses, &h);
    }
    accounts.push(ClaudeAccount {
        source: reading.source,
        person: reading.person_label,
        plan: reading.plan,
        harnesses,
        account_key: reading.account_key,
        email: reading.email,
        limits: reading.limits,
    });
    sort_claude_accounts(accounts);
}

/// Whether two cards are one subscription, whoever's login each was read as:
/// their accounts tell, else their windows' ends. Where neither does, this
/// computer's login and the coordinator's are taken for one.
fn one_subscription(a: &ClaudeAccount, b: &ClaudeAccount) -> bool {
    if let Some(same) = a.account_key.same(&b.account_key) {
        return same;
    }
    let owners = |acc: &ClaudeAccount| acc.source != AccountSource::Person;
    plans_compatible(a.plan.as_deref(), b.plan.as_deref())
        && reset_times_match(&a.limits, &b.limits)
            .unwrap_or(a.source != b.source && owners(a) && owners(b))
}

/// Leaves one card for each subscription.
fn merge_one_subscription(accounts: &mut Vec<ClaudeAccount>) {
    let mut at = 0;
    while at < accounts.len() {
        let same = |other: &usize| one_subscription(&accounts[at], &accounts[*other]);
        match (at + 1..accounts.len()).find(same) {
            Some(other) => {
                let other = accounts.remove(other);
                merge_into_claude_account(&mut accounts[at], claude_as_reading(&other));
            }
            None => at += 1,
        }
    }
}

#[derive(Eq, PartialEq, Ord, PartialOrd)]
struct ReadingOrder {
    source_rank: u8,
    person_label: Option<String>,
    missing_account_hash: bool,
    account_hash: Option<u128>,
    missing_org_hash: bool,
    org_hash: Option<u128>,
    missing_plan: bool,
    plan: Vec<String>,
    no_limits: bool,
    limits: Vec<(Option<u64>, Option<i64>, String)>,
    harnesses: Vec<String>,
}

fn reading_sort_key(reading: &AccountReading) -> ReadingOrder {
    let source_rank = match reading.source {
        AccountSource::Own => 0,
        AccountSource::Coordinator => 1,
        AccountSource::Person => 2,
    };
    let plan = reading
        .plan
        .as_deref()
        .map(plan_tokens)
        .filter(|tokens| !tokens.is_empty());
    let mut limits: Vec<_> = reading
        .limits
        .iter()
        .map(|l| (l.window_minutes, l.resets_at_ms, l.name.clone()))
        .collect();
    limits.sort();
    let mut harnesses = reading.harnesses.clone();
    harnesses.sort();
    ReadingOrder {
        source_rank,
        person_label: reading.person_label.clone(),
        missing_account_hash: reading.account_key.account_hash.is_none(),
        account_hash: reading.account_key.account_hash,
        missing_org_hash: reading.account_key.org_hash.is_none(),
        org_hash: reading.account_key.org_hash,
        missing_plan: plan.is_none(),
        plan: plan.unwrap_or_default(),
        no_limits: reading.limits.is_empty(),
        limits,
        harnesses,
    }
}

pub(super) fn group_claude_accounts(mut readings: Vec<AccountReading>) -> Vec<ClaudeAccount> {
    // Sort by (account_key, plan) so grouping is independent of agent order.
    readings.sort_by_key(reading_sort_key);
    let mut accounts = Vec::new();
    for reading in readings {
        merge_claude_reading(&mut accounts, reading);
    }
    accounts
}

pub(super) fn merge_standalone_omp(accounts: &mut Vec<OmpAccount>, incoming: OmpAccount) {
    if let Some(existing) = accounts
        .iter_mut()
        .find(|acc| acc.provider.eq_ignore_ascii_case(&incoming.provider))
    {
        merge_plan(&mut existing.plan, incoming.plan);
        existing.as_of_ms = existing.as_of_ms.max(incoming.as_of_ms);
        for h in incoming.harnesses {
            add_harness(&mut existing.harnesses, &h);
        }
        merge_limits(&mut existing.limits, incoming.limits);
    } else {
        accounts.push(incoming);
    }
}

fn merge_omp_anthropic(
    accounts: &mut Vec<ClaudeAccount>,
    acc: OmpAccount,
    default_claude_source: AccountSource,
    host_omp_claude_source: Option<AccountSource>,
) {
    if let Some(hash) = acc.account_key.account_hash
        && let Some(existing) = accounts
            .iter_mut()
            .find(|a| a.account_key.account_hash == Some(hash))
    {
        merge_into_claude_account(
            existing,
            AccountReading {
                source: existing.source,
                person_label: None,
                plan: acc.plan,
                harnesses: acc.harnesses,
                account_key: acc.account_key,
                email: None,
                limits: acc.limits,
            },
        );
        return;
    }

    // If omp-limits.json did not explicitly tag a source, check whether its reset
    // windows uniquely identify one existing non-person Claude account (e.g. Coordinator vs Owner).
    if acc.source.is_none() {
        let mut matches = accounts.iter().enumerate().filter(|(_, existing)| {
            existing.source != AccountSource::Person
                && plans_compatible(existing.plan.as_deref(), acc.plan.as_deref())
                && reset_times_match(&existing.limits, &acc.limits) == Some(true)
        });
        if let (Some((idx, _)), None) = (matches.next(), matches.next()) {
            let source = accounts[idx].source;
            merge_into_claude_account(
                &mut accounts[idx],
                AccountReading {
                    source,
                    person_label: None,
                    plan: acc.plan,
                    harnesses: acc.harnesses,
                    account_key: acc.account_key,
                    email: None,
                    limits: acc.limits,
                },
            );
            return;
        }
    }

    let source = acc
        .source
        .or(host_omp_claude_source)
        .unwrap_or(default_claude_source);
    merge_claude_reading(
        accounts,
        AccountReading {
            source,
            person_label: None,
            plan: acc.plan,
            harnesses: acc.harnesses,
            account_key: acc.account_key,
            email: None,
            limits: acc.limits,
        },
    );
}

/// Merges what the local `.claude.json` files (`signed_in`) and `omp-limits.json` say, and what the proxies
/// heard (`claude_sources`), into `snapshot`: one card for each subscription.
pub fn merge_local_caches(
    snapshot: &mut UsageSnapshot,
    signed_in: Vec<ClaudeAccount>,
    state_dir: &Path,
    default_claude_source: AccountSource,
    host_omp_claude_source: Option<AccountSource>,
    claude_sources: &Value,
    now_ms: i64,
) {
    let heard = |source, side: &str| {
        let said = &claude_sources[side];
        let mark = |name: &str| u128::from_str_radix(said[name].as_str()?, 16).ok();
        AccountReading {
            source,
            person_label: None,
            plan: None,
            harnesses: Vec::new(),
            account_key: AccountKey {
                account_hash: mark("account"),
                org_hash: mark("organization"),
            },
            email: email_of(said),
            limits: parse_limits(&said["limits"], now_ms),
        }
    };
    let accounts = &mut snapshot.claude_accounts;
    let coordinator = heard(AccountSource::Coordinator, "coordinator");
    // Its account counts without limits too, on a card there already is.
    let known = |acc: &ClaudeAccount| acc.source == AccountSource::Coordinator;
    if !coordinator.limits.is_empty() || accounts.iter().any(known) {
        merge_claude_reading(accounts, coordinator);
    }
    let mut own = heard(AccountSource::Own, "own");
    // A login synced from another computer isn't the one `claude` uses here.
    if claude_sources["own"]["synced"] == "follower" {
        own.limits.clear();
    }
    for loc in signed_in {
        let mut reading = claude_as_reading(&loc);
        if own.account_key.same(&reading.account_key) != Some(false) {
            merge_limits(&mut reading.limits, std::mem::take(&mut own.limits));
        }
        // Signed in once is no use: a login gets a card for an agent on it or a limit.
        let used = |acc: &ClaudeAccount| {
            acc.account_key.same(&reading.account_key) == Some(true)
                || same_account(&claude_as_reading(acc), &reading)
        };
        if !reading.limits.is_empty() || accounts.iter().any(used) {
            merge_claude_reading(accounts, reading);
        }
    }
    if !own.limits.is_empty() {
        merge_claude_reading(accounts, own);
    }

    let omp = read_omp_limits(&state_dir.join("omp-limits.json"), now_ms);
    merge_omp_accounts(snapshot, omp, default_claude_source, host_omp_claude_source);
    merge_one_subscription(&mut snapshot.claude_accounts);
}

/// Routes parsed `omp-limits.json` entries into the matching login cards.
pub fn merge_omp_accounts(
    snapshot: &mut UsageSnapshot,
    omp: Vec<OmpAccount>,
    default_claude_source: AccountSource,
    host_omp_claude_source: Option<AccountSource>,
) {
    for acc in omp {
        let provider_lc = acc.provider.trim().to_ascii_lowercase();
        match provider_lc.as_str() {
            "anthropic" | "claude" => {
                merge_omp_anthropic(
                    &mut snapshot.claude_accounts,
                    acc,
                    default_claude_source,
                    host_omp_claude_source,
                );
            }
            "openai-codex" | "codex" => {
                merge_plan(&mut snapshot.codex.plan, acc.plan);
                merge_limits(&mut snapshot.codex.limits, acc.limits);
                add_harness(&mut snapshot.codex.harnesses, "omp");
            }
            "google-antigravity" => {
                add_harness(&mut snapshot.agy.harnesses, "omp");
                if snapshot.agy.tiers.is_empty() && !acc.limits.is_empty() {
                    let from_omp = agy_from_limits(acc.limits, snapshot.agy.harnesses.clone());
                    snapshot.agy.state = from_omp.state;
                    snapshot.agy.as_of_ms = snapshot.agy.as_of_ms.max(from_omp.as_of_ms);
                    snapshot.agy.tiers = from_omp.tiers;
                } else {
                    for lim in acc.limits {
                        if let Some(tier) = snapshot
                            .agy
                            .tiers
                            .iter_mut()
                            .find(|t| lim.scope.as_deref() == Some(t.name.as_str()))
                        {
                            merge_limits(&mut tier.limits, vec![lim]);
                        }
                    }
                }
            }
            _ => merge_standalone_omp(&mut snapshot.omp_accounts, acc),
        }
    }
}
