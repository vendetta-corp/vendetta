//! The Resources page (docs/dev/plugin-ui-resources.md): one section per
//! host with its gauges on the title line, opening to meters, history, cores,
//! agents, processes, and sandboxes; the warnings as notices; the nav entry;
//! and the summary the Overview's card reads.

use crate::{
    format,
    snapshot::{SandboxUsage, Snapshot, Usage},
};
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

/// The page's id, and the nav contribution's.
pub const PAGE: &str = "resources";

/// Under this much free, a filesystem warns.
pub const DISK_FREE: u64 = 30 * 1024 * 1024 * 1024;
/// Over this share used, memory warns.
pub const MEMORY_USED: f64 = 0.9;

/// What the page knows of a host.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Its figures, as read.
    Live,
    /// Its worker missed its last answers: its figures as last read, at this time (ms).
    Late { heard_ms: i64 },
    /// Its worker answered without its figures: the plugin is off there.
    Off,
    /// Its worker was linked and is no longer, since this time (ms).
    Unreachable { since_ms: i64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostView {
    pub snapshot: Snapshot,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub kind: &'static str,
    pub text: String,
}

impl HostView {
    fn name(&self) -> &str {
        &self.snapshot.name
    }

    /// It has figures to draw: read, if late, and sampled twice.
    fn measured(&self) -> bool {
        matches!(self.state, State::Live | State::Late { .. }) && self.snapshot.cpu.is_some()
    }

    pub fn warnings(&self) -> Vec<Warning> {
        if !self.measured() {
            return Vec::new();
        }
        let s = &self.snapshot;
        let mut out = Vec::new();
        for disk in &s.disks {
            if disk.free < DISK_FREE {
                out.push(Warning {
                    kind: "disk",
                    text: format!("{} free on {}", format::bytes(disk.free), disk.mount),
                });
            }
        }
        if let Some(memory) = s.memory.filter(|m| m.share() > MEMORY_USED) {
            out.push(Warning {
                kind: "memory",
                text: format!("Memory {} used", format::percent(memory.share())),
            });
        }
        if s.cores > 0 && s.load[1] > f64::from(s.cores) {
            out.push(Warning {
                kind: "load",
                text: format!("Load {:.1} on {} cores", s.load[1], s.cores),
            });
        }
        out
    }

    /// A warning as a notice words it: a late host's says when it was read.
    fn notice(&self, warning: &Warning, now_ms: i64) -> String {
        match self.state {
            State::Late { heard_ms } => {
                format!("{} · as of {}", warning.text, clock(heard_ms, now_ms))
            }
            _ => warning.text.clone(),
        }
    }

    fn fullest_disk(&self) -> Option<f64> {
        self.snapshot
            .disks
            .iter()
            .map(|d| d.used_share())
            .max_by(f64::total_cmp)
    }

    /// The summary the Overview reads, and the fleet's own line.
    pub fn summary(&self, now_ms: i64) -> Value {
        let s = &self.snapshot;
        let state = match self.state {
            State::Live | State::Late { .. } if s.cpu.is_none() => "measuring",
            State::Live | State::Late { .. } => "live",
            State::Off => "off",
            State::Unreachable { .. } => "unreachable",
        };
        let mut out = json!({"name": s.name, "state": state});
        if let State::Late { heard_ms } = self.state {
            out["as_of"] = json!(clock(heard_ms, now_ms));
        }
        if self.measured() {
            out["cpu"] = json!(round(s.cpu_avg.or(s.cpu).unwrap_or(0.0)));
            out["memory"] = json!(round(s.memory.map(|m| m.share()).unwrap_or(0.0)));
            if let Some(disk) = self.fullest_disk() {
                out["disk"] = json!(round(disk));
            }
            out["warnings"] = self
                .warnings()
                .iter()
                .map(|w| json!({"kind": w.kind, "text": self.notice(w, now_ms)}))
                .collect();
        }
        out
    }
}

/// Three decimals: enough for a bar, and a figure that has not moved keeps
/// its node unchanged, so no patch is sent.
fn round(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn tone(warn: bool) -> Option<&'static str> {
    warn.then_some("ask")
}

/// A node with `tone` set only when there is one.
fn with_tone(mut node: Value, tone: Option<&str>) -> Value {
    if let Some(tone) = tone {
        node["tone"] = json!(tone);
    }
    node
}

fn meter(title: &str, value: f64, text: String, caption: Option<String>, warn: bool) -> Value {
    let mut node = json!({"kind": "meter", "title": title, "value": round(value), "text": text});
    if let Some(caption) = caption {
        node["caption"] = json!(caption);
    }
    with_tone(node, tone(warn))
}

fn compact(title: &str, value: f64, warn: bool) -> Value {
    with_tone(
        json!({"kind": "meter", "style": "compact", "title": title, "value": round(value),
            "text": format::percent(value)}),
        tone(warn),
    )
}

fn points(values: &[Option<f64>], scale: f64, decimals: i32) -> Vec<Value> {
    let factor = 10f64.powi(decimals);
    values
        .iter()
        .map(|v| {
            v.map_or(Value::Null, |v| {
                json!((v * scale * factor).round() / factor)
            })
        })
        .collect()
}

fn sparkline(title: &str, points: Vec<Value>, max: Option<f64>, text: String, warn: bool) -> Value {
    let mut node = json!({"kind": "sparkline", "title": title, "points": points, "text": text,
        "caption": "15 min"});
    if let Some(max) = max {
        node["max"] = json!(max);
    }
    with_tone(node, tone(warn))
}

fn usage_rows(rows: &[Usage], project: bool) -> Vec<Value> {
    rows.iter()
        .map(|row| {
            let mut cells = vec![json!(row.name)];
            if project {
                cells.push(json!({"text": row.project, "faint": true}));
            }
            cells.push(json!(format::percent(row.cpu)));
            cells.push(json!(format::bytes(row.memory)));
            json!({"cells": cells})
        })
        .collect()
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

const DASH: &str = "—";

fn sandbox_row(sandbox: &SandboxUsage) -> Value {
    let running = sandbox.state == "running";
    let memory = match (sandbox.memory, sandbox.memory_limit) {
        (Some(used), Some(limit)) if running => format::used_of(used, limit),
        (Some(used), None) if running => format::bytes(used),
        _ => DASH.into(),
    };
    let cpu = sandbox
        .cpu
        .filter(|_| running)
        .map_or_else(|| DASH.into(), format::percent);
    let disk = sandbox.disk.map_or_else(|| DASH.into(), format::bytes);
    let mut row = json!({"cells": [sandbox.name, capitalized(&sandbox.state), cpu, memory, disk]});
    if !running {
        row["tone"] = json!("muted");
    }
    row
}

/// A host's section and the nodes beneath it.
fn host(nodes: &mut Map<String, Value>, view: &HostView, collapsed: bool, now_ms: i64) -> String {
    let s = &view.snapshot;
    let name = view.name();
    let key = format!("host:{name}");
    let warnings = view.warnings();
    let warns = |kind: &str| warnings.iter().any(|w| w.kind == kind);
    let mut section = json!({"kind": "section", "title": name, "children": []});
    let subtitle = match &view.state {
        State::Unreachable { since_ms } => {
            format!("Unreachable since {}", clock(*since_ms, now_ms))
        }
        State::Off => "Resources off".into(),
        State::Live | State::Late { .. } if s.cpu.is_none() => "Measuring…".into(),
        State::Late { heard_ms } => format!(
            "As of {} · load {}",
            clock(*heard_ms, now_ms),
            format::load(s.load[0])
        ),
        State::Live => format!(
            "{} · up {} · load {}",
            format::count(s.cores as usize, "core", "cores"),
            format::uptime(s.uptime_s),
            format::load(s.load[0])
        ),
    };
    let shown = matches!(view.state, State::Live | State::Late { .. });
    let reserve = s.reserve.as_ref().filter(|_| shown);
    // Told on the title line, as the section may be closed.
    let missing = reserve.filter(|reserve| view.state == State::Live && reserve.asks());
    let subtitle = missing.map_or(subtitle.clone(), |reserve| {
        format!(
            "{subtitle} · Claude reserve {}",
            reserve.label.to_lowercase()
        )
    });
    section["subtitle"] = json!(subtitle);
    match view.state {
        State::Unreachable { .. } | State::Off => section["tone"] = json!("muted"),
        _ if !warnings.is_empty() => section["tone"] = json!("ask"),
        _ => {}
    }
    let mut children = Vec::new();
    if view.measured() {
        let memory = s.memory.unwrap_or_default();
        let disk = view.fullest_disk().unwrap_or(0.0);
        let gauges = [
            ("cpu", compact("CPU", s.cpu.unwrap_or(0.0), warns("load"))),
            ("mem", compact("RAM", memory.share(), warns("memory"))),
            ("disk", compact("Disk", disk, warns("disk"))),
        ];
        let mut trailing = Vec::new();
        for (id, node) in gauges {
            let gauge = format!("g:{name}:{id}");
            nodes.insert(gauge.clone(), node);
            trailing.push(gauge);
        }
        section["trailing"] = json!(trailing);

        // Meters.
        let mut cells = Vec::new();
        let mut put = |nodes: &mut Map<String, Value>, key: String, node: Value| {
            nodes.insert(key.clone(), node);
            cells.push(key);
        };
        put(
            nodes,
            format!("m:{name}:cpu"),
            meter(
                "CPU",
                s.cpu.unwrap_or(0.0),
                format::percent(s.cpu.unwrap_or(0.0)),
                Some(format!(
                    "load {} {} {}",
                    format::load(s.load[0]),
                    format::load(s.load[1]),
                    format::load(s.load[2])
                )),
                warns("load"),
            ),
        );
        put(
            nodes,
            format!("m:{name}:mem"),
            meter(
                "Memory",
                memory.share(),
                format::used_of(memory.used, memory.total),
                None,
                warns("memory"),
            ),
        );
        if let Some(swap) = s.swap.filter(|swap| swap.total > 0) {
            put(
                nodes,
                format!("m:{name}:swap"),
                meter(
                    "Swap",
                    swap.share(),
                    format::used_of(swap.used, swap.total),
                    None,
                    false,
                ),
            );
        }
        for (i, disk) in s.disks.iter().enumerate() {
            let caption = format!(
                "of {}{}",
                format::bytes(disk.total),
                if disk.containers {
                    " · containers"
                } else {
                    ""
                }
            );
            put(
                nodes,
                format!("m:{name}:disk:{i}"),
                meter(
                    &disk.mount,
                    disk.used_share(),
                    format!("{} free", format::bytes(disk.free)),
                    Some(caption),
                    disk.free < DISK_FREE,
                ),
            );
        }
        let grid = format!("meters:{name}");
        nodes.insert(
            grid.clone(),
            json!({"kind": "grid", "min_width": 32, "children": cells}),
        );
        children.push(grid);

        // History.
        let h = &s.history;
        let history = [
            (
                "cpu",
                sparkline(
                    "CPU",
                    points(&h.cpu, 100.0, 1),
                    Some(100.0),
                    format::percent(s.cpu.unwrap_or(0.0)),
                    warns("load"),
                ),
            ),
            (
                "mem",
                sparkline(
                    "Memory",
                    points(&h.memory, 100.0, 1),
                    Some(100.0),
                    format::percent(memory.share()),
                    warns("memory"),
                ),
            ),
            (
                "rx",
                sparkline(
                    "Download",
                    points(&h.rx, 1.0, 0),
                    None,
                    format::rate(s.rx.unwrap_or(0.0)),
                    false,
                ),
            ),
            (
                "tx",
                sparkline(
                    "Upload",
                    points(&h.tx, 1.0, 0),
                    None,
                    format::rate(s.tx.unwrap_or(0.0)),
                    false,
                ),
            ),
        ];
        let mut cells = Vec::new();
        for (id, node) in history {
            let key = format!("s:{name}:{id}");
            nodes.insert(key.clone(), node);
            cells.push(key);
        }
        let grid = format!("history:{name}");
        nodes.insert(
            grid.clone(),
            json!({"kind": "grid", "min_width": 32, "children": cells}),
        );
        children.push(grid);

        // Cores.
        if !s.per_core.is_empty() {
            let busy = s.per_core.iter().filter(|c| **c > 0.5).count();
            let key = format!("cores:{name}");
            nodes.insert(
                key.clone(),
                json!({"kind": "sparkline", "style": "bars", "title": "Cores",
                    "points": s.per_core.iter().map(|c| (c * 100.0).round()).collect::<Vec<_>>(),
                    "max": 100, "text": format!("{busy} of {} busy", s.per_core.len())}),
            );
            children.push(key);
        }

        // Agents and processes.
        let key = format!("agents:{name}");
        nodes.insert(
            key.clone(),
            json!({"kind": "table", "title": "Agents",
            "columns": [{"label": "Agent"}, {"label": "Project", "narrow": false},
                {"label": "CPU", "align": "end"}, {"label": "Memory", "align": "end"}],
            "rows": usage_rows(s.agents.as_deref().unwrap_or_default(), true),
            "empty": match (&s.agents, s.os.as_str()) {
                (None, _) => "Measuring…",
                (_, "macos") => "No agent running",
                _ => "No agent in a scope",
            }}),
        );
        children.push(key);
        let key = format!("procs:{name}");
        nodes.insert(
            key.clone(),
            json!({"kind": "table", "title": "Processes",
                "columns": [{"label": "Process"}, {"label": "CPU", "align": "end"},
                    {"label": "Memory", "align": "end"}],
                "rows": usage_rows(&s.processes, false), "empty": "Measuring…"}),
        );
        children.push(key);
    }
    if let Some(reserve) = reserve {
        let key = format!("reserve:{name}");
        nodes.insert(
            key.clone(),
            with_tone(
                json!({"kind": "row", "title": "Claude reserve",
                    "spans": [{"text": reserve.label}], "text": reserve.text}),
                tone(reserve.asks()),
            ),
        );
        children.push(key);
    }
    // Sandboxes show whenever read, on a host whose own figures do not.
    if shown && !s.sandboxes.is_empty() {
        let table = format!("mt:{name}");
        nodes.insert(
            table.clone(),
            json!({"kind": "table",
                "columns": [{"label": "Sandbox"}, {"label": "State"},
                    {"label": "CPU", "align": "end"}, {"label": "Memory", "align": "end"},
                    {"label": "Disk", "align": "end", "narrow": false}],
                "rows": s.sandboxes.iter().map(sandbox_row).collect::<Vec<_>>()}),
        );
        let key = format!("sandboxes:{name}");
        nodes.insert(
            key.clone(),
            json!({"kind": "section", "title": "Sandboxes", "children": [table]}),
        );
        children.push(key);
    }
    if collapsed && !children.is_empty() {
        section["collapsed"] = json!(true);
    }
    section["children"] = json!(children);
    nodes.insert(key.clone(), section);
    key
}

/// `14:02` in this host's zone, or a date when not today.
fn clock(ms: i64, now_ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let (Some(at), Some(now)) = (
        Local.timestamp_millis_opt(ms).single(),
        Local.timestamp_millis_opt(now_ms).single(),
    ) else {
        return String::new();
    };
    if at.date_naive() == now.date_naive() {
        at.format("%H:%M").to_string()
    } else {
        at.format("%-d %b %H:%M").to_string()
    }
}

/// The page, its hosts in order: this worker's first, then by name.
pub fn build(hosts: &[HostView], now_ms: i64) -> Value {
    let mut nodes = Map::new();
    let collapsed = hosts.len() > 1;
    let mut keys = Vec::new();
    let mut notices = Vec::new();
    let mut attention = 0;
    for view in hosts {
        keys.push(host(&mut nodes, view, collapsed, now_ms));
        let warnings = view.warnings();
        attention += usize::from(!warnings.is_empty());
        for warning in warnings {
            let key = format!("warn:{}:{}", view.name(), warning.kind);
            nodes.insert(
                key.clone(),
                json!({"kind": "notice", "kicker": view.name(), "text": view.notice(&warning, now_ms), "tone": "ask"}),
            );
            notices.push(key);
        }
    }
    let count = format::count(hosts.len(), "host", "hosts");
    let any_measured = hosts.iter().any(HostView::measured);
    let subtitle = if attention > 0 {
        format!(
            "{count} · {attention} {}",
            if attention == 1 {
                "needs attention"
            } else {
                "need attention"
            }
        )
    } else if any_measured {
        format!("{count} · all fine")
    } else {
        count
    };
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Resources", "subtitle": subtitle}),
    );
    nodes.insert(
        "notices".into(),
        json!({"kind": "list", "style": "notices", "children": notices}),
    );
    nodes.insert(
        "hosts".into(),
        json!({"kind": "stack", "axis": "column", "children": keys}),
    );
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": ["head", "notices", "hosts"]}),
    );
    json!({"page": PAGE, "title": "Resources", "root": "top", "nodes": nodes})
}

