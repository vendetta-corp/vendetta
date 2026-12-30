//! An agent's background jobs as every client shows them: the list's rows and its note, and one job
//! opened, kept as it was when a read fails or the job ends.
use serde::{Deserialize, Serialize};
use vendetta_app_wire::{AgentJob, AgentJobKind, AgentJobs};
#[cfg(feature = "wasm")]
use wasm_bindgen::prelude::wasm_bindgen;

/// One job, as its row shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct KitJob {
    pub id: String,
    /// What it is: its description or command, else its kind.
    pub title: String,
    /// Its kind, under a title that is not it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    /// There is more to see of it.
    pub opens: bool,
}

/// The list: its rows, and a sentence for what they don't say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct KitJobs {
    pub jobs: Vec<KitJob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One job opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[serde(rename_all = "camelCase")]
pub struct KitJobRead {
    pub job: KitJob,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    pub command_cut: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// `output` starts after the output's start.
    pub output_cut: bool,
    /// It runs no more; what it showed stays.
    pub ended: bool,
    /// A sentence for what is not there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// An answer to `agent_jobs`: the jobs, or why there are none.
pub type Answer = Result<AgentJobs, String>;

const ENDED: &str = "This job ended.";
const UNKNOWN: &str = "Vendetta can't tell whether this job still runs.";
const TOO_OLD: &str = "Vendetta on its computer is too old to say what they are.";

/// The entry's words where nothing else tells of the jobs: "2 background jobs".
#[cfg_attr(feature = "wasm", wasm_bindgen(js_name = jobsLabel))]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn jobs_label(count: u32) -> String {
    match count {
        1 => "1 background job".to_owned(),
        count => format!("{count} background jobs"),
    }
}

/// An app server of a release without the read refuses its frame.
fn answered(answer: Answer) -> Answer {
    match answer {
        Err(message) if message == "Unsupported request" => Ok(AgentJobs {
            untold: true,
            ..AgentJobs::default()
        }),
        answer => answer,
    }
}

fn row(job: &AgentJob, told: bool) -> KitJob {
    let label = match job.kind {
        AgentJobKind::Command => "Command",
        AgentJobKind::Server => "Server",
        AgentJobKind::Watcher => "Watcher",
        AgentJobKind::Subagent => "Subagent",
        AgentJobKind::Task => "Task",
    };
    let title = job.title.clone().filter(|title| !title.trim().is_empty());
    KitJob {
        id: job.id.clone(),
        kind: title.is_some().then(|| label.to_owned()),
        title: title.unwrap_or_else(|| label.to_owned()),
        started_ms: job.started_ms,
        opens: told && job.kind != AgentJobKind::Subagent,
    }
}

/// The list `answer` makes, over the one `held`, which stays when a read fails. `subagents`: the chat
/// lists its subagents itself, so they are not here too. `harness` is its name, where it is known.
pub fn jobs_view(
    held: Option<KitJobs>,
    answer: Answer,
    harness: Option<&str>,
    subagents: bool,
) -> KitJobs {
    let answer = match answered(answer) {
        Ok(answer) => answer,
        Err(message) => {
            return held.unwrap_or(KitJobs {
                jobs: Vec::new(),
                note: Some(message),
            });
        }
    };
    let jobs: Vec<KitJob> = (answer.jobs.iter())
        .filter(|job| !(subagents && job.kind == AgentJobKind::Subagent))
        .map(|job| row(job, !answer.untold))
        .collect();
    let note = match (answer.untold, jobs.is_empty()) {
        (true, true) => Some(TOO_OLD.to_owned()),
        (true, false) => Some(format!(
            "{} doesn't say what they are.",
            harness.unwrap_or("Its agent")
        )),
        (false, true) => Some("Nothing runs in the background now.".to_owned()),
        (false, false) => None,
    };
    KitJobs { jobs, note }
}

/// A job as its row opens it, before anything of it is read.
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn job_opened(job: KitJob) -> KitJobRead {
    KitJobRead {
        job,
        command: None,
        command_cut: false,
        output: None,
        output_cut: false,
        ended: false,
        note: None,
    }
}

