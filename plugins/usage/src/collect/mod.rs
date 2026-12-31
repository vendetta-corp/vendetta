//! Data collection for the Usage plugin: reads worker state (`harnesses`,
//! `harness_call`, `list_agents`, `agent_info` for distinct login probes, and
//! `people_overview` only when a login belongs to a person) alongside local
//! non-secret caches (`.claude.json`, `omp-limits.json`). Never reads, stores,
//! or prints tokens, credentials, or prompts; a login's email goes to the cards alone.

mod accounts;
mod agy;
mod caches;
#[cfg(test)]
mod tests;

pub use accounts::merge_local_caches;
pub use agy::{Elsewhere, logins as agy_logins};
pub use caches::read_claude_local;

use crate::format;
use crate::model::{
    AccountKey, AccountSource, AgyReading, AgyTier, AgyUsage, CodexUsage, LimitWindow, OmpAccount,
    SourceState, UsageSnapshot,
};
use accounts::{
    AccountReading, add_harness, group_claude_accounts, merge_plan, merge_standalone_omp,
};
use caches::{merge_limits, parse_limits};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    time::{Duration, Instant},
};
use vendetta_protocol::relayed::account_mark;
use vendetta_protocol_rt::Client;

const CALL_TIMEOUT: Duration = Duration::from_secs(5);
const INFO_CALL_TIMEOUT: Duration = Duration::from_secs(4);
const INFO_BUDGET: Duration = Duration::from_secs(12);
const MAX_LOGIN_PROBES: usize = 12;

/// Which worker data sources to re-read on a wake or backstop tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CollectScope {
    pub agents: bool,
    pub people: bool,
    pub harnesses: bool,
    pub agy_quota: bool,
}

impl CollectScope {
    pub const fn all() -> Self {
        Self {
            agents: true,
            people: true,
            harnesses: true,
            agy_quota: true,
        }
    }

    pub fn any(self) -> bool {
        self.agents || self.people || self.harnesses || self.agy_quota
    }

    pub fn merge(&mut self, other: Self) {
        self.agents |= other.agents;
        self.people |= other.people;
        self.harnesses |= other.harnesses;
        self.agy_quota |= other.agy_quota;
    }
}

/// Cached worker responses across wakes so each source refreshes only on its
/// own events or the backstop timer.
#[derive(Default)]
pub struct CollectorState {
    live_info: HashMap<String, Value>,
    agents_json: Value,
    people_overview: Option<Value>,
    pub agy_running: bool,
    pub agy_limits: Vec<LimitWindow>,
    agy_email: Option<String>,
    pub default_claude_source: Option<AccountSource>,
    /// What the proxies heard of their Claude logins' limits (`claude_login`'s `sources`).
    claude_sources: Value,
}

/// One-line sanitized string bounded to `max` chars.
fn one_line(text: &str, max: usize) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.chars().take(max).collect())
}

/// The email a login's reading names.
fn email_of(reading: &Value) -> Option<String> {
    one_line(reading["email"].as_str()?, 254)
}

fn agy_from_limits(limits: Vec<LimitWindow>, harnesses: Vec<String>) -> AgyUsage {
    if limits.is_empty() {
        return AgyUsage::default();
    }
    let as_of = limits.iter().filter_map(|l| l.as_of_ms).max();
    let mut by_scope: BTreeMap<String, Vec<LimitWindow>> = BTreeMap::new();
    for lim in limits {
        let tier = lim
            .scope
            .clone()
            .unwrap_or_else(|| "Antigravity".to_owned());
        by_scope.entry(tier).or_default().push(lim);
    }
    AgyUsage {
        state: SourceState::Ready,
        as_of_ms: as_of,
        note: None,
        email: None,
        harnesses,
        tiers: by_scope
            .into_iter()
            .map(|(name, limits)| AgyTier {
                name,
                models: None,
                limits,
            })
            .collect(),
    }
}

/// The other computer an agent runs on.
fn computer_of(entry: &Value) -> Option<&str> {
    entry["worker"].as_str().filter(|name| !name.is_empty())
}

fn in_sandbox(entry: &Value) -> bool {
    entry["sandbox"]["name"]
        .as_str()
        .or_else(|| entry["sandbox"].as_str())
        .is_some_and(|name| !name.is_empty())
}

fn info_cache_key<'a>(conv_key: &'a str, live_id: Option<&'a str>) -> &'a str {
    if !conv_key.is_empty() {
        conv_key
    } else {
        live_id.unwrap_or_default()
    }
}

