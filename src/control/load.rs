//! Counters of the worker's costliest repeated reads, logged as rates once a
//! minute while any moved: what a burst of events makes the worker do, and
//! what processor time the control methods it served took.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Count {
    /// The list order recomputed.
    ListOrder,
    /// The list order read one of its listings: its own or the fleet's,
    /// agents or history.
    ListOrderRead(&'static str),
    /// This worker asked the fleet, through the coordinator, for a listing.
    Asked(&'static str),
    /// This worker answered a call relayed by the coordinator for another worker.
    Answered(&'static str),
    /// A listing reused the fleet's answer kept since its last change.
    Kept(&'static str),
    /// The whole of one of this worker's own listings built.
    Built(&'static str),
    /// The process table and the terminals read whole.
    Scanned,
    /// A control request served: its method, and the plugin or program that asked.
    Served(&'static str, &'static str),
}

impl Count {
    fn label(&self) -> String {
        match self {
            Self::ListOrder => "list order recomputed".into(),
            Self::ListOrderRead(what) => format!("list order read {what}"),
            Self::Asked(method) => format!("asked the fleet {method}"),
            Self::Answered(method) => format!("answered the fleet {method}"),
            Self::Kept(method) => format!("reused the fleet {method}"),
            Self::Built(method) => format!("built {method}"),
            Self::Scanned => "scanned the processes".into(),
            Self::Served(method, caller) => format!("served {method} to {caller}"),
        }
    }
}

/// How often the counts are logged; `VENDETTA_TEST_LOAD_LOG_MS` for an owned test worker.
pub(crate) fn every() -> Duration {
    vendetta_protocol::timer("LOAD_LOG", Duration::from_secs(60))
}

vendetta_instance::instance_local! {
    /// The counts since they were last logged, and when that was.
    static COUNTS: Mutex<(BTreeMap<Count, Total>, Option<Instant>)> =
        Mutex::new((BTreeMap::new(), None));
}

/// How often something counted happened, and the processor time it took where
/// that is measured.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Total {
    n: u64,
    cpu: Duration,
}

/// Counts one of `count`.
pub(crate) fn count(count: Count) {
    COUNTS.lock().unwrap().0.entry(count).or_default().n += 1;
}

/// How many of `count` there were since the counts were last logged.
#[cfg(test)]
pub(crate) fn counted(count: Count) -> u64 {
    let counts = COUNTS.lock().unwrap();
    counts.0.get(&count).map_or(0, |total| total.n)
}

/// Counts one of `count` when dropped, with the processor time this thread
/// used since [`Timed::start`].
pub(crate) struct Timed {
    count: Count,
    since: Duration,
}

impl Timed {
    pub(crate) fn start(count: Count) -> Self {
        Self {
            count,
            since: thread_cpu(),
        }
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        let cpu = thread_cpu().saturating_sub(self.since);
        let mut counts = COUNTS.lock().unwrap();
        let total = counts.0.entry(self.count).or_default();
        total.n += 1;
        total.cpu += cpu;
    }
}

/// The processor time this thread has used.
fn thread_cpu() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: writes the timespec it is given.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) } != 0 {
        return Duration::ZERO;
    }
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// The methods whose relayed calls are counted: a fixed name each, so a
/// count never allocates.
pub(crate) fn method(name: &str) -> &'static str {
    match name {
        "list_agents" => "list_agents",
        "list_history" => "list_history",
        "list_sandboxes" => "list_sandboxes",
        "list_projects" => "list_projects",
        "overview" => "overview",
        "launch_options" => "launch_options",
        _ => "other",
    }
}

/// The most distinct names [`name`] keeps; any past them counts as `other`.
const NAMES: usize = 512;

/// The longest name [`name`] keeps.
const NAME_BYTES: usize = 64;

/// Method `text` as the schema names it, or `other` for one no method has:
/// whatever a caller sends counts under a name it cannot choose.
pub(crate) fn served(text: &str) -> &'static str {
    static METHODS: std::sync::OnceLock<std::collections::HashSet<&'static str>> =
        std::sync::OnceLock::new();
    METHODS
        .get_or_init(|| vendetta_protocol::schema::methods().into_iter().collect())
        .get(text)
        .copied()
        .unwrap_or("other")
}

/// `text` as a name kept for the process's life, so a count never allocates
/// after its first: callers' plugins and programs are few.
pub(crate) fn name(text: &str) -> &'static str {
    if text.len() > NAME_BYTES {
        return "other";
    }
    vendetta_instance::instance_local! {
        static KEPT: Mutex<std::collections::HashSet<&'static str>> =
            Mutex::new(std::collections::HashSet::new());
    }
    let mut kept = KEPT.lock().unwrap();
    if let Some(name) = kept.get(text) {
        return name;
    }
    if kept.len() >= NAMES {
        return "other";
    }
    let name: &'static str = Box::leak(text.to_owned().into_boxed_str());
    kept.insert(name);
    name
}

/// How many of the served methods that took the most processor time a line names.
const SERVED: usize = 12;

