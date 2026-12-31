//! Fixture agents a [`Worker`] finds as its own: started outside tmux with
//! its instance's home and XDG folders, reporting in its hooks folder,
//! keeping transcripts where its fixture harness reads them, and calling its
//! control socket from their own process, as an agent's CLI does.

use super::worker::Worker;
use super::*;

/// The variables a worker's instance names its folders by.
const FOLDERS: [&str; 5] = [
    "HOME",
    "XDG_STATE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_RUNTIME_DIR",
    "XDG_DATA_HOME",
];

impl Worker {
    /// Where its fixture agents note their arguments and log their input.
    pub(crate) fn agents_dir(&self) -> PathBuf {
        self.dir.join("agents")
    }

    /// The script that starts a fixture agent of this worker, or with
    /// `owner` the owner's helper; both made once.
    pub(crate) fn launcher(&self, owner: bool) -> PathBuf {
        launcher(&self.instance, &self.dir, owner)
    }

    /// The process of a fixture agent the owner started outside tmux, in `cwd`,
    /// which names its conversation `session` once the test takes its `starting`
    /// file away ([`Self::agent_at`]).
    pub(crate) fn start_unnamed_agent(&self, cwd: &Path, session: &str) -> u32 {
        let (master, slave) = pty();
        // Its terminal stays while the test runs.
        std::mem::forget(master);
        detached(
            &self.launcher(false),
            cwd,
            &[(AGENT_SESSION, std::ffi::OsStr::new(session))],
            slave,
        )
    }

    /// A fixture agent the owner started outside tmux, in `cwd`, with
    /// conversation `session`, once it reported to this worker.
    pub(crate) fn start_agent(&self, cwd: &Path, session: &str) -> Agent {
        let (master, slave) = pty();
        let pid = detached(
            &self.launcher(false),
            cwd,
            &[(AGENT_SESSION, std::ffi::OsStr::new(session))],
            slave,
        );
        let (hooks, native) = self.run(|| {
            (
                vendetta_agents::agents::hooks::directory(),
                vendetta_agents::agents::interactive::directory().unwrap(),
            )
        });
        let record = hooks.join(format!("{pid}.json"));
        wait("the agent reports", || record.exists());
        let record: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        let start = record["process_start"].as_str().unwrap().to_owned();
        let socket = native.join(format!(
            "{}-{pid}-{start}.sock",
            vendetta_layers_testing::fixture::ID
        ));
        wait("the agent's bridge", || socket.exists());
        Agent {
            _terminal: Some(master),
            pid,
            start,
            session: record["session_id"].as_str().unwrap().to_owned(),
            dir: self.agents_dir(),
        }
    }

    /// A fixture agent the owner started in tmux session `tmux_session`, a
    /// new one or a new window of it, on the tmux server at `tmux`, in `cwd`,
    /// with conversation `session`, once it reported to this worker.
    pub(crate) fn start_agent_in_tmux(
        &self,
        tmux: &Path,
        tmux_session: &str,
        cwd: &Path,
        session: &str,
    ) -> Agent {
        let launcher = self.launcher(false);
        let run = |args: &[&std::ffi::OsStr]| {
            vendetta_instance::command("tmux")
                .arg("-S")
                .arg(tmux)
                .args(args)
                .env_remove("TMUX")
                .env_remove("TMUX_PANE")
                .output()
                .unwrap()
        };
        let exists = run(&[
            "has-session".as_ref(),
            "-t".as_ref(),
            format!("={tmux_session}").as_ref(),
        ])
        .status
        .success();
        let target = format!("{tmux_session}:");
        let named = format!("{AGENT_SESSION}={session}");
        let mut args: Vec<&std::ffi::OsStr> = if exists {
            vec![
                "new-window".as_ref(),
                "-d".as_ref(),
                "-t".as_ref(),
                target.as_ref(),
            ]
        } else {
            vec![
                "new-session".as_ref(),
                "-d".as_ref(),
                "-s".as_ref(),
                tmux_session.as_ref(),
            ]
        };
        args.extend::<[&std::ffi::OsStr; 5]>([
            "-c".as_ref(),
            cwd.as_os_str(),
            "-e".as_ref(),
            named.as_ref(),
            launcher.as_os_str(),
        ]);
        let done = run(&args);
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        let hooks = self.run(vendetta_agents::agents::hooks::directory);
        let mut found = None;
        wait("the agent reports", || {
            found = std::fs::read_dir(&hooks).ok().and_then(|entries| {
                entries.flatten().find_map(|entry| {
                    let path = entry.path();
                    // Not the one it still writes, which is there under another name.
                    path.extension().filter(|kind| *kind == "json")?;
                    let record: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
                    (record["session_id"] == session).then_some(record)
                })
            });
            found.is_some()
        });
        let record = found.unwrap();
        Agent {
            _terminal: None,
            pid: record["pid"].as_u64().unwrap() as u32,
            start: record["process_start"].as_str().unwrap().to_owned(),
            session: session.to_owned(),
            dir: self.agents_dir(),
        }
    }

