//! The admin's side of the sessions that load what is shared: after a
//! target's servers change, its sessions that predate them reload once idle,
//! and every 15 s each person, and the admin's machines, say which of the
//! names shared with them they have of their own, which then stay theirs.
//!
//! Both go through the `claude-shared` service the Claude harness plugin
//! serves on each worker: the admin's own (for the admin's machines), or a
//! person's (`at: {person}`), which hands it to that worker's machines. A
//! person who cannot be reached now is asked again at the next look, until
//! their worker answers; a call that may have run is never sent again.
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    time::Duration,
};
use vendetta_protocol::{Client, Heartbeat};

const SERVICE: &str = "claude-shared";
/// How often the people and machines are asked; `VENDETTA_TEST_SHARED_STATUS_MS`
/// in a test.
const STATUS: Duration = Duration::from_secs(15);
const RELOAD_DEADLINE_MS: u64 = 30_000;
const STATUS_DEADLINE_MS: u64 = 10_000;

/// Whose sessions reload: the admin's machines (`None`), or a person's.
pub type Whose = Option<String>;

pub struct Reloads {
    client: Arc<Client>,
    /// People whose reload could not reach them yet.
    owed: Arc<Mutex<BTreeSet<String>>>,
}

impl Reloads {
    /// Starts the look at people's and machines' own names, and owed reloads.
    pub fn start(client: Arc<Client>) -> std::io::Result<Self> {
        let owed: Arc<Mutex<BTreeSet<String>>> = Arc::default();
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
                    ask_one(&client, &owed, &whose, from.as_deref());
                }
            });
        if let Err(error) = spawned {
            eprintln!("vendetta-claude-proxy: start a reload: {error}");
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

fn ask_one(client: &Client, owed: &Mutex<BTreeSet<String>>, whose: &Whose, from: Option<&str>) {
    match call(
        client,
        whose,
        "reload",
        json!({"from": from}),
        RELOAD_DEADLINE_MS,
    ) {
        Ok(said) => {
            if let Some(person) = whose {
                owed.lock().unwrap().remove(person);
            }
            for machine in said["unreachable"].as_array().into_iter().flatten() {
                eprintln!("vendetta-claude-proxy: {machine} was not reached for the reload");
            }
        }
        Err(error) => {
            let who = whose.as_deref().unwrap_or("your projects");
            eprintln!("vendetta-claude-proxy: reloading {who}'s sessions: {error:#}");
            if let Some(person) = whose
                && !uncertain(&error)
            {
                owed.lock().unwrap().insert(person.clone());
            } else if let Some(person) = whose {
                owed.lock().unwrap().remove(person);
            }
        }
    }
}

fn look(client: &Client, owed: &Mutex<BTreeSet<String>>) {
    let heartbeat = Heartbeat::new("Claude proxy's shared look", Duration::from_secs(180));
    let every = crate::timer("SHARED_STATUS", STATUS);
    loop {
        heartbeat.beat();
        std::thread::sleep(every);
        heartbeat.beat();
        let owed_now: Vec<String> = owed.lock().unwrap().iter().cloned().collect();
        if !owed_now.is_empty() {
            let from = admin_name(client);
            for person in owed_now {
                ask_one(client, owed, &Some(person), from.as_deref());
            }
        }
        heartbeat.beat();
        if let Err(error) = clashes(client) {
            eprintln!("vendetta-claude-proxy: own names: {error:#}");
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
    asked.push((None, names["machines"].clone()));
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
/// machine's; the admin's machines carry no person. One that did not answer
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
            entry["machine"] = Value::Null;
            report.push(entry);
        }
        for (machine, clashes) in said["machines"].as_object().into_iter().flatten() {
            let mut entry = set(clashes);
            entry["person"] = json!(whose);
            entry["machine"] = json!(machine);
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
    fn answers_become_entries_for_people_and_each_machine() {
        let answers = [
            (
                Some("ana".to_owned()),
                json!({"clashes": {"skills": [], "mcp": []},
                       "machines": {"shop": {"skills": ["notes"], "mcp": []}}}),
            ),
            (
                None,
                json!({"clashes": {"skills": [], "mcp": []},
                          "machines": {"lab": {"skills": [], "mcp": ["stand"]}}}),
            ),
        ];
        assert_eq!(
            entries(&answers),
            [
                json!({"person": "ana", "machine": null, "skills": [], "mcp": []}),
                json!({"person": "ana", "machine": "shop", "skills": ["notes"], "mcp": []}),
                json!({"person": null, "machine": "lab", "skills": [], "mcp": ["stand"]}),
            ]
        );
    }

    #[test]
    fn a_call_that_may_have_run_is_uncertain() {
        assert!(uncertain(&anyhow::anyhow!(
            "service_uncertain: ana's link ended during the call"
        )));
        assert!(!uncertain(&anyhow::anyhow!("peer_unreachable: ana")));
    }
}
