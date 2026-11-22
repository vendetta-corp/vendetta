//! The admin's skills and MCP servers, shared one by one: nothing is shared
//! until the admin picks it for a person, for everyone, or for the admin's own
//! container projects. The exception to people having the admin's
//! capabilities by default.
//!
//! The `claude-proxy` plugin reads the admin's skills and servers and reports
//! their names, descriptions, and states (`share_items_report`); the picks
//! live in `shared-items.json`; each Claude proxy target carries what is
//! picked for it (`proxy_targets`), which the plugin delivers and
//! bridges. A definition (command, env, URL, headers) never reaches here.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

pub(crate) const PROVIDER: &str = "shared-tools";
/// The admin's own container projects, picked like a person.
pub(crate) const MACHINES: &str = "_machines";
const FILE: &str = "shared-items.json";
/// Report bounds: the admin may have many skills.
const MAX_ITEMS: usize = 2000;
/// How long a picked item may be missing before its picks go: an editor's
/// save that removes and writes again comes back well within it.
const GRACE: Duration = Duration::from_secs(60);
/// For tests: the grace, in seconds.
const GRACE_TEST_ENV: &str = "VENDETTA_SHARE_GRACE_TEST";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Skill,
    Mcp,
}

impl Kind {
    pub(super) fn parse(text: &str) -> Option<Self> {
        match text {
            "skill" | "skills" => Some(Self::Skill),
            "mcp" | "server" => Some(Self::Mcp),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Skill => "skill",
            Self::Mcp => "mcp",
        }
    }

    fn shown(self) -> &'static str {
        match self {
            Self::Skill => "Skill",
            Self::Mcp => "MCP server",
        }
    }
}

/// Names picked, by kind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Set {
    #[serde(default)]
    pub(super) skills: BTreeSet<String>,
    #[serde(default)]
    pub(super) mcp: BTreeSet<String>,
}

impl Set {
    fn of(&mut self, kind: Kind) -> &mut BTreeSet<String> {
        match kind {
            Kind::Skill => &mut self.skills,
            Kind::Mcp => &mut self.mcp,
        }
    }

    fn has(&self, kind: Kind, name: &str) -> bool {
        match kind {
            Kind::Skill => self.skills.contains(name),
            Kind::Mcp => self.mcp.contains(name),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.skills.is_empty() && self.mcp.is_empty()
    }
}

/// What the admin picked: for everyone, for each person, and for the
/// admin's own container projects.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Picks {
    #[serde(default)]
    pub(super) everyone: Set,
    #[serde(default)]
    pub(super) people: BTreeMap<String, Set>,
    #[serde(default)]
    pub(super) machines: Set,
}

fn path(state: &Path) -> PathBuf {
    state.join(FILE)
}

pub(super) fn load(state: &Path) -> Result<Picks> {
    match std::fs::read(path(state)) {
        Ok(raw) => serde_json::from_slice(&raw).context("Read shared-items.json"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Picks::default()),
        Err(error) => Err(error.into()),
    }
}

fn change(state: &Path, edit: impl FnOnce(&mut Picks)) -> Result<Picks> {
    vendetta_protocol::private_state_directory(state)?;
    let _lock = vendetta_protocol::lock_state_file(state, "shared-items.lock")?
        .context("Another change to the shared items is being saved; try again")?;
    let mut picks = load(state)?;
    edit(&mut picks);
    crate::people::instances::setup::write_replacing(
        &path(state),
        &format!("{}\n", serde_json::to_string_pretty(&picks)?),
        0o600,
    )?;
    Ok(picks)
}

/// The plugin's latest report: `{skills, mcp}`, each item `{id, name,
/// description?, transport?, source, state, reason?}`.
fn reports() -> &'static Mutex<Option<Value>> {
    static REPORT: OnceLock<Mutex<Option<Value>>> = OnceLock::new();
    REPORT.get_or_init(Mutex::default)
}