fn has_person_agent(agents_json: &Value) -> bool {
    agents_json["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|entry| {
            entry["person"].as_str().is_some_and(|s| !s.is_empty())
                && matches!(
                    entry["provider"].as_str(),
                    Some("claude" | "codex" | "omp" | "agy")
                )
        })
}

/// Collects a snapshot using the worker control client, reading each source
/// only when its scope flag is set, and reusing cached data otherwise.
pub fn collect(
    client: &Client,
    state: &mut CollectorState,
    scope: CollectScope,
    now_ms: i64,
) -> UsageSnapshot {
    if scope.harnesses
        && let Ok(listed) = client.call_timeout("harnesses", json!({}), CALL_TIMEOUT)
    {
        state.agy_running = listed["harnesses"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|h| h["id"] == "agy" && h["running"] == true);
        if !state.agy_running {
            state.agy_limits.clear();
        }
    }
    if scope.agents
        && let Ok(v) = client.call_timeout("list_agents", json!({}), CALL_TIMEOUT)
    {
        state.agents_json = v;
    }
    let needs_people = has_person_agent(&state.agents_json);
    if !needs_people {
        state.people_overview = None;
    } else if (scope.people || state.people_overview.is_none())
        && let Ok(v) = client.call_timeout("people_overview", json!({}), CALL_TIMEOUT)
    {
        state.people_overview = Some(v);
    }
    if (scope.agents || scope.harnesses || state.default_claude_source.is_none())
        && let Ok(status) = client.call_timeout("claude_login", json!({}), CALL_TIMEOUT)
    {
        state.default_claude_source = match status["default"]["login"].as_str() {
            Some("coordinator") => Some(AccountSource::Coordinator),
            Some("own") => Some(AccountSource::Own),
            _ => state.default_claude_source,
        };
        state.claude_sources = status["sources"].clone();
    }
    if state.agy_running
        && (scope.agy_quota || scope.harnesses || scope.agents)
        && let Ok(answer) = client.call_timeout(
            "harness_call",
            json!({
                "harness": "agy",
                "request": {
                    "method": "live_limits",
                    "params": {"current": {"plan": null, "limits": []}, "config": null, "readings": []}
                }
            }),
            CALL_TIMEOUT,
        )
    {
        state.agy_limits = parse_limits(&answer["limits"], now_ms);
        state.agy_email = email_of(&answer);
    }
    state
        .agy_limits
        .retain(|l| l.resets_at_ms.is_none_or(|r| r > now_ms));

    let mut next_live_info = HashMap::new();
    let agy_harnesses = if state.agy_limits.is_empty() {
        Vec::new()
    } else {
        vec!["Antigravity".to_owned()]
    };
    let mut agy = agy_from_limits(state.agy_limits.clone(), agy_harnesses);
    agy.email = state.agy_email.clone().filter(|_| !agy.tiers.is_empty());
    let (mut snapshot, host_omp_claude_source) = {
        let agents_json = &state.agents_json;
        let people_overview = state.people_overview.as_ref();
        let live_info = &state.live_info;
        assemble_inner(
            agents_json,
            people_overview,
            agy,
            |conv_key, live_id| {
                if !scope.agents {
                    let cache_key = info_cache_key(conv_key, live_id);
                    return live_info.get(cache_key).cloned();
                }
                let params = match live_id {
                    Some(id) if !id.is_empty() => json!({"id": id}),
                    _ if !conv_key.is_empty() => json!({"conversation_key": conv_key}),
                    _ => return None,
                };
                let value = client
                    .call_timeout("agent_info", params, INFO_CALL_TIMEOUT)
                    .ok()?;
                let cache_key = info_cache_key(conv_key, live_id);
                if !cache_key.is_empty() {
                    next_live_info.insert(cache_key.to_owned(), value.clone());
                }
                Some(value)
            },
            now_ms,
        )
    };
    if scope.agents {
        state.live_info = next_live_info;
    }

    // Local non-secret cache fallbacks merged into the same login cards.
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let state_dir = vendetta_protocol_rt::state_directory();
    merge_local_caches(
        &mut snapshot,
        read_claude_local(home.as_deref(), claude_dir.as_deref(), now_ms),
        &state_dir,
        state.default_claude_source.unwrap_or(AccountSource::Own),
        host_omp_claude_source,
        &state.claude_sources,
        now_ms,
    );

    snapshot
}

/// Pure assembly of [`UsageSnapshot`] from live agents + `agy` state, testable without sockets.
#[cfg(test)]
pub fn assemble(
    agents_json: &Value,
    people_overview: Option<&Value>,
    agy: AgyUsage,
    fetch_info: impl FnMut(&str, Option<&str>) -> Option<Value>,
    now_ms: i64,
) -> UsageSnapshot {
    assemble_inner(agents_json, people_overview, agy, fetch_info, now_ms).0
}