/// The open job after `answer`: refreshed, or as it was once it ended or a read failed.
pub fn job_read(mut held: KitJobRead, answer: Answer) -> KitJobRead {
    let shown = held.command.is_some() || held.output.is_some();
    let answer = match answered(answer) {
        Ok(answer) => answer,
        Err(message) => {
            if !shown {
                held.note = Some(message);
            }
            return held;
        }
    };
    if answer.untold {
        held.note = (!shown).then(|| TOO_OLD.to_owned());
        return held;
    }
    let job = answer.jobs.iter().find(|job| job.id == held.job.id);
    if let Some(job) = job {
        held.job = row(job, true);
    }
    let open = answer.open.filter(|open| open.id == held.job.id);
    held.ended = open.as_ref().is_some_and(|open| open.ended);
    let state = match job {
        _ if held.ended => Some(ENDED),
        None => Some(UNKNOWN),
        Some(_) => None,
    };
    let Some(open) = open else {
        held.note = state.map(str::to_owned).or(held.note);
        return held;
    };
    held.note = state.map(str::to_owned).or_else(|| match &open.output {
        Some(output) if output.is_empty() => Some("No output yet.".to_owned()),
        Some(_) => None,
        None if held.output.is_some() => None,
        None => Some("Its output can't be read.".to_owned()),
    });
    if open.command.is_some() {
        held.command = open.command;
        held.command_cut = open.command_truncated;
    }
    if open.output.is_some() {
        held.output = open.output.filter(|output| !output.is_empty());
        held.output_cut = open.output_truncated;
    }
    held
}