fn valid_item(item: &Value, kind: Kind) -> bool {
    let Some(fields) = item.as_object() else {
        return false;
    };
    let text = |key: &str, max: usize| item[key].as_str().is_some_and(|text| text.len() <= max);
    let known = fields.keys().all(|key| {
        matches!(
            (kind, key.as_str()),
            (_, "id" | "name" | "source" | "state" | "reason")
                | (Kind::Skill, "description")
                | (Kind::Mcp, "transport")
        )
    });
    known
        && text("id", 64)
        && item["id"] == item["name"]
        && text("source", 128)
        && match kind {
            Kind::Skill => matches!(item["state"].as_str(), Some("ok" | "refused")),
            // A server that would not start stays shared, to start once it can.
            Kind::Mcp => matches!(item["state"].as_str(), Some("ok" | "refused" | "failed")),
        }
        && (item["reason"].is_null() || text("reason", 400))
        && match kind {
            Kind::Skill => item["description"].is_null() || text("description", 1200),
            Kind::Mcp => matches!(item["transport"].as_str(), Some("stdio" | "http" | "sse")),
        }
}

/// The plugin's report, kept until the next. Returns whether it changed.
pub(crate) fn report(value: Value) -> Result<bool> {
    let valid = value.as_object().is_some_and(|map| map.len() == 2)
        && [(Kind::Skill, "skills"), (Kind::Mcp, "mcp")]
            .into_iter()
            .all(|(kind, key)| {
                value[key].as_array().is_some_and(|items| {
                    items.len() <= MAX_ITEMS && items.iter().all(|item| valid_item(item, kind))
                })
            });
    ensure!(
        valid,
        "share_items_report takes {{skills, mcp}} of names and states"
    );
    let mut kept = reports().lock().unwrap();
    let changed = kept.as_ref() != Some(&value);
    *kept = Some(value);
    Ok(changed)
}

/// The plugin ended: its report goes with it, and what was missing from it
/// is judged afresh from the next.
pub(crate) fn forget() -> bool {
    missing().lock().unwrap().clear();
    reports().lock().unwrap().take().is_some()
}

/// Picked items the plugin's report no longer has, and since when.
fn missing() -> &'static Mutex<BTreeMap<String, Instant>> {
    static MISSING: OnceLock<Mutex<BTreeMap<String, Instant>>> = OnceLock::new();
    MISSING.get_or_init(Mutex::default)
}

fn grace() -> Duration {
    std::env::var(GRACE_TEST_ENV)
        .ok()
        .and_then(|seconds| seconds.parse().ok())
        .map_or(GRACE, Duration::from_secs)
}

/// Every picked item's id, `kind:name`.
fn picked_ids(picks: &Picks) -> BTreeSet<String> {
    std::iter::once(&picks.everyone)
        .chain(picks.people.values())
        .chain(std::iter::once(&picks.machines))
        .flat_map(|set| {
            set.skills
                .iter()
                .map(|name| format!("skill:{name}"))
                .chain(set.mcp.iter().map(|name| format!("mcp:{name}")))
        })
        .collect()
}

/// Removes `gone` from every pick.
fn without(picks: &mut Picks, gone: &BTreeSet<String>) {
    for set in std::iter::once(&mut picks.everyone)
        .chain(picks.people.values_mut())
        .chain(std::iter::once(&mut picks.machines))
    {
        set.skills
            .retain(|name| !gone.contains(&format!("skill:{name}")));
        set.mcp
            .retain(|name| !gone.contains(&format!("mcp:{name}")));
    }
    picks.people.retain(|_, set| !set.is_empty());
}

