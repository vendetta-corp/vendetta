//! Where a router tick's time goes, on stderr, for ticks slower than
//! `VENDETTA_ROUTER_TRACE` milliseconds: each phase, each control method,
//! and saves, by name and time only, never what they carried. Off unless set.

use std::{
    collections::BTreeMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

struct Tick {
    started: Instant,
    phase: Instant,
    phases: Vec<(&'static str, Duration)>,
    calls: BTreeMap<String, (u32, Duration)>,
}

fn limit() -> Option<Duration> {
    vendetta_instance::instance_local! {
        static LIMIT: OnceLock<Option<Duration>> = OnceLock::new();
    }
    *LIMIT.get_or_init(|| {
        vendetta_instance::var("VENDETTA_ROUTER_TRACE")
            .ok()?
            .parse()
            .ok()
            .map(Duration::from_millis)
    })
}

vendetta_instance::instance_local! {
    static TICK: Mutex<Option<Tick>> = Mutex::new(None);
}

/// A tick begins.
pub(crate) fn begin() {
    if limit().is_some() {
        let now = Instant::now();
        *TICK.lock().unwrap() = Some(Tick {
            started: now,
            phase: now,
            phases: Vec::new(),
            calls: BTreeMap::new(),
        });
    }
}

/// The phase named `name` ended now.
pub(crate) fn phase(name: &'static str) {
    if limit().is_none() {
        return;
    }
    if let Some(tick) = TICK.lock().unwrap().as_mut() {
        let now = Instant::now();
        tick.phases.push((name, now - tick.phase));
        tick.phase = now;
    }
}

/// Times `work`, a control call or a save, under `name`.
pub(crate) fn timed<T>(name: &str, work: impl FnOnce() -> T) -> T {
    if limit().is_none() {
        return work();
    }
    let started = Instant::now();
    let result = work();
    if let Some(tick) = TICK.lock().unwrap().as_mut() {
        let entry = tick.calls.entry(name.to_owned()).or_default();
        entry.0 += 1;
        entry.1 += started.elapsed();
    }
    result
}

/// Times a save under `name` and where it was asked for, so a tick says
/// which steps saved.
pub(crate) fn timed_at<T>(
    name: &str,
    at: &std::panic::Location<'_>,
    work: impl FnOnce() -> T,
) -> T {
    if limit().is_none() {
        return work();
    }
    let file = at.file().rsplit('/').next().unwrap_or_default();
    timed(&format!("{name}@{file}:{}", at.line()), work)
}

/// Counts a request named `name` made at `at` that costs nothing itself,
/// such as a save the next commit writes.
pub(crate) fn counted(name: &str, at: &std::panic::Location<'_>) {
    timed_at(name, at, || ());
}

/// The tick ended: said when it ran past the limit.
pub(crate) fn end() {
    let Some(limit) = limit() else {
        return;
    };
    let Some(tick) = TICK.lock().unwrap().take() else {
        return;
    };
    let total = tick.started.elapsed();
    if total < limit {
        return;
    }
    let ms = |d: Duration| d.as_millis();
    let mut tick = tick;
    let rest = tick.phase.elapsed();
    tick.phases.push(("rest", rest));
    let phases: Vec<String> = tick
        .phases
        .iter()
        .filter(|(_, d)| *d >= Duration::from_millis(1))
        .map(|(name, d)| format!("{name}={}", ms(*d)))
        .collect();
    let mut calls: Vec<_> = tick.calls.into_iter().collect();
    calls.sort_by_key(|(_, (_, d))| std::cmp::Reverse(*d));
    let calls: Vec<String> = calls
        .iter()
        .map(|(name, (count, d))| format!("{name}×{count}={}", ms(*d)))
        .collect();
    eprintln!(
        "router tick {} ms: phases {} | calls {}",
        ms(total),
        phases.join(" "),
        calls.join(" ")
    );
}