/// The nav entry: the busiest host's CPU, warning while any host warns.
#[cfg(test)]
pub fn contribution(hosts: &[HostView]) -> Value {
    entry(busiest(hosts), warns(hosts))
}

fn busiest(hosts: &[HostView]) -> Option<f64> {
    hosts
        .iter()
        .filter(|h| h.measured())
        .filter_map(|h| h.snapshot.cpu_avg.or(h.snapshot.cpu))
        .max_by(f64::total_cmp)
}

fn warns(hosts: &[HostView]) -> bool {
    hosts.iter().any(|h| !h.warnings().is_empty())
}

fn entry(cpu: Option<f64>, warn: bool) -> Value {
    let mut entry = json!({"id": PAGE, "slot": "nav", "label": "Resources",
        "icon": {"symbol": "chart"}, "key": "f", "order": 40, "on": {"page": PAGE}});
    if let Some(cpu) = cpu {
        entry["status"] = with_tone(json!({"text": format::percent(cpu)}), tone(warn));
    }
    entry
}

/// The nav entry as published. Every change of it reaches every app as a new
/// contributions list, so its figure moves by [`Nav::STEP`] at most every
/// [`Nav::GAP`], or by less after [`Nav::HOLD`], never by each point it
/// wavers; a warning shows at once.
#[derive(Default)]
pub struct Nav {
    shown: Option<(Option<f64>, bool, Instant)>,
}