/// Picks of items the admin deleted: one missing from the plugin's report
/// for [`GRACE`] is unpicked everywhere, so adding it again never shares
/// it again unasked. Nothing goes while the plugin has not reported.
/// Returns whether any pick went.
pub(super) fn prune() -> Result<bool> {
    let present: BTreeSet<String> = {
        let report = reports().lock().unwrap();
        let Some(report) = report.as_ref() else {
            return Ok(false);
        };
        [(Kind::Skill, "skills"), (Kind::Mcp, "mcp")]
            .into_iter()
            .flat_map(|(kind, key)| {
                report[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(move |item| item["name"].as_str())
                    .map(move |name| format!("{}:{name}", kind.name()))
            })
            .collect()
    };
    let state = vendetta_protocol::state_directory();
    let picked = picked_ids(&load(&state)?);
    let gone: BTreeSet<String> = {
        let mut missing = missing().lock().unwrap();
        missing.retain(|id, _| picked.contains(id) && !present.contains(id));
        let now = Instant::now();
        for id in picked.difference(&present) {
            missing.entry(id.clone()).or_insert(now);
        }
        let grace = grace();
        missing
            .iter()
            .filter(|(_, since)| since.elapsed() >= grace)
            .map(|(id, _)| id.clone())
            .collect()
    };
    if gone.is_empty() {
        return Ok(false);
    }
    change(&state, |picks| without(picks, &gone))?;
    let mut missing = missing().lock().unwrap();
    for id in &gone {
        missing.remove(id);
        eprintln!("Shared tools: {id} is gone from your skills and servers; it is unpicked");
    }
    Ok(true)
}

/// The plugin's latest report of `skills` or `mcp`; none while it has not
/// reported.
pub(crate) fn reported(key: &str) -> Option<Vec<Value>> {
    reports()
        .lock()
        .unwrap()
        .as_ref()
        .map(|report| report[key].as_array().cloned().unwrap_or_default())
}

/// Whether the clashes kept under `key` (a person, or `PERSON/MACHINE`)
/// name a `kind` (`skill` or `mcp`) item `name` of their own.
pub(crate) fn has_own(key: &str, kind: &str, name: &str) -> bool {
    let Some(kind) = Kind::parse(kind) else {
        return false;
    };
    clashes()
        .lock()
        .unwrap()
        .get(key)
        .is_some_and(|set| set.has(kind, name))
}

fn items(kind: Kind) -> Vec<Value> {
    let key = match kind {
        Kind::Skill => "skills",
        Kind::Mcp => "mcp",
    };
    reports()
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|report| report[key].as_array().cloned())
        .unwrap_or_default()
}

fn shareable(kind: Kind) -> BTreeSet<String> {
    items(kind)
        .into_iter()
        .filter(|item| matches!(item["state"].as_str(), Some("ok" | "failed")))
        .filter_map(|item| item["name"].as_str().map(str::to_owned))
        .collect()
}

/// Names a person's own skills or servers already use, as their worker
/// last said: theirs win, so these are left out for them.
fn clashes() -> &'static Mutex<BTreeMap<String, Set>> {
    static CLASHES: OnceLock<Mutex<BTreeMap<String, Set>>> = OnceLock::new();
    CLASHES.get_or_init(Mutex::default)
}

/// Returns whether it changed.
pub(super) fn set_clashes(person: &str, set: Set) -> bool {
    let mut known = clashes().lock().unwrap();
    known.insert(person.to_owned(), set.clone()) != Some(set)
}

/// The names picked for `person` (or [`MACHINES`]) that the plugin can
/// share now, without those clashing with their own.
pub(super) fn picked_for(person: &str) -> Set {
    let picks = load(&vendetta_protocol::state_directory()).unwrap_or_default();
    picked_from(&picks, person)
}

fn picked_from(picks: &Picks, person: &str) -> Set {
    let mut set = if person == MACHINES {
        picks.machines.clone()
    } else {
        let mut set = picks.people.get(person).cloned().unwrap_or_default();
        set.skills.extend(picks.everyone.skills.iter().cloned());
        set.mcp.extend(picks.everyone.mcp.iter().cloned());
        set
    };
    let (skills, servers) = (shareable(Kind::Skill), shareable(Kind::Mcp));
    set.skills.retain(|name| skills.contains(name));
    set.mcp.retain(|name| servers.contains(name));
    if let Some(theirs) = clashes().lock().unwrap().get(person) {
        set.skills.retain(|name| !theirs.skills.contains(name));
        set.mcp.retain(|name| !theirs.mcp.contains(name));
    }
    set
}

/// The clashes key of one machine of `person` (or of [`MACHINES`]).
pub(crate) fn machine_key(person: &str, machine: &str) -> String {
    format!("{person}/{machine}")
}

/// `set` without the names a machine has of its own, as it last said:
/// a machine's own skill or server wins, the only place a person has their own.
pub(super) fn without_machine_clashes(set: &Set, person: &str, machine: &str) -> Set {
    let mut set = set.clone();
    if let Some(theirs) = clashes().lock().unwrap().get(&machine_key(person, machine)) {
        set.skills.retain(|name| !theirs.skills.contains(name));
        set.mcp.retain(|name| !theirs.mcp.contains(name));
    }
    set
}

