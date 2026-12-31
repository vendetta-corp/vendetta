//! Which worker a thread works for. A process normally runs one worker, its
//! state in statics and its folders in the environment. A test runs several
//! (a host and its sandbox's worker, a coordinator and its workers) in one
//! process: each is an [`Instance`], and a thread working for one has
//! entered it.
//!
//! - [`instance_local!`] declares a static each instance has its own of;
//!   threads of no instance share the process's.
//! - [`var_os`] and [`var`] read the environment as the thread's instance sees
//!   it: its own variables over the process's; [`command`] gives a child the same.
//! - [`spawn`], [`Builder`], and [`scoped`] start a thread in the caller's
//!   instance; `std::thread`'s start one in none.
//!
//! Once a process made an instance, reading an instance local on a thread of
//! none panics: a thread started without its instance is a bug, never a
//! silently shared value.

use std::{
    any::Any,
    cell::RefCell,
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    marker::PhantomData,
    ops::Deref,
    process::Command,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle, Scope, ScopedJoinHandle},
};

/// The most instance locals a process has.
const SLOTS: usize = 2048;

/// Whether this process made an instance: then every thread reading an
/// instance local must be in one.
static MADE: AtomicBool = AtomicBool::new(false);
/// The next instance local's slot.
static NEXT: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static CURRENT: RefCell<Option<Arc<Instance>>> = const { RefCell::new(None) };
}

type Value = &'static (dyn Any + Send + Sync);

/// One worker's statics and environment.
pub struct Instance {
    name: String,
    /// Its variables over the process's: `None` unsets one.
    env: RwLock<BTreeMap<String, Option<OsString>>>,
    slots: Box<[OnceLock<Value>]>,
    /// Its time scale's bits (`f64`): what its timers are multiplied by.
    #[cfg(feature = "test-hooks")]
    time_scale: std::sync::atomic::AtomicU64,
    /// Ended by its test: its threads stop at their next beat.
    #[cfg(feature = "test-hooks")]
    ended: AtomicBool,
}

impl Instance {
    /// A new instance, with no locals yet and the process's environment.
    pub fn new(name: impl Into<String>) -> Arc<Self> {
        MADE.store(true, Ordering::Release);
        Arc::new(Self {
            name: name.into(),
            env: RwLock::default(),
            slots: (0..SLOTS).map(|_| OnceLock::new()).collect(),
            #[cfg(feature = "test-hooks")]
            time_scale: std::sync::atomic::AtomicU64::new(1f64.to_bits()),
            #[cfg(feature = "test-hooks")]
            ended: AtomicBool::new(false),
        })
    }

    /// Ends this instance, as its process ending would: [`ended`] reads
    /// true on its threads, whose watched loops stop at their next beat.
    #[cfg(feature = "test-hooks")]
    pub fn end(&self) {
        self.ended.store(true, Ordering::Release);
    }