impl Nav {
    const STEP: f64 = 0.10;
    const GAP: Duration = Duration::from_secs(20);
    const HOLD: Duration = Duration::from_secs(60);

    /// The entry to publish for `hosts` at `now`, when it changed enough.
    pub fn next(&mut self, hosts: &[HostView], now: Instant) -> Option<Value> {
        let (cpu, warn) = (busiest(hosts), warns(hosts));
        if let Some((shown, shown_warn, at)) = self.shown {
            let same = shown.map(format::percent) == cpu.map(format::percent);
            let since = now.duration_since(at);
            let held = match (shown, cpu) {
                (Some(shown), Some(cpu)) => {
                    since < Self::GAP || ((shown - cpu).abs() < Self::STEP && since < Self::HOLD)
                }
                _ => false,
            };
            if shown_warn == warn && (same || held) {
                return None;
            }
        }
        self.shown = Some((cpu, warn, now));
        Some(entry(cpu, warn))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        sample::Used,
        snapshot::{Disk, History, Reserve},
    };

    const GIB: u64 = 1024 * 1024 * 1024;

    fn wave(base: f64, amp: f64, n: usize, gaps: &[usize]) -> Vec<Option<f64>> {
        (0..n)
            .map(|i| (!gaps.contains(&i)).then(|| (base + amp * (i as f64 / 7.0).sin()).max(0.0)))
            .collect()
    }

