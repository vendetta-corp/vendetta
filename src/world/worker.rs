//! A worker of its own in the test process (`docs/dev/instances.md`): its
//! instance, its own home and XDG folders, the worker's real main loop on a
//! thread, reached through its control socket as any client reaches it.
//! Several run side by side: a host and its sandbox's worker, a coordinator
//! and its workers.

use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    thread::JoinHandle,
};
use vendetta_instance::Instance;

/// The variables a worker's folders come from, and its folder for each.
const FOLDERS: [(&str, &str); 5] = [
    ("HOME", "home"),
    ("XDG_STATE_HOME", "state"),
    ("XDG_CONFIG_HOME", "config"),
    ("XDG_RUNTIME_DIR", "runtime"),
    ("XDG_DATA_HOME", "data"),
];

/// A new instance `name` with its own home and XDG folders in a new
/// folder, outside every tmux server and config the process names.
pub(crate) fn folders(name: &str) -> (tempfile::TempDir, Arc<Instance>) {
    vendetta_layers_testing::serve();
    super::trace("the worker's folders", std::time::Instant::now());
    super::only_own_processes();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = Instance::new(name);
    instance.set_time_scale(super::TIME_SCALE);
    instance.set_var("VENDETTA_TEST_LOG_ROOM", "0");
    for (variable, folder) in FOLDERS {
        let path = dir.path().join(folder);
        super::private(&path);
        instance.set_var(variable, &path);
    }
    for variable in ["TMUX", "TMUX_PANE", "VENDETTA_CONFIG"] {
        instance.remove_var(variable);
    }
    (dir, instance)
}

pub(crate) struct Worker {
    pub(crate) instance: Arc<Instance>,
    pub(crate) dir: PathBuf,
    _temp: Option<tempfile::TempDir>,
    config: PathBuf,
    running: Mutex<Option<JoinHandle<Result<()>>>>,
    client: Mutex<Option<Arc<vendetta_protocol_rt::Client>>>,
}

impl Worker {
    /// Starts worker `name` with `toml` as its config, once its control
    /// socket answers. Its tmux server is none: its agents run outside tmux.
    pub(crate) fn start(name: &str, toml: &str) -> Self {
        let (dir, instance) = folders(name);
        let path = dir.path().to_path_buf();
        Self::start_in(instance, &path, Some(dir), toml, None).unwrap()
    }

    /// Starts `instance`'s worker, its config `toml` in `dir`, its tmux server
    /// `tmux`'s if given, and keeps `temp` until it is dropped.
    pub(crate) fn start_in(
        instance: Arc<Instance>,
        dir: &std::path::Path,
        temp: Option<tempfile::TempDir>,
        toml: &str,
        tmux: Option<&std::path::Path>,
    ) -> Result<Self> {
        vendetta_layers_testing::serve();
        crate::control::methods::install_handles();
        vendetta_projects::above::install();
        let config = dir.join("config.toml");
        // A config with its own terminal-tmux table, such as a person's, keeps it.
        let tmux_table = if toml.contains("[plugins.terminal-tmux]") {
            String::new()
        } else {
            format!(
                "\n[plugins.terminal-tmux]\nsocket = {:?}\n",
                tmux.map_or_else(|| dir.join("no-tmux"), std::path::Path::to_path_buf)
            )
        };
        std::fs::write(&config, format!("{toml}{tmux_table}"))?;
        Self::run_loop(instance, dir, temp, config)
    }