/// The machines of `person` (or [`MACHINES`]) that have their own `kind`
/// item named `name`.
fn machines_with_own(person: &str, kind: Kind, name: &str) -> Vec<String> {
    let prefix = format!("{person}/");
    clashes()
        .lock()
        .unwrap()
        .iter()
        .filter(|(key, set)| key.starts_with(&prefix) && set.has(kind, name))
        .map(|(key, _)| key[prefix.len()..].to_owned())
        .collect()
}

/// What is picked for `person` before their own clashes are left out: the
/// names their worker is asked whether they have their own of.
pub(super) fn requested_for(person: &str) -> Set {
    let picks = load(&vendetta_protocol::state_directory()).unwrap_or_default();
    if person == MACHINES {
        return picks.machines;
    }
    let mut set = picks.people.get(person).cloned().unwrap_or_default();
    set.skills.extend(picks.everyone.skills.iter().cloned());
    set.mcp.extend(picks.everyone.mcp.iter().cloned());
    set
}

fn item_id(id: &str) -> Result<(Kind, &str)> {
    let (kind, name) = id
        .split_once(':')
        .with_context(|| format!("unknown_item: {id} is not a shared item"))?;
    let kind = Kind::parse(kind).with_context(|| format!("unknown_item: {id}"))?;
    Ok((kind, name))
}

fn known(kind: Kind, name: &str) -> Result<()> {
    ensure!(
        items(kind).iter().any(|item| item["name"] == name),
        "unknown_item: {name} is not one of your {}s",
        kind.shown().to_lowercase()
    );
    Ok(())
}

/// Turns one item on or off for a person or [`MACHINES`]. An item no longer
/// shown can still be turned off.
pub(super) fn set(person: &str, id: &str, on: bool) -> Result<()> {
    let (kind, name) = item_id(id)?;
    if on {
        known(kind, name)?;
    }
    let person = person.to_owned();
    change(&vendetta_protocol::state_directory(), |picks| {
        let set = if person == MACHINES {
            &mut picks.machines
        } else {
            picks.people.entry(person).or_default()
        };
        if on {
            set.of(kind).insert(name.to_owned());
        } else {
            set.of(kind).remove(name);
        }
    })?;
    Ok(())
}

/// Turns one item on or off for everyone: current and future people.
pub(super) fn set_everyone(id: &str, on: bool) -> Result<()> {
    let (kind, name) = item_id(id)?;
    if on {
        known(kind, name)?;
    }
    change(&vendetta_protocol::state_directory(), |picks| {
        if on {
            picks.everyone.of(kind).insert(name.to_owned());
        } else {
            picks.everyone.of(kind).remove(name);
        }
    })?;
    Ok(())
}

/// `share_items`: what the admin has, with what is picked for everyone.
pub(crate) fn listing() -> Value {
    let picks = load(&vendetta_protocol::state_directory()).unwrap_or_default();
    let running = reports().lock().unwrap().is_some();
    json!({
        "plugin": if running { "running" } else { "unavailable" },
        "skills": items(Kind::Skill),
        "mcp": items(Kind::Mcp),
        "everyone": picks.everyone,
        "machines": picks.machines,
    })
}

/// What a person's worker last said about their sessions: how many predate
/// the latest MCP change shared with them, and how many reload when idle.
fn statuses() -> &'static Mutex<BTreeMap<String, Value>> {
    static STATUS: OnceLock<Mutex<BTreeMap<String, Value>>> = OnceLock::new();
    STATUS.get_or_init(Mutex::default)
}

pub(super) fn set_status(person: &str, status: Value) -> bool {
    statuses()
        .lock()
        .unwrap()
        .insert(person.to_owned(), status.clone())
        != Some(status)
}

