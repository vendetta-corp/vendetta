//! The resident worker (docs/dev/worker.md): its main loop and what each alert
//! pushes, config reload, file wakes, agents' alerts and timers, and Live
//! Activities.

pub(crate) mod alerts;
pub(crate) mod config_reload;
pub(crate) mod file_wake;
pub(crate) mod live;
pub(crate) mod notifications;
pub(crate) mod origin;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Set in the worker, which reads its plugins' state itself.
static IN_WORKER: AtomicBool = AtomicBool::new(false);

/// This process is the worker from now on.
pub(crate) fn serving() {
    IN_WORKER.store(true, Ordering::Release);
}

/// Whether this process is the worker.
pub(crate) fn in_worker() -> bool {
    IN_WORKER.load(Ordering::Acquire)
}

/// A product timer, shortened for an owned test worker by `VENDETTA_TEST_<NAME>_MS`, which
/// only tests set; `real` otherwise.
pub(crate) fn timer(name: &str, real: Duration) -> Duration {
    shortened(std::env::var(format!("VENDETTA_TEST_{name}_MS")).ok(), real)
}

fn shortened(millis: Option<String>, real: Duration) -> Duration {
    millis
        .and_then(|millis| millis.parse::<u64>().ok())
        .map_or(real, Duration::from_millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_timer_takes_whole_milliseconds_and_ignores_anything_else() {
        let real = Duration::from_secs(20);
        assert_eq!(shortened(None, real), real);
        assert_eq!(
            shortened(Some("1500".into()), real),
            Duration::from_millis(1500)
        );
        assert_eq!(shortened(Some("1.5".into()), real), real);
        assert_eq!(shortened(Some(String::new()), real), real);
        assert_eq!(timer("UNSET_IN_ANY_TEST", real), real);
    }
}