    /// Multiplies this instance's timers by `scale` (below 1 in a test, so
    /// a 20 s window takes 20 ms at 0.001): read by [`time_scale`].
    #[cfg(feature = "test-hooks")]
    pub fn set_time_scale(&self, scale: f64) {
        self.time_scale.store(scale.to_bits(), Ordering::Relaxed);
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Sets `name` for this instance alone.
    pub fn set_var(&self, name: &str, value: impl Into<OsString>) {
        self.env
            .write()
            .unwrap()
            .insert(name.into(), Some(value.into()));
    }

    /// Unsets `name` for this instance alone, whatever the process has.
    pub fn remove_var(&self, name: &str) {
        self.env.write().unwrap().insert(name.into(), None);
    }

    /// `name` as this instance sees it.
    pub fn var_os(&self, name: &str) -> Option<OsString> {
        match self.env.read().unwrap().get(name) {
            Some(value) => value.clone(),
            None => std::env::var_os(name),
        }
    }

    /// Makes this the calling thread's instance until the guard drops.
    pub fn enter(self: &Arc<Self>) -> Entered {
        let previous = CURRENT.with(|current| current.replace(Some(self.clone())));
        Entered {
            previous,
            _thread: PhantomData,
        }
    }

    /// Runs `f` on this thread in this instance.
    pub fn run<R>(self: &Arc<Self>, f: impl FnOnce() -> R) -> R {
        let _entered = self.enter();
        f()
    }

    fn slot<T: Send + Sync + 'static>(&self, local: &Local<T>) -> &'static T {
        let value: Value = *self.slots[local.instance_slot()]
            .get_or_init(|| Box::leak(Box::new((local.init)())) as Value);
        value
            .downcast_ref::<T>()
            .expect("an instance local's slot holds its type")
    }
}

impl std::fmt::Debug for Instance {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Instance")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A thread's time in an instance; dropping it returns to the one before.
pub struct Entered {
    previous: Option<Arc<Instance>>,
    _thread: PhantomData<*const ()>,
}

impl Drop for Entered {
    fn drop(&mut self) {
        let previous = self.previous.take();
        CURRENT.with(|current| *current.borrow_mut() = previous);
    }
}

/// The calling thread's instance.
pub fn current() -> Option<Arc<Instance>> {
    CURRENT.with(|current| current.borrow().clone())
}

/// What the calling thread's instance set `name` to itself: `None` when it
/// left it to the process, `Some(None)` when it unset it.
pub fn own_var(name: impl AsRef<OsStr>) -> Option<Option<OsString>> {
    let name = name.as_ref().to_str()?;
    CURRENT.with(|current| {
        current
            .borrow()
            .as_ref()
            .and_then(|instance| instance.env.read().unwrap().get(name).cloned())
    })
}

/// What the calling thread's instance's timers are multiplied by: 1 but in
/// a test that set it ([`Instance::set_time_scale`], feature `test-hooks`).
#[cfg(feature = "test-hooks")]
pub fn time_scale() -> f64 {
    CURRENT.with(|current| {
        f64::from_bits(match current.borrow().as_ref() {
            Some(instance) => instance.time_scale.load(Ordering::Relaxed),
            None => PROCESS_TIME_SCALE.load(Ordering::Relaxed),
        })
    })
}

/// Whether the calling thread's instance was ended ([`Instance::end`]).
#[cfg(feature = "test-hooks")]
pub fn ended() -> bool {
    CURRENT.with(|current| {
        current
            .borrow()
            .as_ref()
            .is_some_and(|instance| instance.ended.load(Ordering::Acquire))
    })
}

/// Whether the calling thread's instance was ended: never without feature
/// `test-hooks`.
#[cfg(not(feature = "test-hooks"))]
pub const fn ended() -> bool {
    false
}

/// The time scale of threads of no instance.
#[cfg(feature = "test-hooks")]
static PROCESS_TIME_SCALE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0x3FF0_0000_0000_0000);

/// Multiplies the timers of threads of no instance by `scale`, as
/// [`Instance::set_time_scale`] does an instance's.
#[cfg(feature = "test-hooks")]
pub fn set_process_time_scale(scale: f64) {
    PROCESS_TIME_SCALE.store(scale.to_bits(), Ordering::Relaxed);
}

/// What the calling thread's instance's timers are multiplied by: always 1
/// without feature `test-hooks`.
#[cfg(not(feature = "test-hooks"))]
pub const fn time_scale() -> f64 {
    1.0
}

/// `name` as the calling thread's instance sees it.
pub fn var_os(name: impl AsRef<OsStr>) -> Option<OsString> {
    let name = name.as_ref();
    match own_var(name) {
        Some(own) => own,
        None => std::env::var_os(name),
    }
}

/// Every variable the calling thread's instance sees, as UTF-8: the
/// process's, overlaid with what the instance set or unset.
pub fn vars() -> Vec<(String, String)> {
    #[allow(clippy::disallowed_methods)]
    let mut all: BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    CURRENT.with(|current| {
        if let Some(instance) = current.borrow().as_ref() {
            for (name, value) in instance.env.read().unwrap().iter() {
                match value.as_ref().and_then(|value| value.to_str()) {
                    Some(value) => all.insert(name.clone(), value.to_owned()),
                    None => all.remove(name),
                };
            }
        }
    });
    all.into_iter().collect()
}

/// `name` as the calling thread's instance sees it, as UTF-8.
pub fn var(name: impl AsRef<OsStr>) -> Result<String, std::env::VarError> {
    var_os(name)
        .ok_or(std::env::VarError::NotPresent)?
        .into_string()
        .map_err(std::env::VarError::NotUnicode)
}

/// A command whose child has the calling thread's instance's environment.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(clippy::disallowed_methods)]
    let mut command = Command::new(program);
    apply(&mut command);
    command
}

