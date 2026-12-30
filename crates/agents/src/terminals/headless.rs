//! Launches with no terminal: a harness's own program keeps the agent (`vendetta-harness-ID keep`)
//! in a session of its own, and on Linux a scope of its own, so that it outlives the worker. What
//! reads a screen or types has nothing here to do it with.
use super::terminal::{
    Input, LaunchDestination, LaunchReceipt, Pane, PaneProcess, Screen, Session, Terminal,
    TerminalRef, Terminals,
};
use crate::agents::{launch::NothingStarted, master_start::Receipt, message_log, stopping};
use anyhow::{Context, Result, bail, ensure};
use std::{
    cell::RefCell,
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};
use vendetta_harness::native::{self, Kept, keep_lock};
use vendetta_protocol::rpc::agents::EndedBy;

/// The kind its server identities start with.
pub const KIND: &str = "headless";
/// The longest a launch waits for the keeper, which itself answers sooner.
const START: Duration = Duration::from_secs(20);

/// The server agents without a terminal are listed and saved under, for this boot.
pub fn server() -> String {
    format!(
        "{KIND}:keeper,1,1,{}",
        vendetta_protocol_rt::process::boot_id()
    )
}

thread_local! {
    /// Workflow text for the headless launch in progress on this thread.
    static INSTRUCTIONS: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The most workflow text written to a keeper's stdin (1 MiB, matching the keeper's read cap).
const MAX_INSTRUCTIONS: usize = 1024 * 1024;

/// Runs `launch` with `instructions` handed to any headless keeper it starts.
pub fn with_instructions<T>(instructions: Option<String>, launch: impl FnOnce() -> T) -> T {
    struct Reset(Option<String>);
    impl Drop for Reset {
        fn drop(&mut self) {
            INSTRUCTIONS.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let prior = INSTRUCTIONS.with(|slot| slot.replace(instructions));
    let _reset = Reset(prior);
    launch()
}

/// The launches of `provider`, placed in none of these terminals.
pub struct Headless<'a> {
    pub terminals: &'a Terminals,
    pub provider: &'a str,
}

fn no_screen<T>() -> Result<T> {
    bail!("This agent runs without a terminal")
}

impl Terminal for Headless<'_> {
    fn socket(&self) -> &Path {
        self.terminals.socket()
    }
    fn server_key(&self) -> Result<String> {
        Ok(server())
    }
    fn headless(&self) -> bool {
        true
    }
    fn panes(&self) -> Result<Vec<Pane>> {
        Terminal::panes(self.terminals)
    }
    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        Terminal::sessions(self.terminals)
    }
    fn capture(&self, _: &Pane, _: u32) -> Result<String> {
        no_screen()
    }
    fn screen(&self, _: &Pane) -> Result<Screen> {
        no_screen()
    }
    fn input_activity(&self, _: &str, _: &str, _: &Pane) -> Result<String> {
        no_screen()
    }
    fn input_revisions(&self) -> String {
        String::new()
    }
    fn pin(&self, _: &Pane) -> Result<Box<dyn Input>> {
        no_screen()
    }
    fn master_receipt(&self, _: &TerminalRef) -> Result<Receipt> {
        no_screen()
    }

    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
        match destination {
            LaunchDestination::New { name } => Ok((*name).to_owned()),
            LaunchDestination::Existing { .. } => {
                bail!("An agent without a terminal starts in no session")
            }
        }
    }

    fn place(
        &self,
        cwd: &str,
        _: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        let instructions = INSTRUCTIONS
            .with(|slot| slot.borrow_mut().take())
            .filter(|text| !text.is_empty());
        let keep = keeper(self.provider, cwd, command, instructions.is_some())
            .map_err(|error| NothingStarted(format!("{error:#}")))?;
        Ok(LaunchReceipt {
            target: String::new(),
            server_key: server(),
            launch_token: None,
            process: Some(started(keep, instructions)?),
        })
    }
}

/// Refuses a `command` of `provider` that surely would not run without a terminal.
pub fn check(provider: &str, cwd: &str, command: &[&str]) -> Result<()> {
    let mut check = program(provider, cwd)?;
    let check = check.args(["keep", "--check"]).args(command);
    let said = check.stdin(Stdio::null()).output()?;
    let why = String::from_utf8_lossy(&said.stderr);
    ensure!(said.status.success(), "{}", why.trim());
    Ok(())
}

/// How soon a keeper that did not come up is started again, at first; each time after that doubles.
const AGAIN: Duration = Duration::from_secs(2);

