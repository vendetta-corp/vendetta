//! A fleet in one test process: an in-process coordinator, this process's
//! own worker joined to it, and stand-in workers that link as a worker does
//! and answer the coordinator's channels from a script. In place of the
//! integration tests that ran each as a process of an itest build.
//!
//! Each is an instance of its own (`docs/dev/instances.md`), with its own
//! home and XDG folders, as on hosts of their own.

mod credentials;
mod hosts;
mod leases;
mod schedules;

use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_base::link::{
    Link, drive,
    wire::{Line, Own},
};
use vendetta_coordinator::coordinator::{client, serve};
use vendetta_instance::Instance;
use vendetta_protocol::rpc::coordinator::{Join, Joined, LINK_PROTOCOL, LinkHello};

/// How long a wait for something the fleet does takes at most.
pub(crate) const WAIT: Duration = Duration::from_secs(20);

/// Waits until `check` gives a value, or fails with `what`.
pub(crate) fn wait<T>(what: impl Fn() -> String, mut check: impl FnMut() -> Option<T>) -> T {
    wait_for(WAIT, what, &mut check)
}

pub(crate) fn wait_for<T>(
    within: Duration,
    what: impl Fn() -> String,
    check: &mut impl FnMut() -> Option<T>,
) -> T {
    let deadline = Instant::now() + within;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "{}", what());
        thread::sleep(Duration::from_millis(20));
    }
}

/// Sets this test process's timers, before any thread reads them.
pub(crate) fn timers(timers: &[(&str, &str)]) {
    for (name, value) in timers {
        // SAFETY: called first in a test, before it starts a thread; nextest
        // runs each test in a process of its own.
        unsafe { std::env::set_var(format!("VENDETTA_TEST_{name}_MS"), value) };
    }
}

/// The coordinator, in this process, behind a cut-able loopback relay:
/// [`Coordinator::cut`] is the coordinator down as its workers see it.
pub(crate) struct Coordinator {
    /// Where this process's worker dials it: through the relay.
    pub url: String,
    /// Where stand-ins dial it: never cut.
    pub direct: String,
    relay: Arc<Relay>,
    pub world: crate::world::coordinator::Coordinator,
}

impl Coordinator {
    /// Runs one, `extra` following its `[coordinator]` table.
    pub(crate) fn start(extra: &str) -> Self {
        let world = crate::world::coordinator::Coordinator::start("coordinator", extra);
        let direct = world.url();
        let relay = Relay::start(direct.trim_start_matches("http://").parse().unwrap());
        Self {
            url: format!("http://{}", relay.address),
            direct,
            relay,
            world,
        }
    }

