//! How far the turn is, by agy's steps, and what runs beside it: agy leaves a prompt open for as
//! long as a command of its runs in the background, though its reply is done.

use super::Desk;
use super::tail::{Call, Row, calls};
use crate::hook::{task_started, tasks_ended};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use vendetta_harness::Plugin;
use vendetta_harness::serving::{Judge, children, commands_listeners};
use vendetta_harness::status::{Background, BackgroundKind, MAX_BACKGROUND};
use vendetta_protocol_rt::process::{command_line, process_start};

/// The most calls remembered, for the name each has in the history.
const MAX_CALLS: usize = 64;
/// How often the commands in the background are looked at.
const LOOK: Duration = Duration::from_secs(1);
/// How many times the process of one is looked for.
const LOOKS: u8 = 10;

/// How long agy has to say that a command ended, once nothing of it runs.
fn gone() -> Duration {
    vendetta_protocol::timer("AGY_GONE", Duration::from_secs(5))
}

/// A call as agy's line has it, and its name in the history once its row is there.
struct Known {
    call: String,
    name: String,
    input: Value,
    row: Option<String>,
}

struct Task {
    background: Background,
    /// The command line it was started with, and its process once found.
    command: String,
    looks: u8,
    pid: Option<u32>,
    /// When that process began, where its command line says that it is the command's own.
    start: Option<String>,
    /// Since when nothing of it runs.
    gone: Option<Instant>,
    judge: Judge,
}

impl Task {
    fn new(background: Background, command: &str) -> Self {
        Self {
            judge: match background.serving {
                true => Judge::server(),
                false => Judge::default(),
            },
            background,
            command: command.to_owned(),
            looks: 0,
            pid: None,
            start: None,
            gone: None,
        }
    }

    /// Whether its process, and all it started in its group, are gone for so long that agy will not
    /// tell of it.
    fn ended(&mut self, now: Instant) -> bool {
        let (Some(pid), Some(start)) = (self.pid, &self.start) else {
            return false;
        };
        if process_start(pid) == *start || group_runs(pid) {
            self.gone = None;
            return false;
        }
        now >= *self.gone.get_or_insert(now) + gone()
    }

    fn lacks_process(&self) -> bool {
        self.background.kind == BackgroundKind::Shell && self.pid.is_none() && self.looks < LOOKS
    }
}