    /// Runs `instance`'s worker loop on its config at `config`, once its
    /// control socket answers.
    fn run_loop(
        instance: Arc<Instance>,
        dir: &std::path::Path,
        temp: Option<tempfile::TempDir>,
        config: PathBuf,
    ) -> Result<Self> {
        let name = instance.name().to_owned();
        let running = {
            let config = config.clone();
            instance.run(|| {
                vendetta_instance::Builder::new()
                    .name(format!("worker {name}"))
                    .spawn(move || {
                        // What `vendetta` sets before it runs any command.
                        crate::configure(Some(config.clone()))?;
                        let paths = vendetta_base::worker_state::Paths::new()?;
                        crate::worker::notifications::run(&paths, Some(config), None)
                    })
            })?
        };
        let worker = Self {
            instance,
            dir: dir.to_path_buf(),
            _temp: temp,
            config,
            running: Mutex::new(Some(running)),
            client: Mutex::default(),
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while let Err(error) = worker.client() {
            if worker
                .running
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .is_finished()
            {
                anyhow::bail!("worker {name} ended: {:?}", worker.stop_now());
            }
            anyhow::ensure!(
                std::time::Instant::now() < deadline,
                "worker {name}'s control socket: {error:#}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Ok(worker)
    }

    /// Journals here that the process of conversation `key` left another one
    /// for it, as after `/clear`: the key of the one it left.
    pub(crate) fn left_for(&self, key: &str) -> String {
        use vendetta_agents::agents::history;
        self.run(|| {
            let mut now = None;
            super::wait("the conversation journaled", || {
                now = history::recorded(key).into_iter().next();
                now.is_some()
            });
            let now = now.unwrap();
            let mut left = now.clone();
            left.session_id = "left-behind".into();
            left.updated_ms -= 1;
            let journal = history::directory().join("hook-left-behind.json");
            std::fs::write(journal, serde_json::to_vec(&[&left, &now]).unwrap()).unwrap();
            left.conversation()
        })
    }

    /// Runs `f` on this thread as this worker's code runs.
    pub(crate) fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        self.instance.run(f)
    }

    /// Its config file.
    pub(crate) fn config(&self) -> &std::path::Path {
        &self.config
    }

    /// Its state folder, as its code names it.
    pub(crate) fn state(&self) -> PathBuf {
        self.run(vendetta_protocol_rt::state_directory)
    }

    fn client(&self) -> Result<Arc<vendetta_protocol_rt::Client>> {
        let mut client = self.client.lock().unwrap();
        if let Some(client) = client.as_ref() {
            return Ok(client.clone());
        }
        let connected = Arc::new(self.run(|| {
            vendetta_protocol_rt::Client::connect(&vendetta_protocol_rt::socket_path()?, "world")
        })?);
        *client = Some(connected.clone());
        Ok(connected)
    }

    /// Calls `method` on its control socket, as a client of this user does.
    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value> {
        let client = self.client()?;
        self.run(|| client.call(method, params))
    }

    /// Writes `toml` as its config and has it applied now.
    pub(crate) fn configure(&self, toml: &str) -> Result<Value> {
        let base = std::fs::read_to_string(&self.config)?;
        let tmux = base
            .rsplit_once("\n[plugins.terminal-tmux]")
            .map_or("", |(_, tmux)| tmux);
        std::fs::write(
            &self.config,
            format!("{toml}\n[plugins.terminal-tmux]{tmux}"),
        )?;
        self.call("config_reload", serde_json::json!({}))
    }

    /// Joins `coordinator` as `vendetta coordinator join` does with an invite
    /// for `name`, and waits until it is linked there; gives its worker id.
    pub(crate) fn join(
        &self,
        coordinator: &super::coordinator::Coordinator,
        name: &str,
    ) -> Result<String> {
        self.join_at(coordinator, &coordinator.url(), name)
    }

    /// [`Self::join`], dialing it at `url`: a relay to it a test can cut.
    pub(crate) fn join_at(
        &self,
        coordinator: &super::coordinator::Coordinator,
        url: &str,
        name: &str,
    ) -> Result<String> {
        self.enroll(url, &coordinator.invite(name)?, Some(name), &[])?;
        self.call("config_reload", serde_json::json!({}))?;
        Ok(self.linked_to(coordinator, name))
    }

    /// `vendetta coordinator join URL CODE` alone: its link reads the config
    /// at its next poll (`VENDETTA_TEST_COORDINATOR_POLL_MS`), as it does
    /// after the CLI's, with no reload.
    pub(crate) fn enroll(
        &self,
        url: &str,
        code: &str,
        name: Option<&str>,
        tags: &[&str],
    ) -> Result<()> {
        self.run(|| {
            crate::worker::coordinator::join(
                Some(self.config.clone()),
                url,
                code,
                name.map(Into::into),
                tags.iter().map(|tag| (*tag).to_owned()).collect(),
            )
        })
    }

    /// `vendetta coordinator leave`.
    pub(crate) fn leave_coordinator(&self) -> Result<()> {
        self.run(|| crate::worker::coordinator::leave(Some(self.config.clone()), false))
    }

    /// Its id once it is linked to `coordinator` as `name`.
    pub(crate) fn linked_to(
        &self,
        coordinator: &super::coordinator::Coordinator,
        name: &str,
    ) -> String {
        let mut id = String::new();
        super::wait(&format!("{name} linked to the coordinator"), || {
            coordinator.workers().is_ok_and(|workers| {
                workers.iter().any(|worker| {
                    let linked = worker.name == name
                        && worker.state == vendetta_protocol::rpc::coordinator::WorkerState::Linked;
                    if linked {
                        id.clone_from(&worker.id);
                    }
                    linked
                })
            })
        });
        id
    }

    /// Ends it as a killed process ends: its loop and its coordinator link
    /// stop, and its threads that outlive them (its scans) find empty
    /// folders from then on, no enrollment or agents of its own.
    pub(crate) fn kill(&self) -> Result<()> {
        self.stop_now()?;
        // Else it would tell the coordinator of the empty folders.
        self.run(crate::worker::coordinator::suspend_for_handover);
        let gone = self.dir.join("gone").join(self.instance.name());
        for (variable, folder) in FOLDERS {
            let path = gone.join(folder);
            super::private(&path);
            self.instance.set_var(variable, &path);
        }
        Ok(())
    }

    /// Kills it and starts it again on its folders and config, in a new
    /// instance, as a restarted process starts: nothing of the old one's
    /// memory comes along. `carry` names the variables set on its
    /// instance, beyond its folders, that the new one takes too.
    pub(crate) fn restart(mut self, carry: &[&str]) -> Result<Self> {
        let next = self.leave(carry)?;
        self.come_back(next)?;
        Ok(self)
    }

    /// Kills it: what it served is gone. It gives the instance to [`Self::come_back`] in.
    pub(crate) fn leave(&self, carry: &[&str]) -> Result<Arc<Instance>> {
        let instance = Instance::new(self.instance.name());
        instance.set_time_scale(super::TIME_SCALE);
        instance.set_var("VENDETTA_TEST_LOG_ROOM", "0");
        for variable in FOLDERS.iter().map(|(variable, _)| *variable).chain(
            ["FIXTURE_AGENT_DIR"]
                .into_iter()
                .chain(carry.iter().copied()),
        ) {
            match self.instance.var_os(variable) {
                Some(value) => instance.set_var(variable, value),
                None => instance.remove_var(variable),
            }
        }
        for variable in ["TMUX", "TMUX_PANE", "VENDETTA_CONFIG"] {
            instance.remove_var(variable);
        }
        self.kill()?;
        end(&self.instance);
        Ok(instance)
    }

    /// Starts it again in `instance`, on its folders and config.
    pub(crate) fn come_back(&mut self, instance: Arc<Instance>) -> Result<()> {
        let dir = self.dir.clone();
        *self = Self::run_loop(instance, &dir, self._temp.take(), self.config.clone())?;
        Ok(())
    }

    /// Stops it as `vendetta notify stop` does, and waits for its loop to end.
    pub(crate) fn stop(self) -> Result<()> {
        self.stop_now()
    }

    /// [`Self::stop`], where others hold it too.
    pub(crate) fn stop_now(&self) -> Result<()> {
        let Some(running) = self.running.lock().unwrap().take() else {
            return Ok(());
        };
        *self.client.lock().unwrap() = None;
        if !running.is_finished() {
            self.run(|| {
                vendetta_base::worker_state::stop(&vendetta_base::worker_state::Paths::new()?)
            })?;
        }
        running
            .join()
            .map_err(|_| anyhow::anyhow!("the worker's loop panicked"))?
            .context("the worker's loop")
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Err(error) = self.stop_now() {
            eprintln!("Stopping worker {}: {error:#}", self.instance.name());
        }
        end(&self.instance);
    }
}

/// Ends `instance` once its test is done with it, as its process ending
/// would: its watched loops stop at their next beat, and what any thread of
/// it still does finds folders that cannot be made, never its removed ones.
pub(crate) fn end(instance: &Instance) {
    instance.end();
    for (variable, folder) in FOLDERS {
        instance.set_var(
            variable,
            std::path::Path::new("/proc/vendetta-ended").join(folder),
        );
    }
}

mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_worker_runs_its_loop_in_its_own_folders_and_answers_on_its_socket() {
        let worker = Worker::start("one", "");
        assert!(worker.state().starts_with(&worker.dir));
        let listed = worker.call("list_agents", json!({})).unwrap();
        assert!(listed["agents"].is_array(), "{listed}");
        worker.configure("[teams]\n").unwrap();
        // Its status file, where its own `vendetta notify status` reads it.
        let status = worker.run(vendetta_protocol_rt::notifications_directory);
        assert!(status.starts_with(&worker.dir), "{status:?}");
        assert!(status.join("status.json").exists());
        worker.stop().unwrap();
        assert!(!status.join("status.json").exists());
    }

    #[test]
    fn two_workers_in_one_process_start_in_their_own_folders() {
        let (one, two) = (Worker::start("one", ""), Worker::start("two", ""));
        assert_ne!(one.state(), two.state());
        for worker in [&one, &two] {
            assert!(worker.call("list_agents", json!({})).is_ok());
        }
    }
}
