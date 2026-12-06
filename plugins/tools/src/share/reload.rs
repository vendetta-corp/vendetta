//! The admin's side of the sessions that load what is shared: after a
//! target's servers change, its sessions that predate them reload once idle,
//! and every 15 s each person, and the admin's sandboxes, say which of the
//! names shared with them they have of their own, which then stay theirs.
//! A sandbox a reload did not reach, its link down, is asked again at each
//! look until it answers.
//!
//! Both go through the `claude-shared` service the Claude harness plugin
//! serves on each worker: the admin's own (for the admin's sandboxes), or a
//! person's (`at: {person}`), which hands it to that worker's sandboxes. A
//! person who cannot be reached now is asked again at the next look, until
//! their worker answers; a call that may have run is never sent again.
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use vendetta_protocol::{Client, Heartbeat};

const SERVICE: &str = "claude-shared";
/// How often the people and sandboxes are asked; `VENDETTA_TEST_SHARED_STATUS_MS`
/// in a test.
const STATUS: Duration = Duration::from_secs(15);
const RELOAD_DEADLINE_MS: u64 = 30_000;
const STATUS_DEADLINE_MS: u64 = 10_000;

/// Whose sessions reload: the admin's sandboxes (`None`), or a person's.
pub type Whose = Option<String>;

pub struct Reloads {
    client: Arc<Client>,
    owed: Arc<Mutex<Owed>>,
}

/// Reloads that could not reach their sessions yet, asked again at each look.
#[derive(Default)]
struct Owed {
    /// People whose worker the reload could not reach.
    people: BTreeSet<String>,
    /// Sandboxes, the admin's own (`None`) or a person's, it did not reach.
    sandboxes: BTreeMap<Whose, BTreeSet<String>>,
}

impl Owed {
    /// After a reload reached `whose`: of the sandboxes it asked (`asked`, or
    /// all), those named `unreachable` are owed, the rest no longer.
    fn reached(&mut self, whose: &Whose, asked: Option<&[String]>, unreachable: &Value) {
        let owed = self.sandboxes.entry(whose.clone()).or_default();
        match asked {
            Some(asked) => owed.retain(|sandbox| !asked.contains(sandbox)),
            None => owed.clear(),
        }
        owed.extend(
            unreachable
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
        if owed.is_empty() {
            self.sandboxes.remove(whose);
        }
    }
}

impl Reloads {
    /// Starts the look at people's and sandboxes' own names, and owed reloads.
    pub fn start(client: Arc<Client>) -> std::io::Result<Self> {
        let owed: Arc<Mutex<Owed>> = Arc::default();
        let (looker, owed_too) = (client.clone(), owed.clone());
        std::thread::Builder::new()
            .name("claude-shared-look".into())
            .spawn(move || look(&looker, &owed_too))?;
        Ok(Self { client, owed })
    }

