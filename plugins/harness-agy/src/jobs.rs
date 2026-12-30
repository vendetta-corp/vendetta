//! What a conversation runs beside its replies (commands, timers and sub-agents), as its transcript
//! tells it. Its count, its list and the keeper all go by [`Jobs`].

use crate::{Agy, transcript, valid_id};
use chrono::{DateTime, FixedOffset};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use vendetta_harness::{
    JobOutput, JobWords, Plugin,
    status::{Background, BackgroundKind, MAX_BACKGROUND},
};
use vendetta_safe_fs::open_regular;

/// How far back a transcript is read for what still runs.
pub(crate) const TAIL: u64 = 16 * 1024 * 1024;
/// How far back a sub-agent's transcript is read for its last record.
const LAST: u64 = 1024 * 1024;
/// The most calls remembered, for the step that answers each.
const CALLS: usize = 64;
/// The most sub-agents remembered, as one that is over can be sent more work.
const CHILDREN: usize = 64;

const STARTED: &str = "Tool is running as a background task with task id: ";
const CHILD: &str = "Created the following subagent:";
const SENT: &str = "Message sent to ";
const KILLED: &str = "Successfully killed ";
const TIMER: &str = "\nTask Description: Timer: ";
const STILL: &str = "Background command is still running";
const RESTARTED: &str =
    "[Notice] All your subagents and background tasks have been stopped due to server restart";

/// What a step's record says after the times agy begins it with. Further in, the same words may be a
/// tool's output.
fn told(record: &Value) -> Option<&str> {
    if record["type"] != "GENERIC" || record["source"] != "MODEL" {
        return None;
    }
    let (_, rest) = record["content"]
        .as_str()?
        .strip_prefix("Created At: ")?
        .split_once('\n')?;
    match rest.strip_prefix("Completed At: ") {
        Some(rest) => Some(rest.split_once('\n')?.1),
        None => Some(rest),
    }
}

/// Whether `id` is a task's: `CONVERSATION/task-STEP`.
fn is_task(id: &str) -> bool {
    parts(id).is_some()
}

fn parts(id: &str) -> Option<(&str, &str)> {
    let (session, task) = id.split_once('/')?;
    let step = task.strip_prefix("task-")?;
    let number = !step.is_empty() && step.len() <= 20 && step.bytes().all(|b| b.is_ascii_digit());
    (valid_id(session) && number).then_some((session, task))
}

/// The background task a step's record says it started.
pub(crate) fn started(record: &Value) -> Option<&str> {
    let id = told(record)?.strip_prefix(STARTED)?;
    id.split_whitespace().next().filter(|id| is_task(id))
}

/// The sub-agent a step's record says it started.
fn child(record: &Value) -> Option<&str> {
    let (_, rest) = told(record)?
        .strip_prefix(CHILD)?
        .split_once("\"conversationId\": \"")?;
    rest.split('"').next().filter(|id| valid_id(id))
}

/// The jobs a record gives work to: those that start, and the sub-agents sent a message.
pub(crate) fn given(record: &Value) -> impl Iterator<Item = &str> {
    let began = started(record).or_else(|| child(record));
    began.into_iter().chain(sent(record))
}

/// What a step that went well says.
fn done(record: &Value) -> Option<&str> {
    told(record).filter(|_| record["status"] == "DONE")
}

/// The agents a step's record says a message went out to.
fn sent(record: &Value) -> impl Iterator<Item = &str> {
    let to = done(record).and_then(|told| told.strip_prefix(SENT));
    let to = to.and_then(|to| to.lines().next()).unwrap_or_default();
    to.split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .filter(|id| valid_id(id))
}

/// A message agy brings the agent, of which a record has one: who sent it, and its words.
fn message(record: &Value) -> Option<(&str, &str)> {
    if record["type"] != "SYSTEM_MESSAGE" || record["source"] != "SYSTEM" {
        return None;
    }
    let (_, rest) = record["content"]
        .as_str()?
        .split_once("[Message] timestamp=")?;
    let (_, rest) = rest.split_once(" sender=")?;
    let (sender, rest) = rest.split_once(' ')?;
    let (_, words) = rest.split_once("content=")?;
    Some((sender, words))
}

/// The task a message says ended.
pub(crate) fn told_over(record: &Value) -> Option<&str> {
    let (sender, words) = message(record)?;
    let named = words.strip_prefix("Task id \"")?.split('"').next()?;
    (named == sender && is_task(sender)).then_some(sender)
}

