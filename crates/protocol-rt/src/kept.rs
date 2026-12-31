//! A supervised plugin's control connection. A worker's own plugin ends with its worker. The
//! coordinator's plugins are relayed to one linked worker, whose link may drop at any time:
//! theirs is made again, off the plugin's thread, and the plugin goes on meanwhile.
use crate::{
    Client, Heartbeat, Waker,
    supervised::{rest, terminating},
};
use anyhow::{Result, ensure};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};
use vendetta_protocol::Event;

/// Set for the coordinator's own plugins, which run beside it.
pub const COORDINATOR_PLUGIN_ENV: &str = "VENDETTA_COORDINATOR_PLUGIN";

/// Whether this is a coordinator's plugin.
pub fn on_coordinator() -> bool {
    vendetta_instance::var_os(COORDINATOR_PLUGIN_ENV).is_some()
}

/// The wait before connecting again, doubled with each failure up to `AGAIN_MAX`.
const AGAIN: Duration = Duration::from_millis(250);
const AGAIN_MAX: Duration = Duration::from_secs(5);
/// A connection that lasted this long was no flap: the next loss starts at `AGAIN` again.
const LASTED: Duration = Duration::from_secs(30);

/// `AGAIN`, or `VENDETTA_TEST_CONTROL_AGAIN_MS` in a test.
fn again_first() -> Duration {
    vendetta_protocol::timer("CONTROL_AGAIN", AGAIN)
}

type Ready = Arc<dyn Fn(&Client) -> Result<()> + Send + Sync>;

pub struct Kept {
    path: PathBuf,
    plugin: String,
    /// What each connection does first, as subscribing.
    ready: Ready,
    client: Arc<Client>,
    waker: Waker,
    /// Made again when lost; a worker's own plugin ends instead.
    again: bool,
    connecting: Option<Receiver<Result<Client>>>,
    since: Instant,
    due: Instant,
    wait: Duration,
    refusal: Refusal,
}

/// Why connecting keeps failing, said once for each reason: a flap says nothing.
#[derive(Default)]
struct Refusal(Option<String>);

impl Refusal {
    /// What to log of a failure after which the next try waits `wait`.
    fn say(&mut self, plugin: &str, error: &anyhow::Error, wait: Duration) -> Option<String> {
        let why = format!("{error:#}");
        if wait < AGAIN_MAX || self.0.as_ref() == Some(&why) {
            return None;
        }
        let said = format!("{plugin}: no control connection, trying on: {why}");
        self.0 = Some(why);
        Some(said)
    }

    fn over(&mut self, plugin: &str) -> Option<String> {
        self.0
            .take()
            .map(|_| format!("{plugin}: control connection back"))
    }
}

fn log(said: Option<String>) {
    if let Some(said) = said {
        eprintln!("{said}");
    }
}

impl Kept {
    /// Connects as `plugin`, each connection running `ready` before it is used. A
    /// coordinator's plugin waits for a linked worker, until it is asked to end.
    pub fn start(
        path: PathBuf,
        plugin: &str,
        ready: impl Fn(&Client) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::start_as(path, plugin, on_coordinator(), ready)
    }

    fn start_as(
        path: PathBuf,
        plugin: &str,
        again: bool,
        ready: impl Fn(&Client) -> Result<()> + Send + Sync + 'static,
    ) -> Result<Self> {
        let ready: Ready = Arc::new(ready);
        let mut wait = again_first();
        let mut refusal = Refusal::default();
        let client = loop {
            match connect(&path, plugin, &ready) {
                Ok(client) => break client,
                Err(error) if !again || terminating() => return Err(error),
                Err(error) => {
                    log(refusal.say(plugin, &error, wait));
                    rest(wait);
                }
            }
            wait = (wait * 2).min(AGAIN_MAX);
        };
        log(refusal.over(plugin));
        let now = Instant::now();
        let waker = Waker::default();
        waker.follow(&client);
        Ok(Self {
            path,
            plugin: plugin.to_owned(),
            ready,
            client: Arc::new(client),
            waker,
            again,
            connecting: None,
            since: now,
            due: now,
            wait: again_first(),
            refusal,
        })
    }

    /// The connection now, perhaps lost.
    pub fn client(&self) -> &Arc<Client> {
        &self.client
    }

    /// Ends [`Kept::wait`] from another thread, whichever connection is there.
    pub fn waker(&self) -> Waker {
        self.waker.clone()
    }

    /// Waits up to `most` for the connection's next event. A lost one ends the wait at
    /// once, and [`Kept::running`] is then asked every [`AGAIN`] until it is made again.
    pub fn wait(&self, most: Duration) -> Option<Event> {
        self.client.next_event(most).unwrap_or_else(|_| {
            rest(AGAIN.min(most));
            None
        })
    }