/// Whether the group `pid` leads, or led, has a process.
fn group_runs(pid: u32) -> bool {
    let Ok(group) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only asks.
    let there = unsafe { libc::killpg(group, 0) } == 0;
    there || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[derive(Default)]
pub(super) struct Work {
    /// The last step known, and whether it is a reply the agent can stop at.
    step: u64,
    finished: bool,
    tasks: Vec<Task>,
    known: VecDeque<Known>,
    /// The calls of the rows no line of agy's was matched with yet, or that began a task.
    rows: VecDeque<Call>,
    /// Where the last row that makes calls begins.
    pub(super) calls_at: u64,
    look: Option<Instant>,
}

impl Work {
    /// Words or thoughts of `step` came: whether the agent is at work on it.
    pub(super) fn stepped(&mut self, step: u64) -> bool {
        // What is left of a reply whose row was read already.
        if self.finished && step <= self.step {
            return false;
        }
        self.step = self.step.max(step);
        self.finished = false;
        true
    }

    /// agy makes the call `line` tells of.
    pub(super) fn called(&mut self, line: &Value) {
        self.finished = false;
        let call = line["toolCallId"].as_str().unwrap_or_default();
        if self.known.iter().any(|known| known.call == call) {
            return;
        }
        if self.known.len() >= MAX_CALLS {
            self.known.pop_front();
        }
        self.known.push_back(Known {
            call: call.to_owned(),
            name: line["name"].as_str().unwrap_or_default().to_owned(),
            input: line["args"].clone(),
            row: None,
        });
        self.pair();
    }

    /// Matches lines and rows of the same call, the earliest first.
    fn pair(&mut self) {
        for known in self.known.iter_mut().filter(|known| known.row.is_none()) {
            let same = |call: &Call| call.name == known.name && call.input == known.input;
            if let Some(at) = self.rows.iter().position(same) {
                known.row = self.rows.remove(at).map(|call| call.id);
            }
        }
    }

    /// The name of `call` in the history, where it is known.
    pub(super) fn row_of(&self, call: &str) -> Option<&str> {
        let known = self.known.iter().find(|known| known.call == call)?;
        known.row.as_deref()
    }

    /// A row of the transcript.
    pub(super) fn row(&mut self, desk: &mut Desk, row: &Row) {
        let value = &row.value;
        let step = value["step_index"].as_u64().unwrap_or_default();
        if value["type"] == "PLANNER_RESPONSE" && step >= self.step {
            self.finished = crate::Agy.is_final_record(value);
        } else if value["type"] == "USER_INPUT" {
            self.finished = false;
        }
        self.step = self.step.max(step);
        let made = calls(value);
        if !made.is_empty() {
            self.calls_at = row.at;
            self.rows.extend(made);
            while self.rows.len() > MAX_CALLS {
                self.rows.pop_front();
            }
        }
        if let Some(id) = task_started(value) {
            self.began(desk, id, step);
        }
        let mut ended = tasks_ended(value).peekable();
        if value["type"] == "SYSTEM_MESSAGE" && ended.peek().is_some() {
            // It wakes the agent.
            self.finished = false;
            for id in ended {
                self.tasks.retain(|task| task.background.id != id);
            }
        }
        self.pair();
    }

    fn began(&mut self, desk: &Desk, id: &str, step: u64) {
        let known = self.known.iter().rev();
        let mut inputs = known.map(|known| (&known.name, &known.input, known.row.as_deref()));
        // Its call is in the row before, by the step that answers it.
        let ends = |row: Option<&str>| {
            let number = row.and_then(|row| row.rsplit('-').nth(1)?.parse::<u64>().ok());
            let index = row.and_then(|row| row.rsplit('-').next()?.parse::<u64>().ok());
            number.zip(index).is_some_and(|(n, i)| n + 1 + i == step)
        };
        let row = self.rows.iter().find(|call| call.step == step);
        let (name, input) = match (row, inputs.find(|(_, _, row)| ends(*row))) {
            (Some(call), _) => (&*call.name, &call.input),
            (None, Some((name, input, _))) => (name.as_str(), input),
            _ => ("run_command", &Value::Null),
        };
        let kind = match name {
            "run_command" => BackgroundKind::Shell,
            _ => BackgroundKind::Task,
        };
        let background = Background {
            id: id.to_owned(),
            kind,
            serving: false,
            commands: Vec::new(),
        };
        let command = input["CommandLine"].as_str().unwrap_or_default();
        let task = Task::new(background, command);
        let had = self.tasks.iter().any(|task| task.background.id == id);
        if !had && self.tasks.len() < MAX_BACKGROUND && task.background.valid() {
            self.tasks.push(task);
            self.find(desk.host.identity.pid);
            self.look = Some(Instant::now() + LOOK);
        }
    }

    /// Looks for the processes of the commands that have none yet, among agy's own.
    fn find(&mut self, agy: u32) {
        let lacking = self
            .tasks
            .iter()
            .filter(|task| task.lacks_process())
            .count();
        if lacking == 0 {
            return;
        }
        let mut free = children(agy);
        free.retain(|pid| self.tasks.iter().all(|task| task.pid != Some(*pid)));
        for task in self.tasks.iter_mut().filter(|task| task.lacks_process()) {
            task.looks += 1;
            let runs = |pid: &u32| {
                let line = command_line(*pid).unwrap_or_default();
                let line = String::from_utf8_lossy(&line).replace('\0', " ");
                !task.command.is_empty() && line.contains(&task.command)
            };
            let found = free.iter().position(runs);
            let only = (lacking == 1 && free.len() == 1).then_some(0);
            task.pid = found.or(only).map(|at| free.remove(at));
            task.start = found.and(task.pid).map(process_start);
        }
    }

    /// Judges which commands in the background only serve, and which are gone. Whether something
    /// changed.
    pub(super) fn tick(&mut self, desk: &Desk, now: Instant) -> bool {
        if self.look.is_none_or(|at| now < at) {
            return false;
        }
        self.find(desk.host.identity.pid);
        let had = self.tasks.len();
        self.tasks.retain_mut(|task| !task.ended(now));
        let mut changed = self.tasks.len() != had;
        for task in &mut self.tasks {
            if let Some(pid) = task.pid {
                task.judge.read(&commands_listeners(&[pid]), now);
                let serving = task.judge.serving();
                changed |= std::mem::replace(&mut task.background.serving, serving) != serving;
            }
        }
        self.look = (!self.tasks.is_empty()).then(|| now + LOOK);
        changed
    }

    pub(super) fn due(&self) -> Option<Instant> {
        self.look
    }

    /// Whether the last the agent wrote is a whole reply.
    pub(super) fn finished(&self) -> bool {
        self.finished
    }

    /// Whether something runs in the background.
    pub(super) fn beside(&self) -> bool {
        !self.tasks.is_empty()
    }

    /// Whether something runs there whose end the agent waits for: a server has none.
    pub(super) fn goes_on(&self) -> bool {
        self.tasks.iter().any(|task| !task.background.serving)
    }

    pub(super) fn settle(&self, desk: &mut Desk) {
        let tasks = self.tasks.iter().map(|task| task.background.clone());
        desk.snapshot().background = tasks.collect();
    }

    pub(super) fn noted(&self) -> Value {
        let tasks = self.tasks.iter();
        let tasks = tasks.map(|task| (&task.background, task.pid, &task.start));
        let known = self.known.iter().map(|known| (&known.call, &known.row));
        json!({"step": self.step, "finished": self.finished, "calls_at": self.calls_at,
            "tasks": tasks.collect::<Vec<_>>(), "calls": known.collect::<Vec<_>>()})
    }

    pub(super) fn restore(&mut self, noted: &Value) {
        self.step = noted["step"].as_u64().unwrap_or_default();
        self.finished = noted["finished"] == true;
        self.calls_at = noted["calls_at"].as_u64().unwrap_or_default();
        let tasks: Vec<(Background, Option<u32>, Option<String>)> =
            serde_json::from_value(noted["tasks"].clone()).unwrap_or_default();
        self.tasks = (tasks.into_iter())
            .map(|(background, pid, start)| Task {
                pid,
                start,
                ..Task::new(background, "")
            })
            .collect();
        self.look = (!self.tasks.is_empty()).then(Instant::now);
        let calls: Vec<(String, Option<String>)> =
            serde_json::from_value(noted["calls"].clone()).unwrap_or_default();
        self.known = (calls.into_iter())
            .map(|(call, row)| Known {
                call,
                name: String::new(),
                input: Value::Null,
                row,
            })
            .collect();
    }
}