    /// Two fixture agents in one new pane of session `Work` on the tmux server at `tmux`,
    /// neither started by the other, with conversations `sessions`.
    pub(crate) fn start_two_in_a_pane(
        &self,
        tmux: &Path,
        cwd: &Path,
        sessions: [&str; 2],
    ) -> [Agent; 2] {
        let launcher = self.launcher(false);
        let [one, two] =
            sessions.map(|session| format!("{AGENT_SESSION}={session} '{}'", launcher.display()));
        let done = vendetta_instance::command("tmux")
            .arg("-S")
            .arg(tmux)
            .args(["new-window", "-d", "-t", "Work:", "-c"])
            .arg(cwd)
            .arg(format!("{one} & {two} & wait"))
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .unwrap();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
        sessions.map(|session| {
            let mut pid = None;
            wait("both agents of the pane are listed", || {
                let listed = self.call("list_agents", json!({})).unwrap();
                pid = listed["agents"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|agent| agent["session_id"] == session)
                    .and_then(|agent| agent["pid"].as_u64());
                pid.is_some()
            });
            self.agent_at(pid.unwrap() as u32)
        })
    }

    /// The fixture agent this worker launched as `pid`, once it reported.
    pub(crate) fn agent_at(&self, pid: u32) -> Agent {
        let (hooks, native) = self.run(|| {
            (
                vendetta_agents::agents::hooks::directory(),
                vendetta_agents::agents::interactive::directory().unwrap(),
            )
        });
        let record = hooks.join(format!("{pid}.json"));
        wait("the agent reports", || record.exists());
        let record: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        let start = record["process_start"].as_str().unwrap().to_owned();
        let socket = native.join(format!(
            "{}-{pid}-{start}.sock",
            vendetta_layers_testing::fixture::ID
        ));
        wait("the agent's bridge", || socket.exists());
        Agent {
            _terminal: None,
            pid,
            start,
            session: record["session_id"].as_str().unwrap().to_owned(),
            dir: self.agents_dir(),
        }
    }

    /// The owner at a terminal of their own, outside tmux, to call this
    /// worker as [`Self::as_agent`] calls it for an agent.
    pub(crate) fn owner(&self) -> Agent {
        self.owner_in(&[])
    }

    /// As [`Self::owner`], in a terminal that came in over ssh from another host.
    pub(crate) fn owner_over_ssh(&self) -> Agent {
        let connection = std::ffi::OsStr::new("192.0.2.7 50000 192.0.2.1 22");
        self.owner_in(&[("SSH_CONNECTION", connection)])
    }

    fn owner_in(&self, set: &[(&str, &std::ffi::OsStr)]) -> Agent {
        let (master, slave) = pty();
        let cwd = self.agents_dir();
        let pid = terminal_child(&self.launcher(true), &cwd, set, slave);
        Agent {
            _terminal: Some(master),
            pid,
            start: vendetta_protocol_rt::process::process_start(pid),
            session: String::new(),
            dir: cwd,
        }
    }

    /// The config table of `scripted`, a plugin this worker supervises
    /// that calls as [`Self::plugin_call`] asks.
    pub(crate) fn scripted_plugin(&self) -> String {
        scripted_plugin(&self.instance, &self.dir)
    }