/// `command`, to run in a transient systemd scope of its own under
/// `vendetta-jobs.slice`, named for `name`, when this process runs under
/// systemd and `systemd-run --scope` works here: heavy work (image builds,
/// pulls, git maintenance) is neither charged to nor bounded by the service
/// that started it, page cache included. The child is the same process, its
/// pipes and exit status as before; elsewhere `command` is returned as it is.
pub fn own_unit(command: Command, name: &str) -> Command {
    scope(command, name, &["--slice=vendetta-jobs.slice".to_owned()])
}

/// The innermost slice of the user manager's that a process runs in, from its
/// `/proc/PID/cgroup`.
pub fn slice_of(cgroup: &str) -> Option<&str> {
    let path = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?;
    let (_, inside) = path.split_once(".service/")?;
    inside
        .split('/')
        .take_while(|part| part.ends_with(".slice"))
        .last()
}

/// As [`own_unit`], for what goes on when this service ends and is no job of its: in the slice
/// this process is in. As in the service, one process that runs out of memory there ends no other.
pub fn own_scope(command: Command, name: &str) -> Command {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let mut properties = vec!["--property=KillMode=process".to_owned()];
    properties.extend(slice_of(&cgroup).map(|slice| format!("--slice={slice}")));
    scope(command, name, &properties)
}

fn scope(command: Command, name: &str, properties: &[String]) -> Command {
    if !scopes_work() {
        return command;
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let unit: String = format!("vendetta-{name}-{}-{n}", std::process::id())
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    #[allow(clippy::disallowed_methods)]
    let mut scoped = Command::new("systemd-run");
    scoped
        .args(["--user", "--scope", "--quiet", "--collect"])
        .args(properties)
        .arg(format!("--unit={unit}"))
        // Else it is the whole command line.
        .arg(format!("--description={unit}"))
        .arg("--")
        .arg(command.get_program())
        .args(command.get_args());
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => scoped.env(key, value),
            None => scoped.env_remove(key),
        };
    }
    if let Some(dir) = command.get_current_dir() {
        scoped.current_dir(dir);
    }
    scoped
}

const SCOPE_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

fn scope_probe_timeout() -> std::time::Duration {
    std::env::var("VENDETTA_TEST_SCOPE_PROBE_MS")
        .ok()
        .and_then(|millis| millis.parse().ok())
        .map_or(SCOPE_PROBE_TIMEOUT, std::time::Duration::from_millis)
}

fn probe_systemd_run(program: &str, timeout: std::time::Duration) -> bool {
    #[allow(clippy::disallowed_methods)]
    let Ok(mut child) = Command::new(program)
        .args(["--user", "--scope", "--quiet", "--collect"])
        .arg("--slice=vendetta-jobs.slice")
        .arg("true")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Whether [`own_unit`] puts a command in a scope of its own: under a
/// systemd service, where one tried scope worked. Asked once with a bounded
/// timeout so a hung user bus never stalls the caller.
pub fn scopes_work() -> bool {
    static WORKS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WORKS.get_or_init(|| {
        std::env::var_os("INVOCATION_ID").is_some()
            && probe_systemd_run("systemd-run", scope_probe_timeout())
    })
}

/// Gives `command`'s child the calling thread's instance's environment.
pub fn apply(command: &mut Command) {
    let Some(instance) = current() else {
        return;
    };
    for (name, value) in instance.env.read().unwrap().iter() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
}

/// `f`, to run in the calling thread's instance wherever it runs.
pub fn carry<T>(f: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let instance = current();
    move || {
        let _entered = instance.as_ref().map(Instance::enter);
        f()
    }
}

/// [`std::thread::spawn`], in the caller's instance.
pub fn spawn<F, T>(f: F) -> JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    Builder::new().spawn(f).expect("failed to spawn thread")
}