    fn usage(name: &str, project: &str, cpu: f64, memory: u64) -> Usage {
        Usage {
            name: name.into(),
            project: project.into(),
            cpu,
            memory,
        }
    }

    fn sandbox(
        name: &str,
        state: &str,
        cpu: Option<f64>,
        memory: Option<u64>,
        limit: Option<u64>,
        disk: Option<u64>,
    ) -> SandboxUsage {
        SandboxUsage {
            name: name.into(),
            state: state.into(),
            cpu,
            memory,
            memory_limit: limit,
            disk,
        }
    }

    /// The four hosts of the fixture: one warning on every count, one fine,
    /// a Mac with a sandbox, and one gone.
    pub fn sample_hosts() -> Vec<HostView> {
        let arch = Snapshot {
            name: "arch".into(),
            os: "linux".into(),
            cores: 16,
            uptime_s: 3 * 86_400 + 4 * 3600 + 120,
            load: [18.2, 17.31, 9.87],
            cpu: Some(0.91),
            cpu_avg: Some(0.88),
            per_core: [
                0.92, 0.88, 0.97, 0.41, 0.99, 0.95, 0.87, 0.9, 0.93, 0.62, 0.96, 0.91, 0.89, 0.97,
                0.85, 0.94,
            ]
            .to_vec(),
            memory: Some(Used {
                used: 57_400 * 1024 * 1024,
                total: 61 * GIB,
            }),
            swap: Some(Used {
                used: 19 * GIB / 10,
                total: 16 * GIB,
            }),
            disks: vec![
                Disk {
                    mount: "/".into(),
                    free: 27_900 * 1024 * 1024,
                    total: 928 * GIB,
                    containers: true,
                },
                Disk {
                    mount: "/srv".into(),
                    free: 1300 * GIB,
                    total: 1862 * GIB,
                    containers: false,
                },
            ],
            rx: Some(1_234_567.0),
            tx: Some(340_400.0),
            history: History {
                cpu: wave(0.7, 0.2, 90, &[10, 11]),
                memory: wave(0.88, 0.04, 90, &[10, 11]),
                rx: wave(2_000_000.0, 1_500_000.0, 90, &[10, 11]),
                tx: wave(300_000.0, 200_000.0, 90, &[10, 11]),
            },
            agents: Some(vec![
                usage("Fix the login flow", "vendetta", 0.132, 3_400 * 1024 * 1024),
                usage("Resources plugin", "vendetta", 0.061, 1_100 * 1024 * 1024),
                usage("Invoice export", "billing", 0.003, 612 * 1024 * 1024),
                usage("Master", "Chats", 0.0, 402 * 1024 * 1024),
            ]),
            processes: vec![
                usage("rustc", "", 0.257, 5_100 * 1024 * 1024),
                usage("isim-runtime", "", 0.112, 6 * GIB),
                usage("brave", "", 0.019, 2_200 * 1024 * 1024),
                usage("claude", "", 0.008, 640 * 1024 * 1024),
                usage("vendetta", "", 0.001, 88 * 1024 * 1024),
            ],
            sandboxes: vec![
                sandbox(
                    "groceries",
                    "running",
                    Some(0.38),
                    Some(1_200 * 1024 * 1024),
                    Some(4 * GIB),
                    Some(3_100 * 1024 * 1024),
                ),
                sandbox(
                    "billing",
                    "running",
                    Some(0.04),
                    Some(612 * 1024 * 1024),
                    Some(4 * GIB),
                    None,
                ),
                sandbox(
                    "website",
                    "stopped",
                    None,
                    None,
                    Some(4 * GIB),
                    Some(1_800 * 1024 * 1024),
                ),
            ],
            reserve: Some(Reserve {
                state: "ready".into(),
                label: "Ready".into(),
                text: "This computer's own login takes over while the coordinator does not answer."
                    .into(),
            }),
        };
        let edge = Snapshot {
            name: "edge".into(),
            os: "linux".into(),
            cores: 4,
            uptime_s: 12 * 86_400 + 2 * 3600,
            load: [0.31, 0.28, 0.25],
            cpu: Some(0.08),
            cpu_avg: Some(0.07),
            per_core: vec![0.12, 0.06, 0.09, 0.04],
            memory: Some(Used {
                used: 3_300 * 1024 * 1024,
                total: 8 * GIB,
            }),
            swap: Some(Used {
                used: 0,
                total: 512 * 1024 * 1024,
            }),
            disks: vec![Disk {
                mount: "/".into(),
                free: 88 * GIB,
                total: 117 * GIB,
                containers: false,
            }],
            rx: Some(88_000.0),
            tx: Some(21_000.0),
            history: History {
                cpu: wave(0.08, 0.04, 90, &[]),
                memory: wave(0.42, 0.01, 90, &[]),
                rx: wave(100_000.0, 50_000.0, 90, &[]),
                tx: wave(50_000.0, 30_000.0, 90, &[]),
            },
            agents: Some(Vec::new()),
            processes: vec![
                usage("vendetta", "", 0.03, 120 * 1024 * 1024),
                usage("tailscaled", "", 0.01, 48 * 1024 * 1024),
            ],
            sandboxes: Vec::new(),
            reserve: None,
        };
        let mac = Snapshot {
            name: "mac".into(),
            os: "macos".into(),
            cores: 10,
            uptime_s: 5 * 86_400 + 3600,
            load: [2.10, 1.95, 1.80],
            cpu: Some(0.21),
            cpu_avg: Some(0.2),
            per_core: vec![0.4, 0.35, 0.3, 0.3, 0.2, 0.2, 0.1, 0.1, 0.1, 0.05],
            memory: Some(Used {
                used: 9 * GIB,
                total: 16 * GIB,
            }),
            swap: Some(Used::default()),
            disks: vec![Disk {
                mount: "/".into(),
                free: 363 * GIB,
                total: 460 * GIB,
                containers: false,
            }],
            rx: Some(12_000.0),
            tx: Some(4_000.0),
            history: History {
                cpu: wave(0.2, 0.08, 90, &[]),
                memory: wave(0.56, 0.02, 90, &[]),
                rx: wave(14_000.0, 6_000.0, 90, &[]),
                tx: wave(5_000.0, 2_000.0, 90, &[]),
            },
            agents: Some(Vec::new()),
            processes: vec![usage("claude", "", 0.04, 390 * 1024 * 1024)],
            sandboxes: vec![sandbox(
                "ios-build",
                "running",
                Some(0.6),
                Some(6_200 * 1024 * 1024),
                Some(8 * GIB),
                Some(14_200 * 1024 * 1024),
            )],
            reserve: Some(Reserve {
                state: "missing".into(),
                label: "Missing".into(),
                text: "This computer has no Claude login of its own. Claude here stops while the coordinator does not answer. On this computer, run claude, then /login.".into(),
            }),
        };
        let studio = Snapshot {
            name: "studio".into(),
            ..Snapshot::default()
        };
        vec![
            HostView {
                snapshot: arch,
                state: State::Live,
            },
            HostView {
                snapshot: edge,
                state: State::Live,
            },
            HostView {
                snapshot: mac,
                state: State::Live,
            },
            HostView {
                snapshot: studio,
                state: State::Unreachable {
                    since_ms: NOW - 3_600_000,
                },
            },
        ]
    }

