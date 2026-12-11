//! Hang detection for long-running loops.

use std::{
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Exit status of a process whose loop stopped making progress.
pub const HUNG: i32 = 102;

/// Proof that a loop still makes progress. Beat once per iteration; if any live
/// heartbeat stays quiet past its limit the process exits, so its supervisor
/// restarts it. Dropping the heartbeat ends the watch.
pub struct Heartbeat(Arc<Watch>);

struct Watch {
    name: String,
    limit: Duration,
    last: AtomicU64,
}

static WATCHES: Mutex<Vec<Weak<Watch>>> = Mutex::new(Vec::new());

fn now() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

impl Heartbeat {
    pub fn new(name: impl Into<String>, limit: Duration) -> Self {
        let watch = Arc::new(Watch {
            name: name.into(),
            limit,
            last: AtomicU64::new(now()),
        });
        let mut watches = WATCHES.lock().unwrap();
        static MONITOR: OnceLock<()> = OnceLock::new();
        MONITOR.get_or_init(|| {
            few_arenas();
            vendetta_instance::Builder::new()
                .name("watchdog".into())
                .spawn(monitor)
                .expect("start watchdog");
        });
        watches.push(Arc::downgrade(&watch));
        Self(watch)
    }

    pub fn beat(&self) {
        // A test ended this loop's instance: the loop goes no further, as
        // its process would have ended, and is never taken for hung.
        if vendetta_instance::ended() {
            self.0.last.store(u64::MAX, Ordering::Release);
            loop {
                thread::park();
            }
        }
        self.0.last.store(now(), Ordering::Release);
    }
}

/// The first watch quiet past its limit at `now`, with how long it was quiet.
fn hung(watches: &[Arc<Watch>], now: u64) -> Option<(&str, Duration)> {
    watches.iter().find_map(|watch| {
        let quiet = Duration::from_millis(now.saturating_sub(watch.last.load(Ordering::Acquire)));
        (quiet > watch.limit).then_some((watch.name.as_str(), quiet))
    })
}

/// How often freed heap memory goes back to the system.
const TRIM: Duration = Duration::from_secs(60);

/// Keeps glibc's allocator to one arena. By default each thread that
/// allocates gets its own, up to eight per core, and each keeps the freed
/// memory of its busiest moment: a process with dozens of threads, as the
/// worker and its plugins are, holds several times what it uses. Even two
/// split the worker's free memory between them; its threads mostly wait, so
/// one arena's lock costs nothing measurable. Large
/// buffers, such as a recording's frame, always get their own mapping, given
/// back when freed: glibc otherwise raises that bound after the first one is
/// freed and serves the next from the heap, which keeps them. Call first in
/// `main`; a process with a [`Heartbeat`] calls it when its first one starts.
pub fn few_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
        libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE);
    }
}

/// The size from which an allocation gets its own mapping.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const LARGE: libc::c_int = 256 * 1024;

/// Hands the heap's free pages back to the system.
fn trim_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The monitor's finished checks, which a test waits on.
#[cfg(test)]
static CHECKS: AtomicU64 = AtomicU64::new(0);

fn monitor() {
    let mut trimmed = Instant::now();
    loop {
        #[cfg(test)]
        CHECKS.fetch_add(1, Ordering::AcqRel);
        thread::sleep(Duration::from_millis(250));
        if trimmed.elapsed() >= TRIM {
            trim_heap();
            trimmed = Instant::now();
        }
        let live: Vec<_> = {
            let mut watches = WATCHES.lock().unwrap();
            watches.retain(|watch| watch.strong_count() > 0);
            watches.iter().filter_map(Weak::upgrade).collect()
        };
        if let Some((name, quiet)) = hung(&live, now()) {
            eprintln!(
                "{name} made no progress for {}s; exiting so it restarts",
                quiet.as_secs()
            );
            std::process::exit(HUNG);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_watches_quiet_past_their_limit_are_hung() {
        let watch = |name: &str, limit, last| {
            Arc::new(Watch {
                name: String::from(name),
                limit: Duration::from_millis(limit),
                last: AtomicU64::new(last),
            })
        };
        let watches = [watch("slow", 10_000, 0), watch("fast", 100, 900)];
        assert_eq!(hung(&watches, 1_000), None);
        assert_eq!(
            hung(&watches, 1_200),
            Some(("fast", Duration::from_millis(300)))
        );
    }

    /// Run in a child by `a_hung_loop_exits_the_process`.
    #[test]
    #[ignore]
    fn hung_child() {
        if vendetta_instance::var_os("VENDETTA_WATCHDOG_CHILD").is_none() {
            return;
        }
        let beating = Heartbeat::new("beating", Duration::from_secs(60));
        let _hung = Heartbeat::new("hung", Duration::from_millis(100));
        for _ in 0..100 {
            beating.beat();
            // sleep-ok: the stand-in loop beats on its own pace while another stays hung.
            thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn a_hung_loop_exits_the_process() {
        let started = Instant::now();
        let output = vendetta_instance::command(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "watchdog::tests::hung_child",
                "--ignored",
                "--nocapture",
            ])
            .env("VENDETTA_WATCHDOG_CHILD", "1")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(HUNG));
        assert!(started.elapsed() < Duration::from_secs(5));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("hung made no progress"), "{stderr}");
        assert!(!stderr.contains("beating made"), "{stderr}");
    }

    #[test]
    fn dropped_heartbeats_are_not_watched() {
        drop(Heartbeat::new("dropped", Duration::ZERO));
        // A whole check begun after the drop leaves the process running.
        let after = CHECKS.load(Ordering::Acquire) + 2;
        let deadline = Instant::now() + Duration::from_secs(10);
        while CHECKS.load(Ordering::Acquire) < after {
            assert!(Instant::now() < deadline, "the watchdog never checked");
            thread::sleep(Duration::from_millis(10));
        }
    }
}