/// Logs the counts once `every` ([`every`]) has passed since the last
/// time, when any moved: `Load over 60.0 s: list order recomputed 12 (0.20/s), …`.
pub(crate) fn log_when_due(every: Duration) {
    if let Some(line) = due(Instant::now(), every) {
        eprintln!("{line}");
    }
}

fn due(now: Instant, every: Duration) -> Option<String> {
    let mut counts = COUNTS.lock().unwrap();
    let since = *counts.1.get_or_insert(now);
    let over = now.saturating_duration_since(since);
    if over < every {
        return None;
    }
    counts.1 = Some(now);
    let taken = std::mem::take(&mut counts.0);
    drop(counts);
    line(&taken, over)
}

/// The log line of `counts` over `over`, or none when nothing was counted.
fn line(counts: &BTreeMap<Count, Total>, over: Duration) -> Option<String> {
    if counts.is_empty() {
        return None;
    }
    let seconds = over.as_secs_f64().max(0.001);
    let rate = |n: u64| n as f64 / seconds;
    // Of one core, as `top` shows it.
    let share = |cpu: Duration| 100.0 * cpu.as_secs_f64() / seconds;
    let (mut served, rest): (Vec<_>, Vec<_>) = counts
        .iter()
        .partition(|(count, _)| matches!(count, Count::Served(..)));
    let mut parts: Vec<String> = rest
        .into_iter()
        .map(|(count, total)| format!("{} {} ({:.2}/s)", count.label(), total.n, rate(total.n)))
        .collect();
    let part = |label: &str, total: Total| {
        format!(
            "{label} {} ({:.2}/s, {:.1}% CPU)",
            total.n,
            rate(total.n),
            share(total.cpu)
        )
    };
    served.sort_by(|left, right| {
        (right.1.cpu, right.1.n)
            .cmp(&(left.1.cpu, left.1.n))
            .then(left.0.cmp(right.0))
    });
    parts.extend(
        served
            .iter()
            .take(SERVED)
            .map(|(count, total)| part(&count.label(), **total)),
    );
    if served.len() > SERVED {
        let others = served[SERVED..]
            .iter()
            .fold(Total::default(), |sum, (_, total)| Total {
                n: sum.n + total.n,
                cpu: sum.cpu + total.cpu,
            });
        parts.push(part("served others", others));
    }
    Some(format!("Load over {:.1} s: {}", seconds, parts.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(n: u64) -> Total {
        Total {
            n,
            cpu: Duration::ZERO,
        }
    }

    #[test]
    fn counts_log_as_rates_and_nothing_counted_logs_nothing() {
        assert_eq!(line(&BTreeMap::new(), Duration::from_secs(60)), None);
        let counts = BTreeMap::from([
            (Count::ListOrder, times(30)),
            (Count::Asked("list_history"), times(6)),
        ]);
        assert_eq!(
            line(&counts, Duration::from_secs(60)).unwrap(),
            "Load over 60.0 s: list order recomputed 30 (0.50/s), asked the fleet list_history 6 (0.10/s)"
        );
    }

    #[test]
    fn the_costliest_served_methods_come_last_by_cpu_and_the_rest_sum() {
        let mut counts = BTreeMap::from([(Count::ListOrder, times(6))]);
        for i in 0..SERVED as u64 + 2 {
            let total = Total {
                n: 100 - i,
                cpu: Duration::from_millis(60 * (i + 1)),
            };
            counts.insert(Count::Served(name(&format!("m{i:02}")), "app"), total);
        }
        let line = line(&counts, Duration::from_secs(60)).unwrap();
        assert!(
            line.starts_with(
                "Load over 60.0 s: list order recomputed 6 (0.10/s), served m13 to app 87 (1.45/s, 1.4% CPU), served m12 to app 88"
            ),
            "{line}"
        );
        assert!(
            line.ends_with("served others 199 (3.32/s, 0.3% CPU)"),
            "{line}"
        );
        assert!(std::ptr::eq(name("m01"), name("m01")));
    }

    /// What a call spends computing is its cost; what it waits is not.
    #[test]
    fn a_timed_call_counts_the_processor_time_it_used() {
        let instance = vendetta_instance::Instance::new("load");
        instance.run(|| {
            let timed = Timed::start(Count::Served("list_agents", "app"));
            let used = thread_cpu() + Duration::from_millis(5);
            while thread_cpu() < used {
                std::hint::spin_loop();
            }
            drop(timed);
            let counts = COUNTS.lock().unwrap();
            let total = counts.0[&Count::Served("list_agents", "app")];
            assert_eq!(total.n, 1);
            assert!(total.cpu >= Duration::from_millis(5), "{total:?}");
        });
    }

    /// A caller names its method, not what the load log keeps: a name no
    /// method has counts as `other`, however long.
    #[test]
    fn only_known_methods_are_named() {
        assert_eq!(served("list_history"), "list_history");
        assert_eq!(served("no_such_method"), "other");
        assert_eq!(served(&"x".repeat(1 << 20)), "other");
        assert_eq!(name(&"x".repeat(NAME_BYTES + 1)), "other");
    }
}
