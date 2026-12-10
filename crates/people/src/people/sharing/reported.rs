//! The admin's skills and MCP servers as the tools plugin reports them, and
//! what of them each target may take. What is shared with whom is the
//! sharing store's (`crate::people::sharing`); each target carries what the
//! resolver gives it (`tools_targets`), less what cannot be shared now and
//! what the target has its own of. The `tools` plugin reports names,
//! descriptions, each server's tool names, and states
//! (`share_items_report`); a definition (command, env, URL, headers) never
//! reaches here.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, OnceLock},
};

/// The admin's own sandbox projects, in clash keys.
pub(crate) const SANDBOXES: &str = "_sandboxes";
/// Report bounds: the admin may have many skills.
const MAX_ITEMS: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Skill,
    Mcp,
}

impl Kind {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "skill" | "skills" => Some(Self::Skill),
            "mcp" | "server" => Some(Self::Mcp),
            _ => None,
        }
    }
}

/// Names, by kind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Set {
    #[serde(default)]
    pub skills: BTreeSet<String>,
    #[serde(default)]
    pub mcp: BTreeSet<String>,
    /// Tools picked one by one: `SERVER/TOOL`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub tools: BTreeSet<String>,
}

impl From<&Set> for vendetta_protocol::rpc::ui::SharedNames {
    fn from(set: &Set) -> Self {
        Self {
            skills: set.skills.iter().cloned().collect(),
            mcp: set.mcp.iter().cloned().collect(),
            tools: set.tools.iter().cloned().collect(),
        }
    }
}

impl Set {
    fn has(&self, kind: Kind, name: &str) -> bool {
        match kind {
            Kind::Skill => self.skills.contains(name),
            Kind::Mcp => self.mcp.contains(name),
        }
    }
}

/// The tools plugin's latest report: `{skills, mcp}`, each item `{id, name,
/// description?, transport?, tools?, source, state, reason?}`.
fn reports() -> &'static Mutex<Option<Value>> {
    vendetta_instance::instance_local! {
        static REPORT: OnceLock<Mutex<Option<Value>>> = OnceLock::new();
    }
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
                | (Kind::Mcp, "transport" | "tools")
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
            Kind::Mcp => {
                matches!(item["transport"].as_str(), Some("stdio" | "http" | "sse"))
                    && (item["tools"].is_null()
                        || item["tools"].as_array().is_some_and(|tools| {
                            tools.len() <= MAX_ITEMS
                                && tools.iter().all(|tool| {
                                    tool.as_str()
                                        .is_some_and(|name| !name.is_empty() && name.len() <= 256)
                                })
                        }))
            }
        }
}

/// Another gateway's part of the report: its name, whether it answers,
/// its servers' tool names, and its skills' names and descriptions.
fn valid_fleet(entry: &Value) -> bool {
    let names = |value: &Value, max: usize| {
        value.as_array().is_some_and(|items| {
            items.len() <= MAX_ITEMS
                && items.iter().all(|item| {
                    item.as_str()
                        .is_some_and(|name| !name.is_empty() && name.len() <= max)
                })
        })
    };
    entry.as_object().is_some_and(|fields| {
        fields
            .keys()
            .all(|key| matches!(key.as_str(), "provider" | "online" | "servers" | "skills"))
    }) && entry["provider"].as_str().is_some_and(valid_provider)
        && entry["online"].is_boolean()
        && entry["servers"].as_array().is_some_and(|servers| {
            servers.len() <= MAX_ITEMS
                && servers.iter().all(|server| {
                    server["name"]
                        .as_str()
                        .is_some_and(|name| !name.is_empty() && name.len() <= 64)
                        && names(&server["tools"], 256)
                })
        })
        && entry["skills"].as_array().is_some_and(|skills| {
            skills.len() <= MAX_ITEMS
                && skills.iter().all(|skill| {
                    skill["name"]
                        .as_str()
                        .is_some_and(|name| !name.is_empty() && name.len() <= 64)
                        && skill["description"]
                            .as_str()
                            .is_some_and(|text| text.len() <= 1200)
                })
        })
}

/// The plugin's report, kept until the next. Returns whether it changed.
pub fn report(value: Value) -> Result<bool> {
    let valid = value.as_object().is_some_and(|map| {
        map.keys()
            .all(|key| matches!(key.as_str(), "skills" | "mcp" | "fleet"))
    }) && [(Kind::Skill, "skills"), (Kind::Mcp, "mcp")]
        .into_iter()
        .all(|(kind, key)| {
            value[key].as_array().is_some_and(|items| {
                items.len() <= MAX_ITEMS && items.iter().all(|item| valid_item(item, kind))
            })
        })
        && (value["fleet"].is_null()
            || value["fleet"]
                .as_array()
                .is_some_and(|fleet| fleet.len() <= 64 && fleet.iter().all(valid_fleet)));
    ensure!(
        valid,
        "share_items_report takes {{skills, mcp, fleet?}} of names and states"
    );
    let mut kept = reports().lock().unwrap();
    let changed = kept.as_ref() != Some(&value);
    *kept = Some(value);
    Ok(changed)
}

