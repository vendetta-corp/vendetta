//! Programs no harness knows, listed from the status they report themselves
//! with OSC 7501, which terminals carry on their panes. A harness's agent in the
//! pane stays authoritative; such a program is shown, never prompted.
use crate::terminals::terminal::Pane;
use vendetta_base::harnesses as registry;
use vendetta_protocol::agent::Agent;
use vendetta_protocol::pane::{ProgramState, ProgramStatus, ProgramWait, is_shell};
use vendetta_protocol::{ProviderId, State};

/// What an agent reported through OSC 7501 says it came from.
pub const SOURCE: &str = "osc7501";

/// Each pane with no agent whose program reports its status gets that
/// program as an agent.
pub fn place(panes: &mut [Pane]) {
    for pane in panes
        .iter_mut()
        .filter(|pane| !pane.dead && pane.agents.is_empty())
    {
        if let Some(agent) = pane.program.as_ref().and_then(agent) {
            pane.agents.push(agent);
        }
    }
}

/// The agent a pane's status names: its reporter, while it runs and is no
/// shell, the program that reported having exited.
fn agent(program: &ProgramStatus) -> Option<Agent> {
    agent_unless(program, |name, pid| {
        let command_line = vendetta_protocol_rt::process::command_line(pid).unwrap_or_default();
        crate::agents::harness::detect::agent(name, &command_line, pid).is_some()
    })
}

/// As [`agent`], but none for a process `harnessed` says a harness lists: its
/// harness's status is the one shown, and while that is not in yet (as it
/// starts, as it ends) it is not a program, which would get a chat of its own.
fn agent_unless(program: &ProgramStatus, harnessed: impl Fn(&str, u32) -> bool) -> Option<Agent> {
    use vendetta_protocol_rt::process;
    if program.pid == 0
        || program.start.is_empty()
        || process::process_start(program.pid) != program.start
        || process::owner(program.pid) != Some(process::uid())
    {
        return None;
    }
    let (_, name) = process::info(program.pid)?;
    if is_shell(&name) || harnessed(&name, program.pid) {
        return None;
    }
    let cwd = process::cwd(program.pid)
        .and_then(|path| path.to_str().map(String::from))
        .unwrap_or_default();
    let title = [&program.title, &program.app, &name]
        .into_iter()
        .find(|text| !text.trim().is_empty())
        .map(|text| text.trim().to_owned())
        .unwrap_or_default();
    let (state, question_pending, detail) = shown(program);
    Some(Agent {
        provider: ProviderId::new(registry::PROGRAM).ok()?,
        title,
        pid: program.pid,
        session_id: String::new(),
        state,
        question_pending,
        detail,
        updated_ms: program.updated_ms,
        source: SOURCE.into(),
        cwd,
        bridge_stale_ms: None,
        limit_resets_ms: None,
        auth_failed: None,
        background: None,
        running_jobs: 0,
        // Its status changes as a whole: working since it last changed.
        turn_started_ms: (state == State::Running).then_some(program.updated_ms),
        permission_mode: None,
        choice_ms: None,
        compacting_ms: None,
        headless: false,
    })
}

/// A program's state as an agent's, whether it asks a question, and its
/// detail: the program's own line, else what its state means.
fn shown(program: &ProgramStatus) -> (State, bool, String) {
    let (state, question, fallback) = match (program.state, program.kind) {
        (ProgramState::Idle, _) => (State::Idle, false, ""),
        (ProgramState::Working, _) => (State::Running, false, ""),
        (ProgramState::Done, _) => (State::Idle, false, "Done"),
        (ProgramState::Error, _) => (State::Idle, false, "Failed"),
        (ProgramState::Blocked, Some(ProgramWait::Permission)) => {
            (State::Approval, false, "Needs permission")
        }
        (ProgramState::Blocked, Some(ProgramWait::Question)) => {
            (State::Input, true, "Asks a question")
        }
        (ProgramState::Blocked, Some(ProgramWait::Auth)) => (State::Input, false, "Needs a login"),
        (ProgramState::Blocked, None) => (State::Input, false, "Needs you"),
    };
    let mut detail = match (program.state, program.msg.trim()) {
        (ProgramState::Error, "") => fallback.to_owned(),
        (ProgramState::Error, msg) => format!("Failed: {msg}"),
        (_, "") => fallback.to_owned(),
        (_, msg) => msg.to_owned(),
    };
    if let Some(progress) = program.progress {
        detail = if detail.is_empty() {
            format!("{progress}%")
        } else {
            format!("{progress}% · {detail}")
        };
    }
    (state, question, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: ProgramState, kind: Option<ProgramWait>) -> ProgramStatus {
        let pid = std::process::id();
        ProgramStatus {
            state,
            kind,
            progress: None,
            app: "demo".into(),
            title: String::new(),
            msg: String::new(),
            pid,
            start: vendetta_protocol_rt::process::process_start(pid),
            updated_ms: 42,
        }
    }

    #[test]
    fn states_read_as_an_agents() {
        let shown_as = |state, kind| {
            let (state, question, detail) = shown(&status(state, kind));
            (state, question, detail)
        };
        assert_eq!(
            shown_as(ProgramState::Working, None),
            (State::Running, false, String::new())
        );
        assert_eq!(
            shown_as(ProgramState::Blocked, Some(ProgramWait::Permission)),
            (State::Approval, false, "Needs permission".into())
        );
        assert_eq!(
            shown_as(ProgramState::Blocked, Some(ProgramWait::Question)),
            (State::Input, true, "Asks a question".into())
        );
        assert_eq!(
            shown_as(ProgramState::Done, None),
            (State::Idle, false, "Done".into())
        );
        let mut failed = status(ProgramState::Error, None);
        failed.msg = "disk full".into();
        assert_eq!(shown(&failed).2, "Failed: disk full");
        let mut working = status(ProgramState::Working, None);
        working.progress = Some(40);
        working.msg = "Fetching".into();
        assert_eq!(shown(&working).2, "40% · Fetching");
    }

    #[test]
    fn a_live_reporter_is_an_agent_named_by_its_app() {
        let agent = agent(&status(ProgramState::Working, None)).unwrap();
        assert_eq!(agent.provider.as_str(), registry::PROGRAM);
        assert_eq!(
            (agent.title.as_str(), agent.pid),
            ("demo", std::process::id())
        );
        assert_eq!((agent.updated_ms, agent.source.as_str()), (42, SOURCE));
        let mut titled = status(ProgramState::Working, None);
        titled.title = "Nightly sync".into();
        assert_eq!(super::agent(&titled).unwrap().title, "Nightly sync");
        let mut gone = status(ProgramState::Working, None);
        gone.start = "1".into();
        assert!(super::agent(&gone).is_none());
    }

    #[test]
    fn a_harnesss_own_process_is_never_a_program() {
        let reporting = status(ProgramState::Idle, None);
        assert!(agent_unless(&reporting, |_, _| true).is_none());
        let asked = std::cell::Cell::new(None);
        assert!(
            agent_unless(&reporting, |name, pid| {
                asked.set(Some((name.to_owned(), pid)));
                false
            })
            .is_some()
        );
        let (_, name) = vendetta_protocol_rt::process::info(std::process::id()).unwrap();
        assert_eq!(asked.take(), Some((name, std::process::id())));
    }
}