    const NOW: i64 = 1_796_000_000_000;

    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("../../tests/fixtures")
            .join(name)
    }

    /// Writes the fixture when `VENDETTA_WRITE_FIXTURES` is set, else checks
    /// the builder still makes it.
    fn matches(name: &str, made: &Value) {
        let path = fixture(name);
        let text = serde_json::to_string_pretty(made).unwrap() + "\n";
        if std::env::var_os("VENDETTA_WRITE_FIXTURES").is_some() {
            std::fs::write(&path, text).unwrap();
            return;
        }
        let kept: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            &kept, made,
            "{name} is stale: VENDETTA_WRITE_FIXTURES=1 cargo test -p vendetta-resources"
        );
    }

    /// The clock words a time in the test's zone; the fixture's "since" is fixed.
    fn steady(mut page: Value) -> Value {
        if let Some(sub) = page["nodes"]["host:studio"]["subtitle"].as_str()
            && sub.starts_with("Unreachable since ")
        {
            page["nodes"]["host:studio"]["subtitle"] = json!("Unreachable since 14:02");
        }
        page
    }

    #[test]
    fn the_fixtures_are_what_the_builder_makes() {
        let hosts = sample_hosts();
        matches("resources-page.json", &steady(build(&hosts, NOW)));
        let measuring = [HostView {
            snapshot: Snapshot {
                name: "arch".into(),
                ..Snapshot::default()
            },
            state: State::Live,
        }];
        matches("resources-page-measuring.json", &build(&measuring, NOW));
        matches("resources-nav.json", &contribution(&hosts));
    }

    #[test]
    fn a_host_shows_its_claude_reserve_and_what_to_do_without_one() {
        let mut view = sample_hosts().remove(1);
        let mut drawn = |state: &str| {
            view.snapshot.reserve = Some(Reserve {
                state: state.into(),
                label: "Label".into(),
                text: "What to do.".into(),
            });
            let page = build(std::slice::from_ref(&view), NOW);
            let section = &page["nodes"]["host:edge"];
            let keys = section["children"].as_array().unwrap();
            assert!(keys.contains(&json!("reserve:edge")));
            assert!(section["tone"].is_null());
            let told = section["subtitle"].as_str().unwrap().to_owned();
            (page["nodes"]["reserve:edge"].clone(), told)
        };
        let (row, told) = drawn("ready");
        assert_eq!(
            row,
            json!({"kind": "row", "title": "Claude reserve", "spans": [{"text": "Label"}],
                "text": "What to do."})
        );
        assert!(!told.contains("reserve"), "{told}");
        let (row, told) = drawn("missing");
        assert_eq!(row["tone"], "ask");
        assert!(told.ends_with(" · Claude reserve label"), "{told}");
    }

    #[test]
    fn warnings_name_the_disk_memory_and_load() {
        let hosts = sample_hosts();
        let texts: Vec<String> = hosts[0].warnings().into_iter().map(|w| w.text).collect();
        assert_eq!(
            texts,
            [
                "27.2 GiB free on /",
                "Memory 92% used",
                "Load 17.3 on 16 cores"
            ]
        );
        assert!(hosts[1].warnings().is_empty());
        assert!(hosts[2].warnings().is_empty());
        let page = build(&hosts, NOW);
        let nodes = &page["nodes"];
        assert_eq!(nodes["head"]["subtitle"], "4 hosts · 1 needs attention");
        assert_eq!(
            nodes["notices"]["children"],
            json!(["warn:arch:disk", "warn:arch:memory", "warn:arch:load"])
        );
        assert_eq!(nodes["host:arch"]["tone"], "ask");
        assert_eq!(nodes["g:arch:disk"]["tone"], "ask");
        assert!(nodes["g:edge:cpu"].get("tone").is_none());
        assert_eq!(nodes["host:studio"]["tone"], "muted");
        assert_eq!(nodes["host:studio"]["children"], json!([]));
        assert!(nodes["host:studio"].get("collapsed").is_none());
        assert_eq!(
            nodes["host:mac"]["subtitle"],
            "10 cores · up 5 d 1 h · load 2.10 · Claude reserve missing"
        );
        assert_eq!(nodes["agents:mac"]["empty"], "No agent running");
        assert_eq!(nodes["host:arch"]["collapsed"], true);
        assert_eq!(nodes["mt:arch"]["rows"][2]["tone"], "muted");
        assert_eq!(
            nodes["mt:arch"]["rows"][2]["cells"],
            json!(["website", "Stopped", "—", "—", "1.8 GiB"])
        );
        assert_eq!(nodes["mt:arch"]["rows"][1]["cells"][4], "—");
    }

    #[test]
    fn one_host_is_open_and_says_all_fine() {
        let hosts = sample_hosts();
        let page = build(&hosts[1..2], NOW);
        assert!(page["nodes"]["host:edge"].get("collapsed").is_none());
        assert_eq!(page["nodes"]["head"]["subtitle"], "1 host · all fine");
        assert_eq!(page["nodes"]["agents:edge"]["empty"], "No agent in a scope");
        let nav = contribution(&hosts[1..2]);
        assert_eq!(nav["status"], json!({"text": "7%"}));
        assert!(contribution(&[]).get("status").is_none());
    }

    #[test]
    fn the_nav_figure_follows_by_steps_or_after_a_while() {
        let mut hosts = sample_hosts();
        hosts.truncate(1);
        let set = |hosts: &mut Vec<HostView>, cpu: f64| {
            hosts[0].snapshot.cpu_avg = Some(cpu);
            hosts[0].snapshot.cpu = Some(cpu);
        };
        let start = Instant::now();
        let mut nav = Nav::default();
        set(&mut hosts, 0.16);
        let first = nav.next(&hosts, start).unwrap();
        assert_eq!(first["status"]["text"], "16%");
        // Wavering, even by several points, is held.
        set(&mut hosts, 0.15);
        assert!(nav.next(&hosts, start + Duration::from_secs(2)).is_none());
        set(&mut hosts, 0.24);
        assert!(nav.next(&hosts, start + Duration::from_secs(4)).is_none());
        // A step waits out the gap since the last figure, then shows.
        set(&mut hosts, 0.40);
        assert!(nav.next(&hosts, start + Duration::from_secs(6)).is_none());
        let step = nav.next(&hosts, start + Duration::from_secs(21)).unwrap();
        assert_eq!(step["status"]["text"], "40%");
        // A small change shows after a minute; the same figure never again.
        set(&mut hosts, 0.42);
        assert!(nav.next(&hosts, start + Duration::from_secs(50)).is_none());
        let later = nav.next(&hosts, start + Duration::from_secs(82)).unwrap();
        assert_eq!(later["status"]["text"], "42%");
        assert!(nav.next(&hosts, start + Duration::from_secs(200)).is_none());
        // A CPU swinging 20 points every 2 s for 3 minutes: one figure per gap at most.
        let mut shown = 0;
        for tick in 0..90u64 {
            set(&mut hosts, if tick % 2 == 0 { 0.20 } else { 0.60 });
            shown += usize::from(
                nav.next(&hosts, start + Duration::from_secs(300 + 2 * tick))
                    .is_some(),
            );
        }
        assert!(shown <= 9, "{shown} figures in 3 minutes");
    }

    #[test]
    fn a_late_host_shows_its_last_figures_and_their_time() {
        let mut hosts = sample_hosts();
        let live = build(&hosts, NOW);
        let heard_ms = NOW - 60_000;
        hosts[2].state = State::Late { heard_ms };
        let late = build(&hosts, NOW);
        let (live, late) = (&live["nodes"]["host:mac"], &late["nodes"]["host:mac"]);
        assert_eq!(
            late["subtitle"],
            json!(format!("As of {} · load 2.10", clock(heard_ms, NOW)))
        );
        assert_eq!(late["trailing"], live["trailing"]);
        assert_eq!(late["children"], live["children"]);
        let summary = hosts[2].summary(NOW);
        assert_eq!(summary["state"], "live");
        assert_eq!(summary["as_of"], json!(clock(heard_ms, NOW)));

        // Its warnings say when they were read, on the page and the Overview.
        hosts[0].state = State::Late { heard_ms };
        let dated = format!(" · as of {}", clock(heard_ms, NOW));
        let page = build(&hosts, NOW);
        let warnings = hosts[0].summary(NOW)["warnings"].clone();
        assert!(!warnings.as_array().unwrap().is_empty());
        for warning in warnings.as_array().unwrap() {
            assert!(warning["text"].as_str().unwrap().ends_with(&dated));
            let key = format!("warn:arch:{}", warning["kind"].as_str().unwrap());
            assert_eq!(page["nodes"][&key]["text"], warning["text"]);
        }
    }

    #[test]
    fn the_summary_says_each_hosts_state() {
        let hosts = sample_hosts();
        let states: Vec<Value> = hosts
            .iter()
            .map(|h| h.summary(NOW)["state"].clone())
            .collect();
        assert_eq!(states, ["live", "live", "live", "unreachable"]);
        let arch = hosts[0].summary(NOW);
        assert_eq!(arch["cpu"], 0.88);
        assert_eq!(arch["warnings"].as_array().unwrap().len(), 3);
        let off = HostView {
            snapshot: Snapshot {
                name: "x".into(),
                ..Snapshot::default()
            },
            state: State::Off,
        };
        assert_eq!(off.summary(NOW)["state"], "off");
        let page = build(&[off], NOW);
        assert_eq!(page["nodes"]["host:x"]["subtitle"], "Resources off");
    }
}