    /// A turn of a supervised loop: false once the worker asks the process to end; else beats
    /// and never blocks. A lost connection fails a worker's plugin and is made again for a
    /// coordinator's: [`Kept::client`] is the new one once it is there.
    pub fn running(&mut self, heartbeat: &Heartbeat) -> Result<bool> {
        if terminating() {
            return Ok(false);
        }
        heartbeat.beat();
        if !self.client.closed() {
            return Ok(true);
        }
        ensure!(self.again, "Control connection closed");
        let now = Instant::now();
        match self.connecting.as_ref().map(Receiver::try_recv) {
            Some(Ok(Ok(client))) => {
                self.connecting = None;
                log(self.refusal.over(&self.plugin));
                if self.since.elapsed() > LASTED {
                    self.wait = again_first();
                }
                self.since = now;
                self.waker.follow(&client);
                self.client = Arc::new(client);
            }
            Some(Err(TryRecvError::Empty)) => {}
            Some(failed @ (Ok(Err(_)) | Err(TryRecvError::Disconnected))) => {
                self.connecting = None;
                if let Ok(Err(error)) = failed {
                    log(self.refusal.say(&self.plugin, &error, self.wait));
                }
                self.due = now + self.wait;
                self.wait = (self.wait * 2).min(AGAIN_MAX);
            }
            None if now >= self.due => {
                let (sender, receiver) = mpsc::sync_channel(1);
                let (path, plugin) = (self.path.clone(), self.plugin.clone());
                let ready = self.ready.clone();
                self.connecting = Some(receiver);
                self.due = now + self.wait;
                vendetta_instance::Builder::new()
                    .name("control again".into())
                    .spawn(move || {
                        let _ = sender.send(connect(&path, &plugin, &ready));
                    })?;
            }
            None => {}
        }
        Ok(true)
    }
}

fn connect(path: &std::path::Path, plugin: &str, ready: &Ready) -> Result<Client> {
    let client = Client::connect(path, plugin)?;
    ready(&client)?;
    Ok(client)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader, Write},
        os::unix::net::{UnixListener, UnixStream},
        sync::{
            Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        thread,
    };

    /// A control socket whose connections the test cuts, and which refuses while `down`.
    fn control(
        folder: &std::path::Path,
    ) -> (PathBuf, Arc<Mutex<Vec<UnixStream>>>, Arc<AtomicBool>) {
        let path = folder.join("control.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let open: Arc<Mutex<Vec<UnixStream>>> = Arc::default();
        let down = Arc::new(AtomicBool::new(false));
        let (held, refuses) = (open.clone(), down.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if refuses.load(Ordering::Acquire) {
                    continue;
                }
                held.lock().unwrap().push(stream.try_clone().unwrap());
                thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    for line in BufReader::new(stream).lines().map_while(Result::ok) {
                        let frame: Value = serde_json::from_str(&line).unwrap();
                        let answer = json!({"type": "response", "id": frame["id"],
                            "result": {"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": ""}});
                        if writeln!(writer, "{answer}").is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (path, open, down)
    }

    fn cut(open: &Mutex<Vec<UnixStream>>) {
        for stream in open.lock().unwrap().drain(..) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }

    #[test]
    fn a_connection_that_keeps_failing_says_why_once_and_when_it_is_back() {
        let mut refusal = Refusal::default();
        let refused = anyhow::anyhow!("owner_only: not yours");
        assert_eq!(refusal.say("app", &refused, AGAIN), None);
        assert_eq!(refusal.over("app"), None);
        let said = refusal.say("app", &refused, AGAIN_MAX).unwrap();
        assert!(said.contains("owner_only: not yours"), "{said}");
        assert_eq!(refusal.say("app", &refused, AGAIN_MAX), None);
        let other = anyhow::anyhow!("Connection refused");
        assert!(refusal.say("app", &other, AGAIN_MAX).is_some());
        assert!(refusal.over("app").is_some() && refusal.over("app").is_none());
    }

    #[test]
    fn a_coordinators_plugin_connects_again_each_time_and_a_workers_ends() {
        let folder = tempfile::tempdir().unwrap();
        let (path, open, down) = control(folder.path());
        let heartbeat = Heartbeat::new("a test", Duration::from_secs(60));
        let readied = Arc::new(AtomicUsize::new(0));
        let counted = readied.clone();
        let mut kept = Kept::start_as(path.clone(), "app", true, move |_| {
            counted.fetch_add(1, Ordering::AcqRel);
            Ok(())
        })
        .unwrap();
        let mut until = |what: &str, closed: bool| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while kept.running(&heartbeat).unwrap() && kept.client().closed() != closed {
                assert!(Instant::now() < deadline, "{what}");
                thread::sleep(Duration::from_millis(5));
            }
        };
        for _ in 0..2 {
            down.store(true, Ordering::Release);
            cut(&open);
            until("the connection is lost", true);
            down.store(false, Ordering::Release);
            until("it is made again", false);
        }
        assert_eq!(readied.load(Ordering::Acquire), 3);

        let mut own = Kept::start_as(path, "app", false, |_| Ok(())).unwrap();
        cut(&open);
        let deadline = Instant::now() + Duration::from_secs(20);
        while own.running(&heartbeat).is_ok() {
            assert!(Instant::now() < deadline, "a worker's plugin ends with it");
            thread::sleep(Duration::from_millis(5));
        }
    }
}