/// The job a record says is over: a command's end names it, a timer's only brings its prompt, a
/// sub-agent reports, and one the agent ends itself is told in its call's answer.
pub(crate) fn over(record: &Value) -> Option<&str> {
    if let Some((sender, words)) = message(record) {
        let ends = (is_task(sender) || valid_id(sender)) && !words.starts_with(STILL);
        return ends.then_some(sender);
    }
    let (id, rest) = told(record)?.strip_prefix("Task \"")?.split_once('"')?;
    (rest.trim_end() == " cancelled." && is_task(id)).then_some(id)
}

/// A text of a call's input: agy has written some as JSON of their own.
fn text<'v>(input: &'v Value, name: &str) -> Option<Cow<'v, str>> {
    let text = input[name].as_str()?;
    let inner = (text.starts_with('"'))
        .then(|| serde_json::from_str::<String>(text).ok())
        .flatten();
    let text = inner.map_or(Cow::Borrowed(text), Cow::Owned);
    (!text.trim().is_empty()).then_some(text)
}

/// Whose message drops the timer a call sets: a task's or an agent's id, or `any`.
fn until(input: &Value) -> Option<String> {
    let until = text(input, "TimerCondition")?;
    (until == "any" || is_task(&until) || valid_id(&until)).then(|| until.into_owned())
}

/// What the call that started a job says of it.
pub(crate) fn words(name: &str, input: &Value) -> JobWords {
    let own = |name: &str| text(input, name).map(Cow::into_owned);
    if name != "schedule" {
        return JobWords {
            description: own("toolSummary"),
            command: own("CommandLine"),
        };
    }
    let seconds = &input["DurationSeconds"];
    let seconds = (seconds.as_u64()).or_else(|| seconds.as_str()?.trim_matches('"').parse().ok());
    let timer = match seconds {
        Some(seconds) if seconds >= 60 && seconds % 60 == 0 => {
            format!("Timer, {} min", seconds / 60)
        }
        Some(seconds) => format!("Timer, {seconds} s"),
        None => "Timer".to_owned(),
    };
    JobWords {
        description: Some(match own("Prompt") {
            Some(prompt) => format!("{timer}: {prompt}"),
            None => timer,
        }),
        command: None,
    }
}

/// Where the task `id` of `transcript`'s own conversation prints to.
pub(crate) fn output(id: &str, transcript: &Path) -> Option<JobOutput> {
    let (session, task) = parts(id)?;
    if !Agy.accepts_session_path(transcript, session) {
        return None;
    }
    let own = Path::new(session)
        .join(".system_generated/tasks")
        .join(format!("{task}.log"));
    Some(JobOutput {
        files: vec![transcript.ancestors().nth(4)?.join(&own)],
        own,
        printed: false,
    })
}

#[derive(Clone)]
struct Made {
    step: u64,
    name: String,
    input: Value,
}

#[derive(Clone)]
pub(crate) struct Job {
    pub(crate) id: String,
    pub(crate) kind: BackgroundKind,
    /// The command line it was started with, or a sub-agent's role and type: in memory only.
    pub(crate) command: String,
    pub(crate) role: Option<String>,
    pub(crate) sort: Option<String>,
    /// Whose message a timer is dropped at, of which agy says nothing: see [`until`].
    until: Option<String>,
}

impl Job {
    pub(crate) fn background(&self) -> Background {
        Background {
            id: self.id.clone(),
            kind: self.kind,
            serving: false,
            commands: Vec::new(),
        }
    }
}

/// The work a sub-agent has: since when, and when its parent was stopped after that.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Asked {
    pub(crate) since: String,
    stopped: Option<String>,
}

/// What runs, by the records read so far.
#[derive(Clone, Default)]
pub(crate) struct Jobs {
    running: Vec<Job>,
    /// The sub-agents known, and when each was last given work.
    children: VecDeque<(Job, String)>,
    calls: VecDeque<Made>,
    /// When the turn was last cut short, and whether that is sure: agy cancels steps of its own too,
    /// and the turn goes on.
    cut: Option<(String, bool)>,
}

impl Jobs {
    /// Of the conversation in `transcript`.
    pub(crate) fn of(transcript: &Path) -> Self {
        let mut jobs = Self::default();
        let _ = jobs.follow(transcript, 0);
        jobs
    }