    /// Has the scripted plugin call `method`, or with `None` end its
    /// connection and open another; once it is connected.
    pub(crate) fn plugin_call(&self, call: Option<(&str, Value)>) -> anyhow::Result<Value> {
        plugin_call(&self.agents_dir(), call)
    }

    /// [`Self::plugin_call`] of [`scripted_app`].
    pub(crate) fn app_call(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        plugin_call(&self.agents_dir().join("app"), Some((method, params)))
    }

    /// Waits until its notifications saw `agent` running, as the running
    /// turns they keep say: its next state is a change they tell.
    pub(crate) fn seen_running(&self, agent: &Agent) {
        self.seen_kept(
            agent,
            "processes",
            true,
            "its notifications see the agent run",
        );
    }

    /// Waits until its notifications saw `agent`'s turn end, as the running
    /// turns they keep, no longer naming it, say.
    pub(crate) fn seen_ended(&self, agent: &Agent) {
        self.seen_kept(
            agent,
            "processes",
            false,
            "its notifications see the turn end",
        );
    }

    /// Waits until its notifications keep nothing of `agent` still to tell.
    pub(crate) fn seen_told(&self, agent: &Agent) {
        self.seen_kept(agent, "untold", false, "its turn's end is told");
    }

    /// Waits until what its notifications keep says managers wait for `agent`'s event.
    pub(crate) fn seen_owed(&self, agent: &Agent) {
        self.seen_kept(agent, "owed", true, "its managers are owed its event");
    }