/// Other gateways as the plugin last reached them, for the pickers.
pub fn fleet() -> Vec<Value> {
    reports()
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|report| report["fleet"].as_array().cloned())
        .unwrap_or_default()
}

/// The plugin ended: its report goes with it.
pub fn forget() -> bool {
    reports().lock().unwrap().take().is_some()
}

/// The plugin's latest report of `skills` or `mcp`; none while it has not
/// reported.
pub fn reported(key: &str) -> Option<Vec<Value>> {
    reports()
        .lock()
        .unwrap()
        .as_ref()
        .map(|report| report[key].as_array().cloned().unwrap_or_default())
}

fn shareable(kind: Kind) -> BTreeSet<String> {
    reported(match kind {
        Kind::Skill => "skills",
        Kind::Mcp => "mcp",
    })
    .unwrap_or_default()
    .into_iter()
    .filter(|item| matches!(item["state"].as_str(), Some("ok" | "failed")))
    .filter_map(|item| item["name"].as_str().map(str::to_owned))
    .collect()
}

/// `set` without what the plugin cannot share now: a server that would not
/// start stays, to start once it can; anything gone or refused goes.
pub(crate) fn shareable_now(mut set: Set) -> Set {
    let (skills, servers) = (shareable(Kind::Skill), shareable(Kind::Mcp));
    // Another gateway's (`NAME@PROVIDER`) is that gateway's to say.
    set.skills
        .retain(|name| remote(name).is_some() || skills.contains(name));
    set.mcp
        .retain(|name| remote(name).is_some() || servers.contains(name));
    set.tools.retain(|pick| {
        pick.split_once('/')
            .is_some_and(|(server, _)| remote(server).is_some() || servers.contains(server))
    });
    set
}

/// `NAME@PROVIDER`: another gateway's skill or server, as `(NAME, PROVIDER)`.
pub fn remote(key: &str) -> Option<(&str, &str)> {
    key.rsplit_once('@')
        .filter(|(name, provider)| !name.is_empty() && valid_provider(provider))
}

/// Names a person's or sandbox's own skills or servers already use, as
/// their worker last said: theirs win.
fn clashes() -> &'static Mutex<BTreeMap<String, Set>> {
    vendetta_instance::instance_local! {
        static CLASHES: OnceLock<Mutex<BTreeMap<String, Set>>> = OnceLock::new();
    }
    CLASHES.get_or_init(Mutex::default)
}

/// Returns whether it changed.
fn set_clashes(key: &str, set: Set) -> bool {
    let mut known = clashes().lock().unwrap();
    known.insert(key.to_owned(), set.clone()) != Some(set)
}

/// Whether the clashes kept under `key` (a person, or `PERSON/SANDBOX`)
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

/// The clashes key of one sandbox of `person` (or of [`SANDBOXES`]).
pub fn sandbox_key(person: &str, sandbox: &str) -> String {
    format!("{person}/{sandbox}")
}

/// `set` without the names a sandbox has of its own, as it last said: a
/// sandbox's own skill or server wins.
pub(crate) fn without_sandbox_clashes(set: &Set, person: &str, sandbox: &str) -> Set {
    let mut set = set.clone();
    if let Some(theirs) = clashes().lock().unwrap().get(&sandbox_key(person, sandbox)) {
        set.skills.retain(|name| !theirs.skills.contains(name));
        set.mcp.retain(|name| !theirs.mcp.contains(name));
        set.tools.retain(|pick| {
            pick.split_once('/')
                .is_none_or(|(server, _)| !theirs.mcp.contains(server))
        });
    }
    set
}

/// Every skill and server any target of `person` (or of [`SANDBOXES`]) gets:
/// the names their worker is asked whether they have their own of.
fn requested_for(person: &str) -> Set {
    use crate::people::sharing::{To, What, resolve::resolve_in, store};
    let Ok(store) = store::read(&vendetta_protocol::state_directory()) else {
        return Set::default();
    };
    let targets: Vec<To> = if person == SANDBOXES {
        crate::people::sharing::admin_projects()
            .into_iter()
            .map(|name| To::Project { owner: None, name })
            .collect()
    } else {
        let mut targets = vec![To::Person(person.to_owned())];
        targets.extend(
            crate::proxies::reported_sandboxes()
                .get(person)
                .into_iter()
                .flatten()
                .map(|name| To::Project {
                    owner: Some(person.to_owned()),
                    name: name.clone(),
                }),
        );
        targets
    };
    let mut set = Set::default();
    for target in targets {
        for item in resolve_in(&store, &target) {
            match item.what {
                What::Skill(name) => {
                    set.skills.insert(name);
                }
                What::Mcp(name) | What::Tool { server: name, .. } => {
                    set.mcp.insert(name);
                }
                _ => {}
            }
        }
    }
    set
}