    /// Reads on from `at`, at most [`TAIL`] back from the end: where it is now.
    pub(crate) fn follow(&mut self, transcript: &Path, at: u64) -> std::io::Result<u64> {
        let mut file = open_regular(transcript)?;
        let length = file.metadata()?.len();
        let mut at = at.max(length.saturating_sub(TAIL));
        file.seek(SeekFrom::Start(at))?;
        let mut reader = BufReader::new(file.take(length.saturating_sub(at)));
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = reader.read_until(b'\n', &mut line)?;
            if read == 0 || line.last() != Some(&b'\n') {
                return Ok(at);
            }
            at += read as u64;
            if let Ok(record) = serde_json::from_slice(&line) {
                self.read(&record);
            }
        }
    }

    pub(crate) fn running(&self) -> &[Job] {
        &self.running
    }

    pub(crate) fn runs(&self, id: &str) -> bool {
        self.running.iter().any(|job| job.id == id)
    }

    /// The work the sub-agent `id` has.
    pub(crate) fn asked(&self, id: &str) -> Option<Asked> {
        let (_, since) = self.children.iter().find(|(job, _)| job.id == id)?;
        let cut = self.cut.as_ref().map(|(at, _)| at);
        let stopped = cut.filter(|cut| time(cut).is_some() && time(cut) >= time(since));
        Some(Asked {
            since: since.clone(),
            stopped: stopped.cloned(),
        })
    }

    pub(crate) fn ended(&mut self, id: &str) {
        self.running.retain(|job| job.id != id);
    }

    /// Takes in a record. Whether it is a message, which wakes the agent.
    pub(crate) fn read(&mut self, record: &Value) -> bool {
        let at = record["created_at"].as_str().unwrap_or_default();
        for call in crate::tail::calls(record) {
            if self.calls.len() >= CALLS {
                self.calls.pop_front();
            }
            let read = [
                "run_command",
                "schedule",
                "invoke_subagent",
                "manage_subagents",
            ];
            self.calls.push_back(Made {
                step: call.step,
                input: match read.contains(&&*call.name) {
                    true => call.input,
                    false => Value::Null,
                },
                name: call.name,
            });
        }
        self.stopped(record, at);
        if let Some(id) = started(record) {
            self.began(id, false, record);
        } else if let Some(id) = child(record) {
            let job = self.began(id, true, record);
            self.children.retain(|(known, _)| known.id != id);
            if self.children.len() >= CHILDREN {
                self.children.pop_front();
            }
            self.children.push_back((job, at.to_owned()));
        } else if let Some(id) = over(record) {
            self.ended(id);
        } else if done(record).is_some_and(|told| told.starts_with(KILLED)) {
            self.killed(record);
        } else if self
            .made(record)
            .is_none_or(|made| made.name == "send_message")
        {
            sent(record).for_each(|to| self.sent(to, at));
        }
        let Some((sender, words)) = message(record) else {
            return false;
        };
        if sender == "system" && words.starts_with(RESTARTED) {
            self.running.clear();
        }
        self.running
            .retain(|job| (job.until.as_deref()).is_none_or(|of| of != "any" && of != sender));
        true
    }

    /// The call a step's record answers: the steps of a reply's calls follow it in their order.
    fn made(&self, record: &Value) -> Option<&Made> {
        let step = record["step_index"].as_u64();
        (self.calls.iter().rev()).find(|call| Some(call.step) == step)
    }

    /// Goes by a record that cuts the turn short, or shows that it went on.
    fn stopped(&mut self, record: &Value, at: &str) {
        let reply = record["type"] == "PLANNER_RESPONSE";
        if crate::log::cut_short(record) {
            self.cut = Some((at.to_owned(), reply));
        } else if record["type"] == "USER_INPUT" {
            self.cut.iter_mut().for_each(|(_, sure)| *sure = true);
        } else if reply {
            self.cut.take_if(|(_, sure)| !*sure);
        }
    }

    /// The agent ended sub-agents, which its call names.
    fn killed(&mut self, record: &Value) {
        let made = self.made(record);
        let Some(made) = made.filter(|made| made.name == "manage_subagents") else {
            return;
        };
        let all = text(&made.input, "Action").as_deref() == Some("kill_all");
        let named = made.input["ConversationIds"].to_string();
        self.running
            .retain(|job| job.kind != BackgroundKind::Subagent || !all && !named.contains(&job.id));
    }

    fn began(&mut self, id: &str, child: bool, record: &Value) -> Job {
        let (name, input) = match self.made(record) {
            Some(made) => (made.name.as_str(), &made.input),
            None if told(record).is_some_and(|told| told.contains(TIMER)) => {
                ("schedule", &Value::Null)
            }
            None => ("run_command", &Value::Null),
        };
        let own = |name: &str| text(input, name).map(Cow::into_owned);
        let job = Job {
            id: id.to_owned(),
            kind: match name {
                _ if child => BackgroundKind::Subagent,
                "run_command" => BackgroundKind::Shell,
                _ => BackgroundKind::Task,
            },
            command: own("CommandLine").unwrap_or_default(),
            role: own("Role"),
            sort: own("TypeName"),
            until: until(input),
        };
        self.ended(id);
        if self.running.len() >= MAX_BACKGROUND {
            self.running.remove(0);
        }
        self.running.push(job.clone());
        job
    }

    /// A message of the agent's went out: a sub-agent that was over works again.
    fn sent(&mut self, to: &str, at: &str) {
        let known = |(job, _): &&mut (Job, String)| job.id == to;
        let Some((job, since)) = self.children.iter_mut().find(known) else {
            return;
        };
        *since = at.to_owned();
        let job = job.clone();
        if !self.runs(&job.id) && self.running.len() < MAX_BACKGROUND {
            self.running.push(job);
        }
    }

    /// What the next keeper needs beside the ids that run: no words.
    pub(crate) fn noted(&self) -> Value {
        let timers = self.running.iter();
        let timers = timers.filter_map(|job| Some((&job.id, job.until.as_ref()?)));
        let children = self.children.iter().map(|(job, since)| (&job.id, since));
        // Timers whose start is not told yet.
        let calls = self.calls.iter().filter(|call| call.name == "schedule");
        let calls = calls.filter_map(|call| Some((call.step, until(&call.input)?)));
        serde_json::json!({"timers": timers.collect::<Vec<_>>(), "cut": self.cut,
            "children": children.collect::<Vec<_>>(), "calls": calls.collect::<Vec<_>>()})
    }

    /// From [`noted`](Self::noted), with what ran then.
    pub(crate) fn restored(noted: &Value, running: &[Background]) -> Self {
        let pairs = |name: &str| -> Vec<(String, String)> {
            serde_json::from_value(noted[name].clone()).unwrap_or_default()
        };
        let timers = pairs("timers");
        let calls: Vec<(u64, String)> =
            serde_json::from_value(noted["calls"].clone()).unwrap_or_default();
        let calls = calls.into_iter().map(|(step, until)| Made {
            step,
            name: "schedule".to_owned(),
            input: serde_json::json!({"TimerCondition": until}),
        });
        let job = |id: &str, kind| Job {
            id: id.to_owned(),
            kind,
            command: String::new(),
            role: None,
            sort: None,
            until: (timers.iter().find(|(timer, _)| timer == id)).map(|(_, until)| until.clone()),
        };
        Self {
            running: running.iter().map(|one| job(&one.id, one.kind)).collect(),
            children: (pairs("children").into_iter())
                .map(|(id, since)| (job(&id, BackgroundKind::Subagent), since))
                .collect(),
            calls: calls.collect(),
            cut: serde_json::from_value(noted["cut"].clone()).unwrap_or_default(),
        }
    }
}