/// Looks after what keepers left: an agent that runs on without one gets the next, and one that is
/// gone too has its chat told what was lost with it, if anything was.
pub(crate) fn tend() {
    type Tried = HashMap<PathBuf, (u32, Instant)>;
    vendetta_instance::instance_local! {
        static TRIED: Mutex<Option<Tried>> = Mutex::new(None);
    }
    let mut tried = TRIED.lock().unwrap_or_else(PoisonError::into_inner);
    let tried = tried.get_or_insert_with(HashMap::new);
    let kept = Kept::all();
    tried.retain(|path, _| kept.iter().any(|(other, _)| other == path));
    native::clear_unnoted();
    for (path, kept) in kept {
        let Some(lock) = keep_lock(&path) else {
            tried.remove(&path);
            continue;
        };
        if !kept.runs() {
            // As its keeper left it, which may have ended since it was read.
            let last = std::fs::read(&path).ok();
            let last = last.and_then(|last| serde_json::from_slice(&last).ok());
            if tell_lost(&last.unwrap_or(kept)) {
                native::clear_kept(&path);
            }
        } else if tried.get(&path).is_none_or(|(_, at)| Instant::now() >= *at) {
            let times = tried.get(&path).map_or(0, |(times, _)| *times);
            tried.insert(
                path,
                (times + 1, Instant::now() + AGAIN * (1 << times.min(6))),
            );
            // The next keeper takes it.
            drop(lock);
            if let Err(error) = adopt(&kept) {
                eprintln!("Agent {} has no keeper: {error:#}", kept.pid);
            }
        }
    }
}

fn adopt(kept: &Kept) -> Result<()> {
    let program = crate::agents::native::helper_program(&kept.provider)?;
    let mut keep = vendetta_instance::command(program);
    keep.args(["keep", "--adopt", &kept.pid.to_string()]);
    let mut keeper = vendetta_instance::own_scope(keep, "keeper")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Reaped when it ends, while this worker runs.
    vendetta_instance::spawn(move || keeper.wait());
    Ok(())
}

/// Tells the message log which rows the messages of `kept`, which ended, are, and says in its chat
/// what of its work went with it. One that Vendetta ended was meant to. False, and nothing is said
/// there, while the log can't hear of its messages.
pub(crate) fn tell_lost(kept: &Kept) -> bool {
    let boot = vendetta_protocol_rt::process::boot_id();
    let (id, pid, start) = (&*kept.provider, kept.pid, &*kept.start);
    let process = vendetta_protocol::process_key(boot, id, pid, start);
    let chat = (id.to_owned(), kept.session.clone());
    let deaf = || message_log::inbox::is_kept() && !message_log::inbox::never_opens();
    let rows = &kept.rows;
    if !rows.is_empty() && !message_log::were_stored(chat.clone(), rows.clone()) && deaf() {
        return false;
    }
    let ended = stopping::ended(&process);
    if ended == Some(EndedBy::Stopped) || stopping::closed(&process) {
        return true;
    }
    if message_log::inbox::hidden() {
        return false;
    }
    // It says of each when it reads it, so these it never did.
    let again = |unread: &String| message_log::waits_again(chat.clone(), unread.clone());
    let heard = kept.unread.iter().all(again);
    if !heard && deaf() {
        return false;
    }
    if ended.is_some() {
        return true;
    }
    let left = heard && !kept.unread.is_empty();
    let lost = match (kept.half, kept.running && !stopping::rested(&process)) {
        (true, _) => "ended while a message was being handed over.",
        (_, true) => "ended in the middle of its turn.",
        _ if left => "ended.",
        _ => return true,
    };
    let name = vendetta_base::harnesses::get(id).map_or(id, |its| &its.declaration.name);
    let waits = match left || waits_here(kept) {
        true => " What waited for it goes with your next message.",
        false => "",
    };
    let chat = vendetta_protocol::conversation_key(boot, id, pid, start, &kept.session);
    crate::agents::annotations::worker_note(&chat, &format!("{name} {lost}{waits}"));
    true
}

/// Whether what a keeper noted of an agent that ended is still there: of the process `to`, or, where
/// that is not known, of one that had the conversation `key`.
pub(crate) fn is_noted(key: &(String, String), to: Option<(u32, &str)>) -> bool {
    Kept::all().iter().any(|(_, kept)| match to {
        Some((pid, start)) => kept.pid == pid && kept.start == start,
        None => (&kept.provider, &kept.session) == (&key.0, &key.1) && !kept.runs(),
    })
}