/// `share_clash_names {}`: the names each person's worker, and the admin's
/// sandboxes, are asked whether they have their own of.
pub fn clash_names() -> vendetta_protocol::rpc::ui::ClashNames {
    let people = crate::people::peers::peers()
        .map(|peers| peers.directory().people)
        .unwrap_or_default()
        .into_iter()
        .map(|person| {
            let names = (&requested_for(&person.name)).into();
            (person.name, names)
        })
        .collect();
    vendetta_protocol::rpc::ui::ClashNames {
        people,
        sandboxes: (&requested_for(SANDBOXES)).into(),
    }
}

/// `share_clashes_report {clashes: [{person, sandbox, skills, mcp}]}` from
/// the plugin that proxies: each person's own names (`sandbox` null), each
/// of their sandboxes', and the admin's sandboxes' (`person` null). Entries
/// not named keep what they last said. Returns whether any changed.
pub fn clashes_report(params: &serde_json::Value) -> Result<bool> {
    let entries = params["clashes"]
        .as_array()
        .filter(|entries| entries.len() <= MAX_ITEMS)
        .context("share_clashes_report takes {clashes: [{person, sandbox, skills, mcp}]}")?;
    let name = |value: &serde_json::Value| -> Result<Option<String>> {
        match value {
            serde_json::Value::Null => Ok(None),
            serde_json::Value::String(text) if !text.is_empty() && text.len() <= 128 => {
                Ok(Some(text.clone()))
            }
            _ => bail!("a clash's person and sandbox are names or null"),
        }
    };
    let names = |value: &serde_json::Value| -> Result<BTreeSet<String>> {
        let items = value
            .as_array()
            .filter(|items| items.len() <= MAX_ITEMS)
            .context("a clash's skills and mcp are lists of names")?;
        items
            .iter()
            .map(|item| {
                item.as_str()
                    .filter(|text| !text.is_empty() && text.len() <= 256)
                    .map(str::to_owned)
                    .context("a clash's skills and mcp are lists of names")
            })
            .collect()
    };
    let mut parsed = Vec::with_capacity(entries.len());
    for entry in entries {
        let key = match (name(&entry["person"])?, name(&entry["sandbox"])?) {
            (Some(person), None) => person,
            (Some(person), Some(sandbox)) => sandbox_key(&person, &sandbox),
            (None, Some(sandbox)) => sandbox_key(SANDBOXES, &sandbox),
            (None, None) => bail!("a clash names a person, a sandbox, or both"),
        };
        let set = Set {
            skills: names(&entry["skills"])?,
            mcp: names(&entry["mcp"])?,
            tools: BTreeSet::new(),
        };
        parsed.push((key, set));
    }
    let mut changed = false;
    for (key, set) in parsed {
        changed |= set_clashes(&key, set);
    }
    Ok(changed)
}

/// A provider's name: a worker's as the coordinator knows it, or `coordinator`.
pub fn valid_provider(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_clashes_report_keys_people_and_sandboxes_and_refuses_whole() {
        let report = json!({"clashes": [
            {"person": "ana", "sandbox": null, "skills": [], "mcp": []},
            {"person": "ana", "sandbox": "shop", "skills": ["notes"], "mcp": []},
            {"person": null, "sandbox": "lab", "skills": [], "mcp": ["stand"]},
        ]});
        assert!(clashes_report(&report).unwrap());
        assert!(!clashes_report(&report).unwrap(), "unchanged");
        assert!(has_own("ana/shop", "skill", "notes"));
        assert!(has_own(&sandbox_key(SANDBOXES, "lab"), "mcp", "stand"));
        for bad in [
            json!({"clashes": [{"person": "ana", "sandbox": "shop", "skills": [1], "mcp": []}]}),
            json!({"clashes": "no"}),
        ] {
            assert!(clashes_report(&bad).is_err(), "{bad}");
        }
        // Nothing of a refused report applied.
        let refused = json!({"clashes": [
            {"person": "ana", "sandbox": "shop", "skills": [], "mcp": []},
            {"person": null, "sandbox": null, "skills": [], "mcp": []},
        ]});
        assert!(clashes_report(&refused).is_err());
        assert!(has_own("ana/shop", "skill", "notes"));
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
    fn a_sandboxes_own_names_win_only_in_that_sandbox() {
        let mut set = Set::default();
        set.skills.insert("notes".into());
        set.mcp.insert("gate".into());
        let mut theirs = Set::default();
        theirs.mcp.insert("gate".into());
        set_clashes(&sandbox_key("cleo", "shop"), theirs);
        let shop = without_sandbox_clashes(&set, "cleo", "shop");
        assert!(shop.mcp.is_empty() && shop.skills.contains("notes"));
        assert_eq!(without_sandbox_clashes(&set, "cleo", "blog"), set);
        assert_eq!(without_sandbox_clashes(&set, "dan", "shop"), set);
        assert!(has_own("cleo/shop", "mcp", "gate"));
        set_clashes(&sandbox_key("cleo", "shop"), Set::default());
    }
}