fn assemble_inner(
    agents_json: &Value,
    people_overview: Option<&Value>,
    mut agy: AgyUsage,
    mut fetch_info: impl FnMut(&str, Option<&str>) -> Option<Value>,
    now_ms: i64,
) -> (UsageSnapshot, Option<AccountSource>) {
    let people_names = person_display_names(people_overview);
    let live_entries = agents_json["agents"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();

    // Probe at most one live agent per distinct (provider, person, sandbox, worker)
    // so we read coordinator/person logins and Codex rollouts without calling
    // `agent_info` on every open agent.
    type ProbeKey = (String, Option<String>, Option<String>, Option<String>);
    let mut seen_probes: BTreeSet<ProbeKey> = BTreeSet::new();
    let mut probes: Vec<(&Value, String, Option<String>)> = Vec::new();
    for entry in live_entries {
        let provider = entry["provider"].as_str().unwrap_or_default();
        if !matches!(provider, "claude" | "codex" | "omp" | "agy") {
            continue;
        }
        // Another computer's limits are asked of it (`Elsewhere`).
        if provider == "agy" && (!agy.tiers.is_empty() || computer_of(entry).is_some()) {
            continue;
        }
        // The proxies tell the limits of the logins Claude has in a sandbox.
        if provider == "claude" && in_sandbox(entry) {
            continue;
        }
        let person = entry["person"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let sandbox = entry["sandbox"]["name"]
            .as_str()
            .or_else(|| entry["sandbox"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let worker = entry["worker"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        if !seen_probes.insert((provider.to_owned(), person, sandbox, worker)) {
            continue;
        }
        let conv_key = entry["conversation_key"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let live_id = entry["id"].as_str().map(str::to_owned);
        probes.push((entry, conv_key, live_id));
    }

    let started = Instant::now();
    let mut claude_readings: Vec<AccountReading> = Vec::new();
    let mut codex = CodexUsage::default();
    let mut agy_fallback_limits: Vec<LimitWindow> = Vec::new();
    let mut agy_elsewhere: Vec<AgyReading> = Vec::new();
    let mut omp_accounts: Vec<OmpAccount> = Vec::new();
    let mut host_omp_claude_source: Option<AccountSource> = None;

    for (entry, conv_key, live_id) in probes.into_iter().take(MAX_LOGIN_PROBES) {
        let Some(info) = (started.elapsed() < INFO_BUDGET)
            .then(|| fetch_info(&conv_key, live_id.as_deref()))
            .flatten()
        else {
            continue;
        };

        let provider = entry["provider"].as_str().unwrap_or_default();
        let person = entry["person"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let has_sandbox = in_sandbox(entry);
        let has_worker = entry["worker"].as_str().is_some_and(|s| !s.is_empty());
        let limits = parse_limits(&info["limits"], now_ms);
        let plan = info["plan"].as_str().and_then(|p| one_line(p, 64));
        let vendor = info["model"]["provider"].as_str().unwrap_or_default();
        let account_key = account_key_from_value(&info);

        if provider == "omp"
            && person.is_none()
            && !has_sandbox
            && !has_worker
            && let Some(src) = login_source_for(&info, "claude")
        {
            host_omp_claude_source = Some(account_source_from_str(&src));
        }

        let login_provider = if provider == "omp" {
            omp_login_provider(vendor)
        } else {
            provider
        };
        let login_source = login_source_for(&info, login_provider);

        let is_claude = provider == "claude"
            || (provider == "omp"
                && matches!(vendor.to_ascii_lowercase().as_str(), "anthropic" | "claude"));
        let is_codex = provider == "codex"
            || (provider == "omp"
                && matches!(
                    vendor.to_ascii_lowercase().as_str(),
                    "openai-codex" | "codex"
                ));
        let is_agy = provider == "agy"
            || (provider == "omp" && vendor.eq_ignore_ascii_case("google-antigravity"));

        if is_claude && (!limits.is_empty() || plan.is_some()) {
            // The coordinator's login is one, whoever's agent is on it.
            let source = if login_source.as_deref() == Some("coordinator") {
                AccountSource::Coordinator
            } else if person.is_some() {
                AccountSource::Person
            } else {
                AccountSource::Own
            };
            let owner_label = person
                .as_deref()
                .filter(|_| source == AccountSource::Person)
                .map(|p| people_names.get(p).map_or(p, String::as_str).to_owned());
            let harness = if provider == "omp" {
                "omp"
            } else {
                "Claude Code"
            };
            claude_readings.push(AccountReading {
                source,
                person_label: owner_label,
                plan,
                harnesses: vec![harness.to_owned()],
                account_key,
                email: None,
                limits,
            });
        } else if is_codex && (!limits.is_empty() || plan.is_some()) {
            merge_plan(&mut codex.plan, plan);
            merge_limits(&mut codex.limits, limits);
            add_harness(
                &mut codex.harnesses,
                if provider == "omp" { "omp" } else { "Codex" },
            );
        } else if is_agy && let Some(computer) = computer_of(entry) {
            if !limits.is_empty() {
                agy_elsewhere.push(AgyReading {
                    computer: computer.to_owned(),
                    harness: "omp".to_owned(),
                    email: None,
                    limits,
                });
            }
        } else if is_agy && (!limits.is_empty() || plan.is_some()) {
            add_harness(
                &mut agy.harnesses,
                if provider == "omp" {
                    "omp"
                } else {
                    "Antigravity"
                },
            );
            if agy.tiers.is_empty() && !limits.is_empty() {
                merge_limits(&mut agy_fallback_limits, limits);
            }
        } else if provider == "omp" && !vendor.is_empty() && (!limits.is_empty() || plan.is_some())
        {
            let acc = OmpAccount {
                provider: vendor.to_owned(),
                label: format::provider_name(vendor),
                plan,
                as_of_ms: limits.iter().filter_map(|l| l.as_of_ms).max(),
                source: None,
                account_key,
                harnesses: vec!["omp".to_owned()],
                limits,
            };
            merge_standalone_omp(&mut omp_accounts, acc);
        }
    }

    if agy.tiers.is_empty() && !agy_fallback_limits.is_empty() {
        agy = agy_from_limits(agy_fallback_limits, agy.harnesses);
    }

    let claude_accounts = group_claude_accounts(claude_readings);

    (
        UsageSnapshot {
            as_of_ms: now_ms,
            claude_accounts,
            agy,
            agy_elsewhere,
            codex,
            omp_accounts,
        },
        host_omp_claude_source,
    )
}

fn hash_id(text: Option<&str>) -> Option<u128> {
    let text = text.filter(|s| !s.trim().is_empty())?;
    u128::from_str_radix(&account_mark(text), 16).ok()
}

fn account_key_from_value(value: &Value) -> AccountKey {
    AccountKey {
        account_hash: hash_id(
            value["account_id"]
                .as_str()
                .or_else(|| value["accountUuid"].as_str())
                .or_else(|| value["accountId"].as_str()),
        ),
        org_hash: hash_id(
            value["org_id"]
                .as_str()
                .or_else(|| value["organizationUuid"].as_str())
                .or_else(|| value["orgId"].as_str()),
        ),
    }
}

fn account_source_from_str(source: &str) -> AccountSource {
    match source.trim().to_ascii_lowercase().as_str() {
        "coordinator" => AccountSource::Coordinator,
        "person" => AccountSource::Person,
        _ => AccountSource::Own,
    }
}

fn omp_login_provider(vendor: &str) -> &'static str {
    let v = vendor.trim().to_ascii_lowercase();
    if matches!(v.as_str(), "anthropic" | "claude") {
        "claude"
    } else if matches!(v.as_str(), "openai-codex" | "codex") {
        "codex"
    } else if v.starts_with("google-") {
        "google"
    } else {
        "native"
    }
}

fn login_source_for(info: &Value, login_provider: &str) -> Option<String> {
    if let Some(arr) = info["logins"].as_array()
        && let Some(src) = arr
            .iter()
            .find(|l| l["provider"].as_str() == Some(login_provider))
            .and_then(|l| l["source"].as_str())
    {
        return Some(src.to_owned());
    }
    if info["login"]["provider"]
        .as_str()
        .is_none_or(|p| p == login_provider)
        && let Some(src) = info["login"]["source"].as_str()
    {
        return Some(src.to_owned());
    }
    info["logins"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|l| l["source"].as_str())
        .map(str::to_owned)
}

fn person_display_names(people_overview: Option<&Value>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(overview) = people_overview else {
        return map;
    };
    for person in overview["people"].as_array().into_iter().flatten() {
        let Some(name) = person["name"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let display = person["display_name"]
            .as_str()
            .and_then(|s| one_line(s, 64))
            .unwrap_or_else(|| name.to_owned());
        map.insert(name.to_owned(), display);
    }
    map
}