/// The picker for a person (or [`MACHINES`]) as a provider the apps render
/// from data alone: one item per skill and server, each with its switch.
pub(crate) fn provider(person: &str) -> Value {
    let picks = load(&vendetta_protocol::state_directory()).unwrap_or_default();
    let running = reports().lock().unwrap().is_some();
    let own = if person == MACHINES {
        picks.machines.clone()
    } else {
        picks.people.get(person).cloned().unwrap_or_default()
    };
    let theirs = clashes()
        .lock()
        .unwrap()
        .get(person)
        .cloned()
        .unwrap_or_default();
    let in_use = crate::claude_proxy::mcp_in_use(person);
    let mut list = Vec::new();
    let mut on = 0;
    for kind in [Kind::Mcp, Kind::Skill] {
        for item in items(kind) {
            let Some(name) = item["name"].as_str() else {
                continue;
            };
            let everyone = person != MACHINES && picks.everyone.has(kind, name);
            let picked = own.has(kind, name) || everyone;
            let available = item["state"] == "ok";
            // Would not start: still shareable, shown as unavailable.
            let shareable = available || item["state"] == "failed";
            let status = if !available {
                "unavailable"
            } else if picked && theirs.has(kind, name) {
                "own"
            } else if picked {
                "shared"
            } else {
                "off"
            };
            if status == "shared" {
                on += 1;
            }
            let mut detail = if !available {
                item["reason"].clone()
            } else if status == "own" {
                json!("They have their own of this name, which wins")
            } else if kind == Kind::Mcp {
                json!("Runs as you: they can use it as you can")
            } else {
                item["description"].clone()
            };
            if status == "shared" && kind == Kind::Mcp {
                detail = with_sessions(detail, in_use.get(name).copied().unwrap_or(0));
            }
            if status == "shared" {
                let own = machines_with_own(person, kind, name);
                if !own.is_empty() {
                    let text = detail.as_str().unwrap_or_default();
                    let joined = own.join(", ");
                    detail = json!(if text.is_empty() {
                        format!("Their own wins in {joined}")
                    } else {
                        format!("{text} · their own wins in {joined}")
                    });
                }
            }
            let mut actions = Vec::new();
            if shareable || own.has(kind, name) {
                if everyone {
                    actions.push("unshare_all");
                } else {
                    actions.push(if own.has(kind, name) {
                        "unshare"
                    } else {
                        "share"
                    });
                    if person != MACHINES && shareable {
                        actions.push("share_all");
                    }
                }
            }
            list.push(json!({
                "id": format!("{}:{name}", kind.name()),
                "title": name,
                "subtitle": kind.shown(),
                "status": status,
                "detail": detail,
                "everyone": everyone,
                // Running conversations get a server only after a reload.
                "reload": kind == Kind::Mcp,
                "actions": actions,
            }));
        }
    }
    let status = statuses()
        .lock()
        .unwrap()
        .get(person)
        .cloned()
        .unwrap_or_default();
    let stale = status["stale"].as_u64().unwrap_or(0);
    let pending = status["pending"].as_u64().unwrap_or(0);
    let mut detail = if !running {
        "The Claude proxy plugin is not running".to_owned()
    } else if on == 0 {
        "Nothing shared. Pick each one to share it".to_owned()
    } else {
        format!("{on} shared")
    };
    if pending > 0 {
        detail.push_str(&format!(" · {pending} reload when idle"));
    } else if stale > 0 {
        detail.push_str(&format!(
            " · {stale} running conversation{} get new tools after a reload",
            if stale == 1 { "" } else { "s" }
        ));
    }
    json!({
        "id": PROVIDER,
        "name": "Skills and MCP servers",
        "description": "Yours, one by one: nothing is shared until you pick it",
        "icon": {"symbol": "box"},
        "origin": "admin",
        "state": {
            "status": if !running { "unavailable" } else if on > 0 { "shared" } else { "off" },
            "detail": detail,
        },
        "actions": if stale > 0 { json!(["reload"]) } else { json!([]) },
        "offers": [],
        "items": list,
    })
}

/// A shared server's detail with how many sessions use it now, if any.
fn with_sessions(detail: Value, sessions: u64) -> Value {
    if sessions == 0 {
        return detail;
    }
    json!(format!(
        "{} · in use by {sessions} session{}",
        detail.as_str().unwrap_or_default(),
        if sessions == 1 { "" } else { "s" }
    ))
}