    /// Their sessions reload for the servers just delivered, each once idle.
    pub fn ask(&self, whose: BTreeSet<Whose>) {
        if whose.is_empty() {
            return;
        }
        let (client, owed) = (self.client.clone(), self.owed.clone());
        let spawned = std::thread::Builder::new()
            .name("claude-shared-reload".into())
            .spawn(move || {
                let from = admin_name(&client);
                for whose in whose {
                    ask_one(&client, &owed, &whose, from.as_deref(), None);
                }
            });
        if let Err(error) = spawned {
            eprintln!("vendetta-tools: start a reload: {error}");
        }
    }
}

/// The admin's display name, which each chat's note names.
fn admin_name(client: &Client) -> Option<String> {
    client
        .call_timeout("people", json!({}), Duration::from_secs(10))
        .ok()
        .and_then(|people| people["me"]["display_name"].as_str().map(str::to_owned))
}

fn call(
    client: &Client,
    whose: &Whose,
    method: &str,
    args: Value,
    deadline_ms: u64,
) -> anyhow::Result<Value> {
    let mut params = json!({"service": SERVICE, "method": method, "args": args,
        "deadline_ms": deadline_ms});
    if let Some(person) = whose {
        params["at"] = json!({"person": person});
    }
    client.call_timeout(
        "service_call",
        params,
        Duration::from_millis(deadline_ms) + Duration::from_secs(15),
    )
}

/// Whether a failed call may have run: then it is never sent again.
fn uncertain(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains("service_uncertain") || vendetta_protocol::uncertain(error)
}

/// One reload of `whose`: all of it, or only the sandboxes `only` names.
fn ask_one(
    client: &Client,
    owed: &Mutex<Owed>,
    whose: &Whose,
    from: Option<&str>,
    only: Option<&[String]>,
) {
    let mut args = json!({"from": from});
    if let Some(only) = only {
        args["sandboxes"] = json!(only);
    }
    match call(client, whose, "reload", args, RELOAD_DEADLINE_MS) {
        Ok(said) => {
            let mut owed = owed.lock().unwrap();
            if let Some(person) = whose {
                owed.people.remove(person);
            }
            for sandbox in said["unreachable"].as_array().into_iter().flatten() {
                eprintln!("vendetta-tools: {sandbox} was not reached for the reload");
            }
            owed.reached(whose, only, &said["unreachable"]);
        }
        Err(error) => {
            let who = whose.as_deref().unwrap_or("your projects");
            eprintln!("vendetta-tools: reloading {who}'s sessions: {error:#}");
            let mut owed = owed.lock().unwrap();
            let sure = !uncertain(&error);
            match (whose, only) {
                // Owed whole, its sandboxes with it.
                (Some(person), None) if sure => {
                    owed.people.insert(person.clone());
                    owed.sandboxes.remove(whose);
                }
                (Some(person), None) => {
                    owed.people.remove(person);
                }
                // A sandbox retry that never ran stays owed as it was.
                (_, Some(_)) if sure => {}
                (_, Some(only)) => owed.reached(whose, Some(only), &Value::Null),
                (None, None) => {}
            }
        }
    }
}

fn look(client: &Client, owed: &Mutex<Owed>) {
    let heartbeat = Heartbeat::new("Claude proxy's shared look", Duration::from_secs(180));
    let every = crate::timer("SHARED_STATUS", STATUS);
    loop {
        heartbeat.beat();
        std::thread::sleep(every);
        heartbeat.beat();
        let (people, sandboxes): (Vec<String>, Vec<(Whose, Vec<String>)>) = {
            let owed = owed.lock().unwrap();
            let sandboxes = owed
                .sandboxes
                .iter()
                .filter(|(whose, _)| {
                    whose
                        .as_ref()
                        .is_none_or(|person| !owed.people.contains(person))
                })
                .map(|(whose, names)| (whose.clone(), names.iter().cloned().collect()))
                .collect();
            (owed.people.iter().cloned().collect(), sandboxes)
        };
        if !people.is_empty() || !sandboxes.is_empty() {
            let from = admin_name(client);
            for person in people {
                heartbeat.beat();
                ask_one(client, owed, &Some(person), from.as_deref(), None);
            }
            for (whose, names) in sandboxes {
                heartbeat.beat();
                ask_one(client, owed, &whose, from.as_deref(), Some(&names));
            }
        }
        heartbeat.beat();
        if let Err(error) = clashes(client) {
            eprintln!("vendetta-tools: own names: {error:#}");
        }
    }
}

/// One look at everyone's own names, reported to the worker.
fn clashes(client: &Client) -> anyhow::Result<()> {
    let names = client.call_timeout("share_clash_names", json!({}), Duration::from_secs(10))?;
    let mut asked: Vec<(Whose, Value)> = names["people"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(person, names)| (Some(person.clone()), names.clone()))
        .collect();
    asked.push((None, names["sandboxes"].clone()));
    let answers: Vec<(Whose, Value)> = std::thread::scope(|scope| {
        let calls: Vec<_> = asked
            .iter()
            .map(|(whose, names)| {
                scope.spawn(move || {
                    let said = call(
                        client,
                        whose,
                        "status",
                        json!({"names": names}),
                        STATUS_DEADLINE_MS,
                    );
                    (whose.clone(), said.ok())
                })
            })
            .collect();
        calls
            .into_iter()
            .filter_map(|call| call.join().ok())
            .filter_map(|(whose, said)| Some((whose, said?)))
            .collect()
    });
    let report = entries(&answers);
    if !report.is_empty() {
        client.call_timeout(
            "share_clashes_report",
            json!({"clashes": report}),
            Duration::from_secs(10),
        )?;
    }
    Ok(())
}

/// The report's entries from each answer: a person's own names, and each
/// sandbox's; the admin's sandboxes carry no person. One that did not answer
/// is left out and keeps what it said last.
fn entries(answers: &[(Whose, Value)]) -> Vec<Value> {
    let set = |clashes: &Value| json!({"skills": names(&clashes["skills"]), "mcp": names(&clashes["mcp"])});
    let mut report = Vec::new();
    for (whose, said) in answers {
        if let Some(person) = whose
            && said["clashes"].is_object()
        {
            let mut entry = set(&said["clashes"]);
            entry["person"] = json!(person);
            entry["sandbox"] = Value::Null;
            report.push(entry);
        }
        for (sandbox, clashes) in said["sandboxes"].as_object().into_iter().flatten() {
            let mut entry = set(clashes);
            entry["person"] = json!(whose);
            entry["sandbox"] = json!(sandbox);
            report.push(entry);
        }
    }
    report
}

fn names(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_become_entries_for_people_and_each_sandbox() {
        let answers = [
            (
                Some("ana".to_owned()),
                json!({"clashes": {"skills": [], "mcp": []},
                       "sandboxes": {"shop": {"skills": ["notes"], "mcp": []}}}),
            ),
            (
                None,
                json!({"clashes": {"skills": [], "mcp": []},
                          "sandboxes": {"lab": {"skills": [], "mcp": ["stand"]}}}),
            ),
        ];
        assert_eq!(
            entries(&answers),
            [
                json!({"person": "ana", "sandbox": null, "skills": [], "mcp": []}),
                json!({"person": "ana", "sandbox": "shop", "skills": ["notes"], "mcp": []}),
                json!({"person": null, "sandbox": "lab", "skills": [], "mcp": ["stand"]}),
            ]
        );
    }

    #[test]
    fn a_sandbox_not_reached_is_owed_until_a_reload_reaches_it() {
        let mut owed = Owed::default();
        owed.reached(&None, None, &json!(["home", "shop"]));
        assert_eq!(
            owed.sandboxes[&None],
            BTreeSet::from(["home".into(), "shop".into()])
        );
        // Asked again, "home" answers; "shop" is still down.
        let asked = ["home".to_owned(), "shop".to_owned()];
        owed.reached(&None, Some(&asked), &json!(["shop"]));
        assert_eq!(owed.sandboxes[&None], BTreeSet::from(["shop".into()]));
        // A whole reload later reaches every sandbox.
        owed.reached(&None, None, &json!([]));
        assert!(owed.sandboxes.is_empty());
        // A person's sandboxes are owed apart from the admin's.
        owed.reached(&Some("ana".into()), None, &json!(["lab"]));
        owed.reached(&None, Some(&asked), &json!([]));
        assert_eq!(owed.sandboxes.len(), 1);
    }

    #[test]
    fn a_call_that_may_have_run_is_uncertain() {
        assert!(uncertain(&anyhow::anyhow!(
            "service_uncertain: ana's link ended during the call"
        )));
        assert!(!uncertain(&anyhow::anyhow!("peer_unreachable: ana")));
    }
}