    /// Waits until `list` of what its notifications keep names `agent`, or not.
    fn seen_kept(&self, agent: &Agent, list: &str, running: bool, what: &str) {
        let (dir, process) = self.run(|| {
            (
                vendetta_base::worker_state::Paths::new().unwrap().dir,
                vendetta_protocol::process_key(
                    vendetta_ui_common::process::boot_id(),
                    vendetta_layers_testing::fixture::ID,
                    agent.pid,
                    &agent.start,
                ),
            )
        });
        let path = dir.join("running.json");
        wait(what, || {
            std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|kept| match &kept[list] {
                    Value::Array(keys) => Some(keys.iter().any(|key| *key == process.as_str())),
                    Value::Object(kept) => Some(kept.contains_key(&process)),
                    _ => None,
                })
                .is_some_and(|listed| listed == running)
        });
    }

    /// Changes `agent`'s status record, as its hooks would.
    pub(crate) fn status(&self, agent: &Agent, changes: Value) {
        let hooks = self.run(vendetta_agents::agents::hooks::directory);
        write_status(&hooks.join(format!("{}.json", agent.pid)), changes);
    }

    /// Ends `agent`'s turn in its transcript with `text`, its final reply.
    pub(crate) fn reply(&self, agent: &Agent, text: &str) {
        let folder = self.agents_dir().join("fixture-home/sessions/fixture");
        Self::reply_in(&folder, agent, text);
    }

    /// As [`Self::reply`], in the sessions folder `folder`: a sandbox keeps its own.
    pub(crate) fn reply_in(folder: &Path, agent: &Agent, text: &str) {
        let suffix = format!("_{}.jsonl", agent.session);
        let path = std::fs::read_dir(folder)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.to_str().is_some_and(|path| path.ends_with(&suffix)))
            .unwrap_or_else(|| folder.join(format!("0{suffix}")));
        let turn = std::fs::read_to_string(&path).map_or(0, |text| text.lines().count());
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let records = [
            json!({"type": "message", "id": format!("u{turn}"), "parentId": null,
                   "timestamp": now, "message": {"role": "user",
                   "content": [{"type": "text", "text": "Go"}]}}),
            json!({"type": "message", "id": format!("a{turn}"), "parentId": format!("u{turn}"),
                   "timestamp": now, "message": {"role": "assistant", "stopReason": "stop",
                   "content": [{"type": "text", "text": text}]}}),
        ];
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        for record in records {
            std::io::Write::write_all(&mut file, format!("{record}\n").as_bytes()).unwrap();
        }
    }

    /// Appends a user prompt record to `agent`'s transcript without an assistant reply.
    pub(crate) fn prompt_record(&self, agent: &Agent, text: &str) {
        self.record(agent, "u", json!({"role": "user"}), text);
    }

    /// Appends the final reply of a turn whose prompt its transcript has.
    pub(crate) fn answer_record(&self, agent: &Agent, text: &str) {
        let answer = json!({"role": "assistant", "stopReason": "stop"});
        self.record(agent, "a", answer, text);
    }

    fn record(&self, agent: &Agent, id: &str, mut message: Value, text: &str) {
        let folder = self.agents_dir().join("fixture-home/sessions/fixture");
        let suffix = format!("_{}.jsonl", agent.session);
        let path = std::fs::read_dir(&folder)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.to_str().is_some_and(|path| path.ends_with(&suffix)))
            .unwrap_or_else(|| folder.join(format!("0{suffix}")));
        let turn = std::fs::read_to_string(&path).map_or(0, |text| text.lines().count());
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        message["content"] = json!([{"type": "text", "text": text}]);
        let record = json!({"type": "message", "id": format!("{id}{turn}"), "parentId": null,
            "timestamp": now, "message": message});
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, format!("{record}\n").as_bytes()).unwrap();
    }

    /// Calls `method` on this worker's control socket from `agent`'s own
    /// process, as the agent's `vendetta agent` does; from [`Self::owner`]'s,
    /// as the owner's. An `id` given as a conversation key is resolved by
    /// the caller's own listing, as the CLI resolves it.
    pub(crate) fn as_agent(
        &self,
        agent: &Agent,
        method: &str,
        params: Value,
    ) -> anyhow::Result<Value> {
        self.call_as(agent, &agent.pid.to_string(), method, params)
    }

    /// [`Self::as_agent`] while another call of `agent`'s still waits.
    pub(crate) fn as_agent_beside(
        &self,
        agent: &Agent,
        method: &str,
        params: Value,
    ) -> anyhow::Result<Value> {
        self.call_as(agent, &format!("{}-beside", agent.pid), method, params)
    }

    fn call_as(
        &self,
        agent: &Agent,
        caller: &str,
        method: &str,
        params: Value,
    ) -> anyhow::Result<Value> {
        let answer = agent.dir.join(format!("called-{caller}"));
        let _ = std::fs::remove_file(&answer);
        let request = agent.dir.join(format!("call-{caller}"));
        let partial = request.with_extension("tmp");
        std::fs::write(
            &partial,
            json!({"method": method, "params": params}).to_string(),
        )
        .unwrap();
        std::fs::rename(partial, request).unwrap();
        wait(&format!("the agent calls {method}"), || answer.exists());
        let answered: Value = serde_json::from_slice(&std::fs::read(&answer).unwrap()).unwrap();
        std::fs::remove_file(answer).unwrap();
        match answered["error"].as_str() {
            Some(error) => Err(anyhow::anyhow!("{error}")),
            None => Ok(answered["result"].clone()),
        }
    }

    /// A connection to its control socket subscribed to `topics`.
    pub(crate) fn subscribed(
        &self,
        topics: &[vendetta_protocol::Topic],
    ) -> vendetta_protocol_rt::Client {
        let client = self
            .run(|| {
                vendetta_protocol_rt::Client::connect(
                    &vendetta_protocol_rt::socket_path()?,
                    "world",
                )
            })
            .unwrap();
        self.run(|| client.subscribe(topics)).unwrap();
        client
    }
}