/// Whether a keeper noted an agent of `conversation` that has not ended, which may be in no listing
/// and no history yet. In doubt, yes.
pub fn may_run(conversation: &str) -> bool {
    let missing = |error: &std::io::Error| error.kind() == std::io::ErrorKind::NotFound;
    let mut files = match std::fs::read_dir(native::keep_directory()) {
        Ok(files) => files,
        Err(error) => return !missing(&error),
    };
    files.any(|file| {
        let Ok(path) = file.map(|file| file.path()) else {
            return true;
        };
        if path.extension().is_none_or(|kind| kind != "json") {
            return false;
        }
        let noted = match std::fs::read(&path) {
            Err(error) if missing(&error) => return false,
            noted => noted.ok(),
        };
        match noted.and_then(|noted| serde_json::from_slice::<Kept>(&noted).ok()) {
            Some(kept) => {
                vendetta_protocol::conversation_identity(conversation)
                    == Some((&*kept.provider, &*kept.session))
                    && !crate::agents::history::process_exited(kept.pid, &kept.start)
            }
            // Of whom it is can't be told, only whether its agent still reads its pipe.
            None => native::is_read(&path.with_extension("in")),
        }
    })
}

/// Whether a message for the chat of `kept` was taken and not given to it yet.
fn waits_here(kept: &Kept) -> bool {
    let waiting = message_log::inbox::unsettled().unwrap_or_default();
    waiting.iter().any(|message| {
        message.state == vendetta_message_log::State::Waiting
            && (&message.harness, &message.session) == (&kept.provider, &kept.session)
    })
}

/// The program that keeps agents of `provider`, where one may run.
fn program(provider: &str, cwd: &str) -> Result<Command> {
    vendetta_base::settings::person::refuse_host("a launch")?;
    vendetta_base::settings::sandboxes::refuse_clone(cwd)?;
    ensure!(
        crate::agents::harness::capabilities(provider).headless,
        "{provider} agents can't run without a terminal"
    );
    let program = crate::agents::native::helper_program(provider)?;
    let mut program = vendetta_instance::command(program);
    program.current_dir(cwd);
    Ok(program)
}

/// The keeper of the agent of `provider` that `command` starts, not running yet.
fn keeper(provider: &str, cwd: &str, command: &[&str], has_instructions: bool) -> Result<Command> {
    let mut keep = program(provider, cwd)?;
    keep.arg("keep");
    if has_instructions {
        keep.arg("--instructions-stdin");
    }
    keep.arg("--").args(command);
    Ok(vendetta_instance::own_scope(keep, "keeper"))
}