/// [`std::thread::Scope::spawn`], in the caller's instance.
pub fn scoped<'scope, F, T>(scope: &'scope Scope<'scope, '_>, f: F) -> ScopedJoinHandle<'scope, T>
where
    F: FnOnce() -> T + Send + 'scope,
    T: Send + 'scope,
{
    #[allow(clippy::disallowed_methods)]
    scope.spawn(carry(f))
}

/// [`std::thread::Builder`], whose threads start in the caller's instance.
#[derive(Debug)]
#[must_use]
pub struct Builder(thread::Builder);

impl Default for Builder {
    fn default() -> Self {
        Self::new()
    }
}

impl Builder {
    pub fn new() -> Self {
        Self(thread::Builder::new())
    }

    pub fn name(self, name: String) -> Self {
        Self(self.0.name(name))
    }

    pub fn stack_size(self, size: usize) -> Self {
        Self(self.0.stack_size(size))
    }

    pub fn spawn<F, T>(self, f: F) -> std::io::Result<JoinHandle<T>>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        #[allow(clippy::disallowed_methods)]
        self.0.spawn(carry(f))
    }

    pub fn spawn_scoped<'scope, F, T>(
        self,
        scope: &'scope Scope<'scope, '_>,
        f: F,
    ) -> std::io::Result<ScopedJoinHandle<'scope, T>>
    where
        F: FnOnce() -> T + Send + 'scope,
        T: Send + 'scope,
    {
        #[allow(clippy::disallowed_methods)]
        self.0.spawn_scoped(scope, carry(f))
    }
}

/// A static each instance has its own of; see [`instance_local!`].
pub struct Local<T> {
    name: &'static str,
    init: fn() -> T,
    /// The process's, for threads of no instance.
    process: OnceLock<T>,
    /// Its slot in each instance, plus one; 0 before its first read.
    index: AtomicUsize,
}

impl<T: Send + Sync + 'static> Local<T> {
    #[doc(hidden)]
    pub const fn new(name: &'static str, init: fn() -> T) -> Self {
        Self {
            name,
            init,
            process: OnceLock::new(),
            index: AtomicUsize::new(0),
        }
    }

    fn instance_slot(&self) -> usize {
        let index = self.index.load(Ordering::Acquire);
        if index != 0 {
            return index - 1;
        }
        let new = NEXT.fetch_add(1, Ordering::Relaxed);
        assert!(new < SLOTS, "more than {SLOTS} instance locals");
        match self
            .index
            .compare_exchange(0, new + 1, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => new,
            Err(taken) => taken - 1,
        }
    }

    /// The calling thread's instance's value; `Deref` gives it too. Named so
    /// no method of `T` is shadowed.
    pub fn instance_value(&self) -> &T {
        let own = CURRENT.with(|current| {
            current
                .borrow()
                .as_ref()
                .map(|instance| instance.slot(self))
        });
        if let Some(own) = own {
            return own;
        }
        assert!(
            !MADE.load(Ordering::Acquire),
            "{} read on a thread of no instance: start threads with vendetta_instance::spawn",
            self.name
        );
        self.process.get_or_init(self.init)
    }
}

impl<T: Send + Sync + 'static> Deref for Local<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.instance_value()
    }
}

/// `static NAME: TYPE = INIT;`, each instance having its own, made by
/// `INIT` at its first read there; used as the value through `Deref`.
#[macro_export]
macro_rules! instance_local {
    ($(#[$attr:meta])* $vis:vis static $name:ident: $t:ty = $init:expr;) => {
        $(#[$attr])*
        $vis static $name: $crate::Local<$t> = $crate::Local::new(stringify!($name), || $init);
    };
}

#[cfg(test)]
mod tests;