/// `jobs` as the wire's JSON, else why there is none.
pub fn answer(jobs: Option<&str>, failed: Option<String>) -> Answer {
    match (jobs.map(serde_json::from_str), failed) {
        (Some(Ok(jobs)), _) => Ok(jobs),
        (_, failed) => Err(failed.unwrap_or_else(|| "Couldn't read its jobs.".to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn told(value: serde_json::Value) -> Answer {
        Ok(serde_json::from_value(value).unwrap())
    }

    fn view(answer: Answer, subagents: bool) -> KitJobs {
        jobs_view(None, answer, Some("Codex"), subagents)
    }

    #[test]
    fn the_list_names_each_job_and_a_subagent_once() {
        let jobs = json!({"jobs": [
            {"id": "a", "kind": "command", "title": "Run the checks", "started_ms": 7},
            {"id": "b", "kind": "server", "title": "Serve the site"},
            {"id": "c", "kind": "subagent"},
            {"id": "d", "kind": "watcher"}]});
        let shown = |subagents| {
            let view = view(told(jobs.clone()), subagents);
            assert_eq!(view.note, None);
            (view.jobs.into_iter())
                .map(|job| (job.title, job.kind, job.opens))
                .collect::<Vec<_>>()
        };
        let command = (
            "Run the checks".to_owned(),
            Some("Command".to_owned()),
            true,
        );
        let server = ("Serve the site".to_owned(), Some("Server".to_owned()), true);
        let subagent = ("Subagent".to_owned(), None, false);
        let watcher = ("Watcher".to_owned(), None, true);
        assert_eq!(
            shown(false),
            [command.clone(), server.clone(), subagent, watcher.clone()]
        );
        // The chat lists its subagents itself.
        assert_eq!(shown(true), [command, server, watcher]);
    }

    #[test]
    fn a_list_that_cant_be_told_says_why() {
        let bare = view(
            told(json!({"untold": true, "jobs": [{"id": "a", "kind": "command"}]})),
            false,
        );
        assert_eq!(
            bare.note.as_deref(),
            Some("Codex doesn't say what they are.")
        );
        assert!(!bare.jobs[0].opens);
        let unnamed = jobs_view(
            None,
            told(json!({"untold": true, "jobs": [{"id": "a", "kind": "command"}]})),
            None,
            false,
        );
        assert_eq!(
            unnamed.note.as_deref(),
            Some("Its agent doesn't say what they are.")
        );
        // An older worker, and an older app server.
        for answer in [
            told(json!({"untold": true, "jobs": []})),
            Err("Unsupported request".to_owned()),
        ] {
            assert_eq!(view(answer, false).note.as_deref(), Some(TOO_OLD));
        }
        let none = view(told(json!({"jobs": []})), false);
        assert_eq!(
            none.note.as_deref(),
            Some("Nothing runs in the background now.")
        );
        // A read that fails says why, and changes nothing already shown.
        let failed = || Err("The agent didn't answer".to_owned());
        assert_eq!(
            view(failed(), false).note.as_deref(),
            Some("The agent didn't answer")
        );
        assert_eq!(
            jobs_view(Some(bare.clone()), failed(), Some("Codex"), false),
            bare
        );
    }

    #[test]
    fn an_open_job_ended_only_once_it_was_seen_to_and_keeps_what_it_showed() {
        let list = view(
            told(json!({"jobs": [{"id": "a", "kind": "command"}]})),
            false,
        );
        let reply = |output: &str| {
            told(
                json!({"jobs": [{"id": "a", "kind": "command", "title": "Run the checks"}],
                "open": {"id": "a", "command": "make check", "output": output,
                    "output_truncated": true}}),
            )
        };
        let quiet = job_read(job_opened(list.jobs[0].clone()), reply(""));
        assert_eq!(quiet.command.as_deref(), Some("make check"));
        assert_eq!(
            (quiet.output.as_deref(), quiet.note.as_deref()),
            (None, Some("No output yet."))
        );
        let open = job_read(quiet, reply("one\ntwo"));
        assert_eq!(
            (open.output.as_deref(), open.output_cut, open.note.as_ref()),
            (Some("one\ntwo"), true, None)
        );
        assert_eq!(open.job.title, "Run the checks");
        assert_eq!(job_read(open.clone(), Err("Busy".into())), open);
        // Not listed is not ended: with nothing said of it, and with what it printed since.
        let unlisted = job_read(open.clone(), told(json!({"jobs": []})));
        assert_eq!(
            (unlisted.ended, unlisted.note.as_deref()),
            (false, Some(UNKNOWN))
        );
        assert_eq!(
            (&unlisted.output, &unlisted.command),
            (&open.output, &open.command)
        );
        let printed = told(json!({"jobs": [], "open": {"id": "a", "output": "three"}}));
        let printed = job_read(unlisted, printed);
        assert_eq!(
            (printed.ended, printed.note.as_deref()),
            (false, Some(UNKNOWN))
        );
        assert_eq!(printed.output.as_deref(), Some("three"));
        let back = job_read(printed.clone(), reply("four"));
        assert_eq!((back.ended, back.note), (false, None));
        let ended = told(json!({"jobs": [], "open": {"id": "a", "output": "five", "ended": true}}));
        let ended = job_read(printed, ended);
        assert_eq!((ended.ended, ended.note.as_deref()), (true, Some(ENDED)));
        assert_eq!(ended.output.as_deref(), Some("five"));
        assert_eq!(ended.command, open.command);
    }

    #[test]
    fn output_that_cant_be_read_says_so_at_every_read_until_some_was_shown() {
        let list = view(
            told(json!({"jobs": [{"id": "a", "kind": "command"}]})),
            false,
        );
        let reply = |output: Option<&str>| {
            told(json!({"jobs": [{"id": "a", "kind": "command"}],
                "open": {"id": "a", "command": "make check", "output": output}}))
        };
        let mut read = job_opened(list.jobs[0].clone());
        for _ in 0..2 {
            read = job_read(read, reply(None));
            assert_eq!(read.command.as_deref(), Some("make check"));
            assert_eq!(read.note.as_deref(), Some("Its output can't be read."));
        }
        let shown = job_read(read, reply(Some("one")));
        assert_eq!(job_read(shown.clone(), reply(None)), shown);
        assert_eq!((shown.output.as_deref(), shown.note), (Some("one"), None));
    }

    #[test]
    fn one_job_is_one() {
        assert_eq!(jobs_label(1), "1 background job");
        assert_eq!(jobs_label(3), "3 background jobs");
    }
}