/// A share call from the apps or the CLI: `{name, item, on}` or
/// `{name, item, everyone, on}`.
pub(crate) fn share_call(args: &Value) -> Result<Value> {
    let item = args["item"].as_str().context("item is required")?;
    let on = args["on"].as_bool().context("on is true or false")?;
    if args["everyone"].as_bool() == Some(true) {
        set_everyone(item, on)?;
    } else {
        let name = args["name"].as_str().context("name is required")?;
        ensure!(
            name == MACHINES || crate::people::instances::valid_name(name),
            "name is a person or {MACHINES}"
        );
        set(name, item, on)?;
    }
    Ok(json!({"item": item, "on": on}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_report() {
        report(json!({
            "skills": [
                {"id": "a", "name": "a", "description": "A", "source": "skills", "state": "ok", "reason": null},
                {"id": "leaky", "name": "leaky", "description": "", "source": "skills", "state": "refused", "reason": "leaky/x looks like it holds a secret"},
            ],
            "mcp": [{"id": "gate", "name": "gate", "transport": "stdio", "source": "user", "state": "ok", "reason": null}],
        }))
        .unwrap();
    }

    #[test]
    fn a_report_with_anything_beside_names_and_states_is_refused() {
        for bad in [
            json!({"skills": [], "mcp": [{"id": "g", "name": "g", "transport": "stdio", "source": "user", "state": "ok", "command": "/bin/x"}]}),
            json!({"skills": [{"id": "a", "name": "a", "source": "s", "state": "ok", "env": {}}], "mcp": []}),
            json!({"skills": [], "mcp": [], "extra": 1}),
        ] {
            assert!(report(bad).is_err());
        }
    }

    #[test]
    fn a_gone_item_is_unpicked_everywhere_and_nothing_else() {
        let mut picks = Picks::default();
        picks.everyone.mcp.insert("gate".into());
        picks.everyone.skills.insert("a".into());
        picks
            .people
            .entry("ana".into())
            .or_default()
            .mcp
            .insert("gate".into());
        picks
            .people
            .entry("bo".into())
            .or_default()
            .skills
            .insert("b".into());
        picks.machines.mcp.insert("gate".into());
        assert_eq!(
            picked_ids(&picks).into_iter().collect::<Vec<_>>(),
            ["mcp:gate", "skill:a", "skill:b"]
        );
        without(&mut picks, &BTreeSet::from(["mcp:gate".to_owned()]));
        assert!(picks.everyone.mcp.is_empty() && picks.machines.mcp.is_empty());
        assert!(!picks.people.contains_key("ana"), "an empty person goes");
        assert_eq!(picked_ids(&picks).len(), 2);
    }

    #[test]
    fn a_shared_servers_detail_counts_its_sessions() {
        let runs = json!("Runs as you: they can use it as you can");
        assert_eq!(with_sessions(runs.clone(), 0), runs);
        assert_eq!(
            with_sessions(runs.clone(), 1),
            "Runs as you: they can use it as you can · in use by 1 session"
        );
        assert_eq!(
            with_sessions(runs, 3),
            "Runs as you: they can use it as you can · in use by 3 sessions"
        );
    }

    #[test]
    fn a_machines_own_names_win_only_in_that_machine() {
        let mut set = Set::default();
        set.skills.insert("notes".into());
        set.mcp.insert("gate".into());
        let mut theirs = Set::default();
        theirs.mcp.insert("gate".into());
        set_clashes(&machine_key("cleo", "shop"), theirs);
        let shop = without_machine_clashes(&set, "cleo", "shop");
        assert!(shop.mcp.is_empty() && shop.skills.contains("notes"));
        assert_eq!(without_machine_clashes(&set, "cleo", "blog"), set);
        assert_eq!(without_machine_clashes(&set, "dan", "shop"), set);
        assert_eq!(machines_with_own("cleo", Kind::Mcp, "gate"), ["shop"]);
        set_clashes(&machine_key("cleo", "shop"), Set::default());
    }

    #[test]
    fn picks_combine_everyone_and_the_person_minus_what_cannot_be_shared_or_clashes() {
        with_report();
        let mut picks = Picks::default();
        picks.everyone.mcp.insert("gate".into());
        let ana = picks.people.entry("ana".into()).or_default();
        ana.skills.insert("a".into());
        ana.skills.insert("leaky".into());
        ana.skills.insert("gone".into());
        let set = picked_from(&picks, "ana");
        assert_eq!(set.skills.iter().collect::<Vec<_>>(), ["a"]);
        assert_eq!(set.mcp.iter().collect::<Vec<_>>(), ["gate"]);
        // Everyone is for people, never the admin's own machines.
        assert!(picked_from(&picks, MACHINES).is_empty());
        let mut theirs = Set::default();
        theirs.mcp.insert("gate".into());
        set_clashes("ana", theirs);
        assert!(picked_from(&picks, "ana").mcp.is_empty());
        set_clashes("ana", Set::default());
    }
}