/// agy's folder, of a conversation's `transcript`.
pub(crate) fn data_of(transcript: &Path) -> Option<PathBuf> {
    Some(transcript.ancestors().nth(5)?.to_owned())
}

fn time(text: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(text).ok()
}

/// Whether the sub-agent `id` is done with what it was `asked`, by its own transcript under `data`:
/// its last record is its reply or was cut short, or it wrote nothing since its parent was stopped;
/// and it runs nothing. Its report may not have come, or never.
pub(crate) fn rests(data: &Path, id: &str, asked: &Asked) -> bool {
    if !valid_id(id) {
        return false;
    }
    let path = transcript(data, id);
    let last = last(&path).unwrap_or_default();
    let wrote = last["created_at"].as_str().and_then(time);
    let over = Agy.is_final_record(&last) || crate::log::cut_short(&last);
    let stopped = asked.stopped.as_deref().and_then(time);
    let rests = over && wrote >= time(&asked.since) || stopped.is_some() && wrote <= stopped;
    rests && Jobs::of(&path).running.is_empty()
}

fn last(path: &Path) -> Option<Value> {
    let mut file = open_regular(path).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(LAST)))
        .ok()?;
    let mut bytes = Vec::new();
    file.take(LAST).read_to_end(&mut bytes).ok()?;
    let line = bytes.strip_suffix(b"\n")?;
    let from = line.iter().rposition(|byte| *byte == b'\n');
    serde_json::from_slice(&line[from.map_or(0, |at| at + 1)..]).ok()
}

/// What the conversation in `transcript` runs now, oldest first.
pub(crate) fn running(transcript: &Path) -> Vec<Background> {
    let (jobs, data) = (Jobs::of(transcript), data_of(transcript));
    let works = |job: &&Job| match (&data, jobs.asked(&job.id)) {
        (Some(data), Some(asked)) => !rests(data, &job.id, &asked),
        _ => true,
    };
    (jobs.running.iter().filter(works))
        .map(Job::background)
        .collect()
}