    pub(crate) fn call(&self, method: &str, params: Value) -> Value {
        self.world
            .call(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    }

    /// A single-use code for a worker named `name`.
    pub(crate) fn invite(&self, name: &str) -> String {
        self.world.invite(name).unwrap()
    }

    /// Its workers' links end, and none links again until [`Self::restore`].
    pub(crate) fn cut(&self) {
        self.relay.cut(true);
    }

    pub(crate) fn restore(&self) {
        self.relay.cut(false);
    }
}

/// A loopback TCP relay to the coordinator's listener that can be cut.
struct Relay {
    address: std::net::SocketAddr,
    cut: AtomicBool,
    open: Mutex<Vec<TcpStream>>,
}

impl Relay {
    fn start(inner: std::net::SocketAddr) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = Arc::new(Self {
            address: listener.local_addr().unwrap(),
            cut: AtomicBool::new(false),
            open: Mutex::new(Vec::new()),
        });
        let shared = relay.clone();
        thread::spawn(move || {
            for outer in listener.incoming().flatten() {
                if shared.cut.load(Ordering::Acquire) {
                    let _ = outer.shutdown(Shutdown::Both);
                    continue;
                }
                let Ok(inner) = TcpStream::connect(inner) else {
                    continue;
                };
                let _ = outer.set_nodelay(true);
                let _ = inner.set_nodelay(true);
                {
                    let mut open = shared.open.lock().unwrap();
                    open.push(outer.try_clone().unwrap());
                    open.push(inner.try_clone().unwrap());
                }
                for (mut from, mut to) in [
                    (outer.try_clone().unwrap(), inner.try_clone().unwrap()),
                    (inner, outer),
                ] {
                    thread::spawn(move || {
                        let mut buffer = [0u8; 64 * 1024];
                        loop {
                            match from.read(&mut buffer) {
                                Ok(0) | Err(_) => break,
                                Ok(read) => {
                                    if to.write_all(&buffer[..read]).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                        let _ = to.shutdown(Shutdown::Both);
                        let _ = from.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        relay
    }

    fn cut(&self, cut: bool) {
        self.cut.store(cut, Ordering::Release);
        if cut {
            for stream in self.open.lock().unwrap().drain(..) {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }
}

/// A worker of the test's ([`crate::world::worker::Worker`]) that joins.
pub(crate) struct Worker(pub crate::world::worker::Worker);

impl Worker {
    pub(crate) fn start(name: &str, config: &str) -> Self {
        Self(crate::world::worker::Worker::start(name, config))
    }

    pub(crate) fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    }

    pub(crate) fn try_call(&self, method: &str, params: Value) -> Result<Value> {
        self.0.call(method, params)
    }

    /// `method` as its owner's terminal calls it.
    pub(crate) fn owner(&self, method: &str, params: Value) -> Value {
        self.0
            .owner(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    }

    /// A secrets method as its owner's terminal asks it.
    pub(crate) fn secret(&self, method: &str, params: Value) -> Result<Value> {
        self.0.run(|| {
            vendetta_secrets::methods::serve(
                vendetta_people::secrets::worker(),
                method,
                params,
                Ok(vendetta_secrets::Who::Owner),
                &AtomicBool::new(false),
            )
        })
    }

    /// Its Secrets page, as its owner's `ui_page` reads it.
    pub(crate) fn secrets_page(&self) -> Result<Value> {
        self.0.run(|| {
            crate::worker::own_ui::republish()?;
            Ok(serde_json::to_value(vendetta_plugins::ui::read_page(
                vendetta_plugins::ui::WORKER,
                vendetta_secrets::page::PAGE,
                None,
            )?)?)
        })
    }

    /// Its owner presses `press` on its Secrets page, as `ui_call` does.
    pub(crate) fn press_secrets(&self, press: &Value) -> Result<Value> {
        self.0.run(|| {
            let secrets = vendetta_people::secrets::worker();
            let (_, action, args) = vendetta_plugins::ui::worker_action(press)?;
            let status = vendetta_secrets::page::cached_status();
            vendetta_secrets::page::act(
                secrets,
                &vendetta_secrets::Who::Owner,
                &action,
                &args,
                status.as_ref(),
            )
        })
    }

    /// Its state folder.
    pub(crate) fn state(&self) -> PathBuf {
        self.0.state()
    }

    /// `vendetta coordinator join` as `name`, through the relay: its id,
    /// once linked.
    pub(crate) fn join(&self, coordinator: &Coordinator, name: &str) -> String {
        self.0
            .join_at(&coordinator.world, &coordinator.url, name)
            .unwrap()
    }

    /// `coordinator_status`.
    pub(crate) fn status(&self) -> Value {
        self.call("coordinator_status", json!({}))
    }
}

/// What a stand-in worker answers on a channel the coordinator opens.
pub(crate) type Answer = Arc<dyn Fn(&str, Value) -> Result<Value> + Send + Sync>;

/// A worker the test plays: joined with its own code, linked by hand,
/// its channels answered by a script.
pub(crate) struct StandIn {
    pub id: String,
    pub token: String,
    pub name: String,
    instance: Arc<Instance>,
    _dir: tempfile::TempDir,
}

impl StandIn {
    pub(crate) fn join(coordinator: &Coordinator, name: &str) -> Self {
        Self::join_with(coordinator, &coordinator.invite(name), name)
    }

    /// Joins with `code`, asking to be `name`.
    pub(crate) fn join_with(coordinator: &Coordinator, code: &str, name: &str) -> Self {
        let code = code.to_owned();
        let (dir, instance) = crate::world::worker::folders(name);
        let _entered = instance.enter();
        let key = |seed: u8| {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode([seed; 32])
        };
        let answer = client::one_exchange(
            &coordinator.direct,
            Own::Join(Join {
                code,
                name: name.into(),
                os: "linux".into(),
                arch: "x86_64".into(),
                tags: Vec::new(),
                version: "0".into(),
                revision: None,
                build: "stand-in".into(),
                identity_pub: key(name
                    .bytes()
                    .fold(7u8, |seed, byte| seed.wrapping_mul(31).wrapping_add(byte))),
                seal_pub: key(name
                    .bytes()
                    .fold(7u8, |seed, byte| seed.wrapping_mul(31).wrapping_add(byte))
                    .wrapping_add(1)),
            }),
        )
        .unwrap();
        let Own::Joined(Joined { worker_id, token }) = answer else {
            panic!("{name} did not join: {answer:?}");
        };
        drop(_entered);
        Self {
            id: worker_id,
            token,
            name: name.into(),
            instance,
            _dir: dir,
        }
    }

    /// A link of `worker`'s own, with its enrollment, beside the one it keeps.
    pub(crate) fn of(worker: &Worker, name: &str) -> Self {
        let enrollment = worker
            .0
            .run(|| vendetta_base::enrollment::enrollment().unwrap());
        let (dir, instance) = crate::world::worker::folders(name);
        Self {
            id: enrollment.worker_id,
            token: enrollment.token,
            name: name.into(),
            instance,
            _dir: dir,
        }
    }

    /// Links it, answering the coordinator's channels with `answer`.
    pub(crate) fn link(&self, coordinator: &Coordinator, answer: Answer) -> Linked {
        let _entered = self.instance.enter();
        let mut socket = client::dial(&coordinator.direct, WAIT).unwrap();
        serve::send(
            &mut socket,
            &Line::Other(Own::Hello(LinkHello {
                worker_id: self.id.clone(),
                token: self.token.clone(),
                protocol: LINK_PROTOCOL,
                version: "0".into(),
                revision: None,
                build: "stand-in".into(),
                app_url: None,
            })),
        )
        .unwrap();
        client::tick(&socket, Duration::from_millis(100)).unwrap();
        match client::answer(&mut socket, WAIT).unwrap() {
            Own::Welcome { worker_id, .. } if worker_id == self.id => {}
            other => panic!("{} was not welcome: {other:?}", self.name),
        }
        serve::prepare(client::tcp(&socket).unwrap()).unwrap();
        let accept = Box::new(move || {
            let (near, far) = std::os::unix::net::UnixStream::pair()?;
            let answer = answer.clone();
            vendetta_instance::spawn(move || {
                let _ = vendetta_base::link::serve_frames(far, move |method, params| {
                    answer(method, params)
                });
            });
            Ok(near)
        });
        let (link, lines) = Link::new(vendetta_link::Side::Dialer, accept, Box::new(|_| {}));
        let heard = Arc::new((Mutex::new(Vec::<Own>::new()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        {
            let (link, heard, stop) = (link.clone(), heard.clone(), stop.clone());
            vendetta_instance::Builder::new()
                .name("stand-in link".into())
                .spawn(move || {
                    let fd = std::os::fd::AsRawFd::as_raw_fd(client::tcp(&socket).unwrap());
                    let _ = drive(
                        &mut socket,
                        fd,
                        Duration::from_millis(20),
                        &link,
                        &lines,
                        |own| {
                            heard.0.lock().unwrap().push(own);
                            heard.1.notify_all();
                            Ok(())
                        },
                        || Ok(!stop.load(Ordering::Acquire)),
                    );
                    let _ = socket.close(None);
                    let _ = socket.flush();
                })
                .unwrap();
        }
        Linked {
            link,
            heard,
            stop,
            instance: self.instance.clone(),
        }
    }
}

/// A stand-in's live link.
pub(crate) struct Linked {
    pub link: Arc<Link>,
    instance: Arc<Instance>,
    heard: Arc<(Mutex<Vec<Own>>, Condvar)>,
    stop: Arc<AtomicBool>,
}

impl Linked {
    /// A call on a channel of its own, as a worker's lease calls are.
    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.instance
            .run(|| self.link.lease()?.call(method, params, WAIT))
    }

    /// The last line it heard for which `pick` gives a value, waiting for one.
    pub(crate) fn heard<T>(&self, pick: impl Fn(&Own) -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        let mut heard = self.heard.0.lock().unwrap();
        loop {
            if let Some(found) = heard.iter().rev().find_map(&pick) {
                return found;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "The stand-in heard nothing that matched");
            heard = self.heard.1.wait_timeout(heard, left).unwrap().0;
        }
    }

    pub(crate) fn close(&self) {
        self.stop.store(true, Ordering::Release);
        self.instance.run(|| self.link.close());
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        self.close();
    }
}

/// A stand-in's answer to every channel: refused.
pub(crate) fn refuse_all() -> Answer {
    Arc::new(|method, _| bail!("The stand-in serves no {method}"))
}

/// Whether `pid` runs.
pub(crate) fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 checks only.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// The last pid a scripted plugin wrote to `path`, while it runs.
pub(crate) fn running(path: &std::path::Path) -> Option<i32> {
    let text = std::fs::read_to_string(path).ok()?;
    let pid: i32 = text.split_whitespace().last()?.parse().ok()?;
    alive(pid).then_some(pid)
}
