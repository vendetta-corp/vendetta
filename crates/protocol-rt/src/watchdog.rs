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
            few_arenas(ARENAS);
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

    /// Does `work` as one step of the loop, a beat before and after it: every
    /// call to another process it makes, asked again or not, ends well before
    /// the loop would count as hung ([`crate::deadline::by`]).
    pub fn step<T>(&self, work: impl FnOnce() -> T) -> T {
        self.beat();
        let done = crate::deadline::by(Instant::now() + self.0.limit * 3 / 4, work);
        self.beat();
        done
    }
}

/// The first watch quiet past its limit at `now`, with how long it was quiet.
fn hung(watches: &[Arc<Watch>], now: u64) -> Option<(&str, Duration)> {
    watches.iter().find_map(|watch| {
        let quiet = Duration::from_millis(now.saturating_sub(watch.last.load(Ordering::Acquire)));
        (quiet > watch.limit).then_some((watch.name.as_str(), quiet))
    })
}

/// How often freed heap memory goes back to the system. Each arena keeps
/// what its threads freed until then: every 5 s rather than each minute, the
/// worker's twelve held 5-10 MB less under the bench's load, for a trim of
/// ~0.6 ms (`server_bench`, PERFORMANCE.md).
const TRIM: Duration = Duration::from_secs(5);

/// Keeps glibc's allocator to `most` arenas: [`ARENAS`], or
/// [`WORKER_ARENAS`] in the worker. By default each thread that allocates
/// gets its own, up to eight per core, and each keeps the freed memory of its
/// busiest moment: a process with dozens of threads, as the worker and its
/// plugins are, holds several times what it uses. Too few arenas and threads
/// serving control calls at once wait on each other's malloc lock (#349):
/// under concurrent control calls the worker with four arenas waited
/// ~220,000 times a second, with eight ~12,000, for ~4 MB of heap; plugins
/// showed no such waits (numbers in PERFORMANCE.md). Large buffers, such as a
/// recording's frame, always get their own mapping, given back when freed:
/// glibc otherwise raises that bound after the first one is freed and serves
/// the next from the heap, which keeps them. Call first in `main`, before any
/// thread allocates: glibc keeps the cap its threads first met. The first
/// call wins; a process with a [`Heartbeat`] calls it with [`ARENAS`] when
/// its first one starts.
pub fn few_arenas(most: i32) {
    static SET: OnceLock<()> = OnceLock::new();
    SET.get_or_init(|| {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        unsafe {
            libc::mallopt(libc::M_ARENA_MAX, most);
            libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE);
        }
        #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
        let _ = most;
    });
}

/// The most glibc arenas a process uses.
pub const ARENAS: i32 = 4;
/// The worker's: its control calls run at once on pool threads that serve any
/// connection, and at eight those threads waited on each other's malloc lock.
pub const WORKER_ARENAS: i32 = 12;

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
    fn a_steps_calls_end_before_its_loop_counts_as_hung() {
        let limit = Duration::from_secs(120);
        let heartbeat = Heartbeat::new("step", limit);
        let left = heartbeat.step(crate::deadline::left).unwrap();
        assert!(left > Duration::ZERO && left < limit, "{left:?}");
        assert_eq!(crate::deadline::left(), None);
    }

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

    /// Run in a child by `threads_spread_over_the_arenas_allowed`: a fresh process,
    /// whose arenas no other test made.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    #[ignore]
    fn arenas_child() {
        let Some(most) = vendetta_instance::var_os("VENDETTA_ARENAS_CHILD") else {
            return;
        };
        few_arenas(most.to_str().unwrap().parse().unwrap());
        let ready = std::sync::Barrier::new(17);
        thread::scope(|scope| {
            for _ in 0..16 {
                scope.spawn(|| {
                    let held = vec![0u8; 1024];
                    ready.wait();
                    ready.wait();
                    drop(held);
                });
            }
            ready.wait();
            let mut text: *mut libc::c_char = std::ptr::null_mut();
            let mut size = 0;
            // SAFETY: the stream writes into a buffer glibc allocates, freed below.
            unsafe {
                let stream = libc::open_memstream(&mut text, &mut size);
                libc::malloc_info(0, stream);
                libc::fclose(stream);
                let info = std::ffi::CStr::from_ptr(text)
                    .to_string_lossy()
                    .into_owned();
                libc::free(text.cast());
                println!("arenas {}", info.matches("<heap nr=").count());
            }
            ready.wait();
        });
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn threads_spread_over_the_arenas_allowed() {
        // The worker's twelve, everyone else's four.
        for (most, want) in [(WORKER_ARENAS, "arenas 12\n"), (ARENAS, "arenas 4\n")] {
            let output = vendetta_instance::command(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "watchdog::tests::arenas_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env("VENDETTA_ARENAS_CHILD", most.to_string())
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(stdout.contains(want), "{most}: {stdout}");
        }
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
