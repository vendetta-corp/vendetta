//! A coordinator of its own in the test process (`docs/dev/instances.md`):
//! its instance and folders, its real `serve` on a thread, listening on a
//! loopback port of its own; workers join it as `vendetta coordinator join`
//! does ([`super::worker::Worker::join`]).

use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    thread::JoinHandle,
};
use vendetta_coordinator::coordinator::serve;
use vendetta_instance::Instance;
use vendetta_protocol::rpc::coordinator::{Invitation, ListWorkersReply, Worker as Listed};

pub(crate) struct Coordinator {
    pub(crate) instance: Arc<Instance>,
    pub(crate) dir: tempfile::TempDir,
    listen: SocketAddr,
    running: Option<JoinHandle<Result<()>>>,
    client: Mutex<Option<Arc<vendetta_protocol_rt::Client>>>,
}

impl Coordinator {
    /// Starts coordinator `name`, `toml` following its `[coordinator]` table
    /// (whose `listen` it sets), once its control socket answers.
    pub(crate) fn start(name: &str, toml: &str) -> Self {
        Self::start_with(name, toml, &[])
    }

    /// As [`Self::start`], with `variables` in its environment.
    pub(crate) fn start_with(name: &str, toml: &str, variables: &[(&str, &str)]) -> Self {
        Self::start_on(name, toml, variables, |_| {})
    }

    /// As [`Self::start_with`], once `prepare` filled its state folder.
    pub(crate) fn start_on(
        name: &str,
        toml: &str,
        variables: &[(&str, &str)],
        prepare: impl FnOnce(&std::path::Path),
    ) -> Self {
        vendetta_layers_testing::serve();
        let (dir, instance) = super::worker::folders(name);
        for (variable, value) in variables {
            instance.set_var(variable, value);
        }
        // A free port now; nothing else in this test binds one after it.
        let listen = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|free| free.local_addr())
            .unwrap();
        let config = instance.run(vendetta_base::settings::coordinator_file::config_path);
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(
            &config,
            format!("[coordinator]\nlisten = \"{listen}\"\n{toml}\n"),
        )
        .unwrap();
        prepare(&instance.run(vendetta_coordinator::coordinator::state_directory));
        let running = instance.run(|| {
            vendetta_instance::Builder::new()
                .name(format!("coordinator {name}"))
                .spawn(serve::serve)
                .unwrap()
        });
        let mut coordinator = Self {
            instance,
            dir,
            listen,
            running: Some(running),
            client: Mutex::default(),
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while let Err(error) = coordinator.client() {
            if coordinator.running.as_ref().unwrap().is_finished() {
                panic!("coordinator {name} ended: {:?}", coordinator.stop_now());
            }
            assert!(
                std::time::Instant::now() < deadline,
                "coordinator {name}'s control socket: {error:#}"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        coordinator
    }

    /// Runs `f` on this thread as the coordinator's code runs.
    pub(crate) fn run<R>(&self, f: impl FnOnce() -> R) -> R {
        self.instance.run(f)
    }

    /// The URL workers join it at.
    pub(crate) fn url(&self) -> String {
        format!("http://{}", self.listen)
    }

    fn client(&self) -> Result<Arc<vendetta_protocol_rt::Client>> {
        let mut client = self.client.lock().unwrap();
        if let Some(client) = client.as_ref() {
            return Ok(client.clone());
        }
        let connected = Arc::new(self.run(|| {
            vendetta_protocol_rt::Client::connect(
                &vendetta_coordinator::coordinator::socket_path()?,
                "world",
            )
        })?);
        *client = Some(connected.clone());
        Ok(connected)
    }

    /// Calls `method` on its control socket, as its owner's client does.
    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value> {
        let client = self.client()?;
        self.run(|| client.call(method, params))
    }

    /// A code worker `name` joins with, as `vendetta coordinator invite` gives.
    pub(crate) fn invite(&self, name: &str) -> Result<String> {
        let invitation: Invitation =
            serde_json::from_value(self.call("coordinator_invite", json!({"name": name}))?)?;
        Ok(invitation.code)
    }

    /// Its workers, as `vendetta coordinator workers` lists them.
    pub(crate) fn workers(&self) -> Result<Vec<Listed>> {
        let reply: ListWorkersReply =
            serde_json::from_value(self.call("list_workers", json!({}))?)?;
        Ok(reply.workers)
    }

    /// Stops its main loop and waits for it to end.
    pub(crate) fn stop(mut self) -> Result<()> {
        self.stop_now()
    }

    /// As [`Self::stop`], its folders left to read.
    pub(crate) fn stop_now(&mut self) -> Result<()> {
        let Some(running) = self.running.take() else {
            return Ok(());
        };
        *self.client.lock().unwrap() = None;
        self.run(serve::stop);
        running
            .join()
            .map_err(|_| anyhow::anyhow!("the coordinator's loop panicked"))?
            .context("the coordinator's loop")
    }
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        if let Err(error) = self.stop_now() {
            eprintln!("Stopping coordinator {}: {error:#}", self.instance.name());
        }
        super::worker::end(&self.instance);
    }
}

mod tests {
    use super::*;
    use crate::world::worker::Worker;

    #[test]
    fn workers_join_a_coordinator_in_this_process_and_link_to_it() {
        let coordinator = Coordinator::start("coordinator", "");
        let state = coordinator.run(vendetta_coordinator::coordinator::state_directory);
        assert!(state.starts_with(coordinator.dir.path()), "{state:?}");
        let (one, two) = (Worker::start("one", ""), Worker::start("two", ""));
        let one_id = one.join(&coordinator, "one").unwrap();
        let two_id = two.join(&coordinator, "two").unwrap();
        assert_ne!(one_id, two_id);
        let names: Vec<_> = coordinator
            .workers()
            .unwrap()
            .into_iter()
            .map(|worker| worker.name)
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        // Each worker's own coordinator link, through its own socket.
        let status = one.call("coordinator_status", json!({})).unwrap();
        assert!(status.to_string().contains(&one_id), "{status}");
        drop((one, two));
        coordinator.stop().unwrap();
    }
}