/// [`Worker::launcher`] for the worker of `instance` in `dir`, made before
/// it starts too: its config can name the scripts, and its plugin start at once.
pub(crate) fn launcher(
    instance: &std::sync::Arc<vendetta_instance::Instance>,
    dir: &Path,
    owner: bool,
) -> PathBuf {
    let dir = dir.join("agents");
    let launcher = dir.join(if owner {
        "launch-owner"
    } else {
        "launch-fixture"
    });
    if launcher.exists() {
        return launcher;
    }
    let home = dir.join("fixture-home");
    std::fs::create_dir_all(home.join("sessions/fixture")).unwrap();
    instance.set_var("FIXTURE_AGENT_DIR", home.as_os_str());
    // Its agents outlast any one test.
    std::fs::write(dir.join("lifetime"), "600").unwrap();
    let (native, hooks) = instance.run(|| {
        (
            vendetta_agents::agents::interactive::directory().unwrap(),
            vendetta_agents::agents::hooks::directory(),
        )
    });
    private(&native);
    private(&hooks);
    let control = instance.run(vendetta_protocol_rt::socket_path).unwrap();
    let quote = |path: &Path| format!("'{}'", path.display());
    let folders: String = FOLDERS
        .iter()
        .map(|name| {
            let value = instance.run(|| vendetta_instance::var_os(name)).unwrap();
            format!(" {name}={}", quote(Path::new(&value)))
        })
        .collect();
    // The owner's helper runs under a name no harness detects.
    for (script, name, owner) in [
        ("launch-fixture", vendetta_layers_testing::fixture::ID, ""),
        ("launch-owner", "owner", " VENDETTA_WORLD_OWNER=1"),
        (
            "launch-plugin",
            "plugin",
            " VENDETTA_WORLD_PLUGIN=${VENDETTA_WORLD_PLUGIN:-scripted}",
        ),
    ] {
        let program = super::own_program_named(&dir, name);
        let script = dir.join(script);
        std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$@\" > {dir}/args-$$\n\
                     export{folders}{owner} {CONTROL}={control} {DIR}={dir} {NATIVE}={native} {HOOKS}={hooks}\n\
                     unset TMUX TMUX_PANE VENDETTA_CONFIG\n\
                     exec {program} --exact world::tests::fixture_agent --nocapture\n",
                    dir = quote(&dir),
                    native = quote(&native),
                    hooks = quote(&hooks),
                    program = quote(&program),
                    control = quote(&control),
                    CONTROL = AGENT_CONTROL,
                    DIR = AGENT_DIR,
                    NATIVE = AGENT_NATIVE,
                    HOOKS = AGENT_HOOKS,
                ),
            )
            .unwrap();
        std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
    }
    launcher
}

/// [`Worker::scripted_plugin`] for the worker of `instance` in `dir`, which
/// may start with it in its config.
pub(crate) fn scripted_plugin(
    instance: &std::sync::Arc<vendetta_instance::Instance>,
    dir: &Path,
) -> String {
    format!(
        "[plugins.scripted]\ncommand = [{:?}]\n",
        launcher(instance, dir, false).with_file_name("launch-plugin")
    )
}

/// As [`scripted_plugin`], one named as the owner's app.
pub(crate) fn scripted_app(
    instance: &std::sync::Arc<vendetta_instance::Instance>,
    dir: &Path,
) -> String {
    format!(
        "[plugins.app]\ncommand = [\"env\", \"{AGENT_PLUGIN}=app\", {:?}]\n",
        launcher(instance, dir, false).with_file_name("launch-plugin")
    )
}

/// Has the scripted plugin whose files are in `dir` make a call, as [`Worker::plugin_call`] says.
fn plugin_call(dir: &Path, call: Option<(&str, Value)>) -> anyhow::Result<Value> {
    wait("the scripted plugin connects", || {
        dir.join("plugin-ready").exists()
    });
    let answer = dir.join("plugin-called");
    let _ = std::fs::remove_file(&answer);
    let asked = match call {
        Some((method, params)) => json!({"method": method, "params": params}),
        None => json!({"close": true}),
    };
    let request = dir.join("plugin-call");
    std::fs::write(request.with_extension("tmp"), asked.to_string()).unwrap();
    std::fs::rename(request.with_extension("tmp"), request).unwrap();
    wait("the scripted plugin answers", || answer.exists());
    let answered: Value = serde_json::from_slice(&std::fs::read(&answer).unwrap()).unwrap();
    match answered["error"].as_str() {
        Some(error) => Err(anyhow::anyhow!("{error}")),
        None => Ok(answered["result"].clone()),
    }
}
