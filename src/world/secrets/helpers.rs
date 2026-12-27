//! World helper methods for testing secrets, grants, leaks, and web fills.

use super::super::*;
use super::{MARKER, SCHEME, Vault};

/// Who asks the worker's secrets.
pub(crate) enum Asker<'a> {
    Agent(&'a Agent),
    /// A supervised plugin, and whether it holds `approves_secrets`.
    Plugin(&'a str, bool),
    /// A process with no terminal of the owner's, no agent, no plugin.
    Script,
}

impl World {
    /// Whom the worker's secrets take `asker` for, as its socket finds them.
    pub(super) fn who(&self, asker: Asker) -> anyhow::Result<vendetta_secrets::Who> {
        Ok(match asker {
            Asker::Script => anyhow::bail!("owner_only: neither the owner's terminal nor an agent"),
            Asker::Agent(agent) => {
                let mut agents = self.agents.borrow_mut();
                let listed = agents
                    .entry(agent.pid)
                    .or_insert_with(|| {
                        Control::new(self.terminals.clone())
                            .owner(Owner::Gate(Arc::new(Gate::new(agent.pid))))
                            .peer(agent.pid)
                    })
                    .calling_agent()
                    .ok_or_else(|| anyhow::anyhow!("{} is not listed", agent.pid))?;
                vendetta_secrets::Who::Agent(crate::control::server::agent_ref(&listed))
            }
            Asker::Plugin(name, approves) => vendetta_secrets::Who::Plugin {
                name: name.into(),
                approves,
                apps: false,
            },
        })
    }

    /// A secrets method as `asker` makes it.
    pub(crate) fn secret_as(
        &self,
        asker: Asker,
        method: &str,
        arguments: Value,
    ) -> anyhow::Result<Value> {
        let who = self.who(asker)?;
        let secrets = vendetta_people::secrets::worker();
        secrets.install_owner_agents(Arc::new(crate::control::delegated::Card));
        vendetta_secrets::methods::serve(
            secrets,
            method,
            arguments,
            Ok(who),
            &std::sync::atomic::AtomicBool::new(false),
        )
    }

    /// The owner confirms what waits for them, once the stand-in is among it.
    pub(crate) fn trust(&self) {
        let mut pending = Value::Null;
        wait("the stand-in provider shows", || {
            let policy = self.secret(None, "secret_policy", json!({})).unwrap();
            pending = policy["config_pending"].clone();
            let claims = pending["providers"].as_array().into_iter().flatten();
            claims.clone().any(|claim| claim["scheme"] == SCHEME)
                || self.secret(None, "secret_status", json!({})).unwrap()["providers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|provider| provider["scheme"] == SCHEME)
        });
        if !pending.is_null() {
            self.secret(
                None,
                "secret_policy_confirm",
                json!({"hash": pending["hash"]}),
            )
            .unwrap();
        }
    }
}

/// A value as it might leak: itself, as a JSON string holds it, and its
/// standard and URL-safe base64 at each alignment inside longer data.
fn forms(text: &str) -> Vec<Vec<u8>> {
    use base64::Engine;
    let data = text.as_bytes();
    let json = serde_json::to_string(text).unwrap();
    let mut found = vec![data.to_vec(), json.as_bytes()[1..json.len() - 1].to_vec()];
    for skip in 0..3.min(data.len()) {
        let part = &data[skip..];
        let part = &part[..part.len() - part.len() % 3];
        if part.len() >= 6 {
            for engine in [
                &base64::engine::general_purpose::STANDARD,
                &base64::engine::general_purpose::URL_SAFE,
            ] {
                found.push(engine.encode(part).into_bytes());
            }
        }
    }
    found
}

impl World {
    /// `(file, label)` for each file of the world's folders or the worker's
    /// state holding a value of `vault`'s, or `extra`, or the fixtures' marker.
    pub(crate) fn leaks(&self, vault: &Vault, extra: &[(&str, &str)]) -> Vec<(PathBuf, String)> {
        let mut secrets = vault.values();
        secrets.extend(
            extra
                .iter()
                .map(|(label, value)| ((*label).into(), (*value).into())),
        );
        secrets.push(("marker".into(), MARKER.into()));
        let patterns: Vec<(String, Vec<u8>)> = secrets
            .iter()
            .flat_map(|(label, value)| forms(value).into_iter().map(|form| (label.clone(), form)))
            .collect();
        let mut found = Vec::new();
        let roots = [
            self.dir.path().to_owned(),
            PathBuf::from(vendetta_protocol_rt::dirs::var_os("XDG_STATE_HOME").unwrap()),
            PathBuf::from(vendetta_protocol_rt::dirs::var_os("XDG_RUNTIME_DIR").unwrap()),
        ];
        let program = self.dir.path().join("agent");
        let program = program.join(vendetta_layers_testing::fixture::ID);
        let mut stack: Vec<PathBuf> = roots.to_vec();
        while let Some(path) = stack.pop() {
            // The fixture agent's program is this binary, which holds the
            // fixtures: a link to it, or on a Mac its copy.
            if path.is_symlink() || path == program {
                continue;
            }
            if path.is_dir() {
                stack.extend(
                    std::fs::read_dir(&path)
                        .into_iter()
                        .flatten()
                        .flatten()
                        .map(|entry| entry.path()),
                );
            } else if let Ok(data) = std::fs::read(&path) {
                for (label, form) in &patterns {
                    if data
                        .windows(form.len())
                        .any(|window| window == form.as_slice())
                    {
                        found.push((path.clone(), label.clone()));
                        break;
                    }
                }
            }
        }
        found
    }

    /// No grants, no app policy, no open requests, the stand-in ready.
    pub(crate) fn reset_secrets(&self, vault: &Vault) {
        self.secret(None, "secret_policy_set", json!({"policy": {}}))
            .unwrap();
        for grant in self.secret(None, "secret_grants", json!({})).unwrap()["grants"]
            .as_array()
            .unwrap()
        {
            self.secret(None, "secret_revoke", json!({"grant": grant["id"]}))
                .unwrap();
        }
        for request in self.secret_requests() {
            self.secret(
                None,
                "secret_decide",
                json!({"request": request["id"], "allow": false}),
            )
            .unwrap();
        }
        vault.set_state("ready");
    }

    pub(crate) fn secret_requests(&self) -> Vec<Value> {
        self.secret(None, "secret_requests", json!({})).unwrap()["requests"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// The open request `agent` made, once listed.
    pub(crate) fn request_of(&self, agent: &Agent) -> Value {
        let key = agent.key();
        let mut found = None;
        wait("the agent's request is listed", || {
            found = self
                .secret_requests()
                .into_iter()
                .find(|request| request["requester"]["conversation_key"] == key.as_str());
            found.is_some()
        });
        found.unwrap()
    }

    /// What waits for the owner's confirmation, once something does.
    pub(crate) fn config_pending(&self) -> Value {
        self.secret(None, "secret_policy", json!({})).unwrap()["config_pending"].clone()
    }
}

impl World {
    /// `secret_caller` as `agent` asks it: its caller token.
    pub(crate) fn caller_token(&self, agent: &Agent) -> String {
        let listed = self
            .agents
            .borrow_mut()
            .entry(agent.pid)
            .or_insert_with(|| {
                Control::new(self.terminals.clone())
                    .owner(Owner::Gate(Arc::new(Gate::new(agent.pid))))
                    .peer(agent.pid)
            })
            .calling_agent()
            .expect("the agent is listed");
        let answer = vendetta_secrets::methods::serve_caller(
            vendetta_people::secrets::worker(),
            &json!({}),
            listed["process_key"].as_str().unwrap(),
        )
        .unwrap();
        answer["token"].as_str().unwrap().to_owned()
    }

    /// `secret_fill` from a confirmed filler, as the worker's socket serves it
    /// once it found the caller one.
    pub(crate) fn fill(&self, params: Value) -> anyhow::Result<Value> {
        let secrets = vendetta_people::secrets::worker();
        let args = vendetta_secrets::methods::fill_args(params)?;
        let mut control = Control::new(self.terminals.clone()).owner(Owner::Always);
        let agent = secrets
            .caller_process(&args.caller)
            .and_then(|key| crate::control::server::caller_agent(&mut control, &key))
            .map(|(_, agent)| agent)
            .ok_or_else(|| {
                anyhow::anyhow!("secrets_denied: the caller token names no running agent")
            })?;
        vendetta_secrets::methods::serve_fill(
            secrets,
            &agent,
            args,
            &std::sync::atomic::AtomicBool::new(false),
        )
    }
}