/// Runs the keeper and reads its one line: the agent it started. One that ends of itself says why
/// on stderr, and has ended what it started.
fn started(mut keep: Command, instructions: Option<String>) -> Result<PaneProcess> {
    let mut keeper = keep
        .stdin(if instructions.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| NothingStarted(format!("The agent's keeper did not start: {error}")))?;
    if let (Some(text), Some(mut stdin)) = (instructions, keeper.stdin.take()) {
        // Written off-thread so a large workflow never blocks if the keeper exits early;
        // truncated at a character boundary to MAX_INSTRUCTIONS so the keeper never sees half a char.
        let mut end = text.len().min(MAX_INSTRUCTIONS);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let bytes = text.as_bytes()[..end].to_vec();
        vendetta_instance::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }
    let stdout = keeper.stdout.take().context("The keeper's output")?;
    let stderr = keeper.stderr.take().context("The keeper's errors")?;
    let (told, hears) = std::sync::mpsc::channel();
    vendetta_instance::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        if let Ok(process) = serde_json::from_str::<PaneProcess>(&line) {
            let _ = told.send(Ok(process));
            // Reaped when it ends, while this worker runs.
            let _ = keeper.wait();
            return;
        }
        let mut why = String::new();
        let _ = stderr.take(4096).read_to_string(&mut why);
        // One that was killed, or broke off, ended nothing.
        let itself = keeper.wait().is_ok_and(|status| status.code().is_some());
        let _ = told.send(Err(itself.then(|| {
            NothingStarted(why.trim().trim_start_matches("Error: ").to_owned())
        })));
    });
    let unknown =
        "The agent's keeper did not say whether it started; look for the agent before trying again";
    match hears.recv_timeout(vendetta_protocol::deadline("KEEPER_START", START)) {
        Ok(Ok(process)) => Ok(process),
        Ok(Err(Some(nothing))) => Err(nothing.into()),
        Ok(Err(None)) | Err(_) => bail!(unknown),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_is_told_what_ended_with_its_agent_unless_someone_stopped_it() {
        let state = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("keeper-lost");
        instance.set_var("XDG_STATE_HOME", state.path());
        let _entered = instance.enter();
        let kept = |pid, running, half, unread: &[&str]| Kept {
            provider: "claude".into(),
            pid,
            start: "1".into(),
            session: format!("chat-{pid}"),
            running,
            unread: unread.iter().map(|id| (*id).to_owned()).collect(),
            rows: Vec::new(),
            half,
            parts: Default::default(),
        };
        let boot = vendetta_protocol_rt::process::boot_id();
        let said = |kept: Kept| {
            tell_lost(&kept);
            let chat = format!("chat-{}", kept.pid);
            let notes = crate::agents::annotations::notes().notes.into_iter();
            let own = notes.filter(|note| note.conversation_key.ends_with(&chat));
            own.map(|note| note.text).collect::<Vec<_>>()
        };
        assert_eq!(
            said(kept(11, true, false, &[])),
            ["claude ended in the middle of its turn."]
        );
        assert_eq!(
            said(kept(12, true, true, &["one"])),
            ["claude ended while a message was being handed over."],
            "with no log, nothing waits"
        );
        assert!(said(kept(13, false, false, &[])).is_empty(), "at rest");
        for (pid, by) in [(14, EndedBy::Stopped), (15, EndedBy::Restarted)] {
            let key = vendetta_protocol::process_key(boot, "claude", pid, "1");
            stopping::set_ended(&key, Some(by));
            assert!(said(kept(pid, true, false, &["one"])).is_empty());
        }
        let key = vendetta_protocol::process_key(boot, "claude", 16, "1");
        stopping::set_closed("chat-16", &key);
        assert!(
            said(kept(16, true, false, &[])).is_empty(),
            "stopped by the worker before this one"
        );
        let key = vendetta_protocol::process_key(boot, "claude", 17, "1");
        stopping::set_rested(&key, true);
        assert!(
            said(kept(17, true, false, &[])).is_empty(),
            "stopped at rest, and at work only as it ended"
        );
        stopping::set_rested(&key, false);
        assert_eq!(
            said(kept(17, true, false, &[])),
            ["claude ended in the middle of its turn."],
            "it was not stopped after all"
        );
    }

    #[test]
    fn a_noted_agent_may_run_until_it_is_known_to_have_ended() {
        let folder = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("keeper-may-run");
        instance.set_var("XDG_STATE_HOME", folder.path().join("state"));
        instance.set_var("XDG_RUNTIME_DIR", folder.path().join("run"));
        let _entered = instance.enter();
        let keep = native::keep_directory();
        let chat = |session| vendetta_protocol::conversation_key("", "claude", 0, "", session);
        assert!(!may_run(&chat("one")), "nothing was ever kept");
        std::fs::create_dir_all(&keep).unwrap();
        let pid = std::process::id();
        let note = |start: &str| {
            let kept = Kept {
                provider: "claude".into(),
                pid,
                start: start.into(),
                session: "one".into(),
                running: false,
                unread: Vec::new(),
                rows: Vec::new(),
                half: false,
                parts: Default::default(),
            };
            std::fs::write(keep.join("a.json"), serde_json::to_vec(&kept).unwrap()).unwrap();
        };
        note(&vendetta_protocol_rt::process::process_start(pid));
        assert!(may_run(&chat("one")));
        assert!(!may_run(&chat("two")), "another chat's");
        note("");
        assert!(may_run(&chat("one")), "its start could not be read");
        note("1");
        assert!(!may_run(&chat("one")), "its pid is another's by now");

        // A note that can't be read counts while an agent reads the pipe beside it.
        std::fs::write(keep.join("a.json"), "{").unwrap();
        assert!(!may_run(&chat("one")));
        let input = keep.join("a.in");
        let name = std::ffi::CString::new(input.to_str().unwrap()).unwrap();
        // SAFETY: a path that ends in a zero.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(!may_run(&chat("one")), "nobody reads it");
        let both = std::fs::File::options().read(true).write(true).open(&input);
        assert!(may_run(&chat("one")));
        drop(both);

        std::fs::remove_dir_all(&keep).unwrap();
        std::fs::write(&keep, "").unwrap();
        assert!(may_run(&chat("one")), "what is kept can't be listed");
    }
}
