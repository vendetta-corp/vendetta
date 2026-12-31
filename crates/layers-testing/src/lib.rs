//! What the layer crates' and the binary's tests share: the harnesses a test
//! process serves itself in place of the owner's plugins ([`serve`]), and a
//! short temporary directory ([`tempdir`]), and what ends a test's tmux
//! servers however it ends ([`reaper::OnExit`]). Only
//! dev-dependencies name this crate, so no build the owner runs has them.

pub mod fixture;
pub mod reaper;

use std::collections::BTreeMap;
use std::sync::{Mutex, Once};
use vendetta_harness::{
    Plugin,
    wire::{Client, Clients, ClientsQuery, SharedTurn, Shown},
};
use vendetta_protocol::Declaration;

/// Writes a history journal as Vendetta does, renamed in: a listing of its folder is reused while
/// the folder's own times stay, so one written in place is not seen.
pub fn write_journal(path: &std::path::Path, text: &str) {
    let written = path.with_extension("new");
    std::fs::write(&written, text).unwrap();
    std::fs::rename(written, path).unwrap();
}

/// The harness the tests of what the worker does for a harness with a native
/// bridge reach: its declaration alone, and none built in declares one.
pub const BRIDGED: &str = "bridged";

/// The harness the tests of what the worker does for a harness whose
/// transcript header holds the directory a conversation resumes in reach:
/// the fixture's transcripts, declared `transcript_cwd`; it takes a name at launch.
pub const STRICT: &str = "strict";

/// The harness the tests of what the worker does for a harness that names a
/// conversation only once it records one (`idle_until_recorded`, as agy) reach.
pub const RECORDED: &str = "recorded";

/// The harness the tests of what the worker does for a harness whose agents'
/// status is the transcript each holds open (`transcript_status`, as Codex)
/// reach: a `watched-*.jsonl` opening with `{"id"}`, then `{"state"}` records.
pub const WATCHED: &str = "watched";

/// The harness the tests of what the worker does for a harness that keeps its
/// conversations in a store, whose transcripts Vendetta's plugin writes (`plugin_transcripts`, as
/// OpenCode), reach: the fixture's transcripts, and each title is `$FIXTURE_AGENT_DIR/titles/<id>`.
pub const STORED: &str = "stored";

/// The harness the tests of what the worker does for a harness that titles its
/// pane and keeps its conversations' titles in their transcripts (as Claude)
/// reach: the fixture's transcripts, each title asked for in [`TITLES_ASKED`].
pub const TITLED: &str = "titled";

/// The harness the tests of what the worker does for a harness that tells of
/// itself on its screen (`screen_prompts`, as agy) reach: numbered options are
/// a dialog, `panel NAME` is a view that only shows, `❯ ` its message box, `> text` is a taken prompt, and `working` a turn Esc ends.
pub const SCREENED: &str = "screened";

/// The harness the tests of what the worker does for a harness that reads what
/// has its terminal's keys (`terminal_holds`, as Codex) reach: `> ` is its
/// prompt and what is in it, numbered options are a question
/// whose cursor is at the `›` or on the first, `approve` is an
/// approval, and a title with `ASKS` asks for the owner.
pub const KEYED: &str = "keyed";

/// The harness the tests of a conversation that goes on at another computer reach: its transcripts
/// are `$FIXTURE_AGENT_DIR/carried/FOLDER/ID.jsonl`, and its messages are saved.
pub const CARRIED: &str = "carried";

/// The harness the tests of what the worker does for a harness whose record of a typed message
/// names none (`matches_messages`, as agy) reach.
pub const MATCHED: &str = "matched";

/// The conversations whose titles were read of [`TITLED`], in order.
pub static TITLES_ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The harness the tests of what the worker does for a harness whose agents
/// may be clients of one background server (`shared_server`, as Codex) reach:
/// [`WATCHED`]'s transcripts, and what [`SHOWN`] says each client shows. A
/// process given [`SERVES`] is the server; [`SHARED_SESSION`] is in a tool's
/// environment.
pub const SHARED: &str = "shared";
pub const SERVES: &str = "31";
pub const SHARED_SESSION: &str = "FIXTURE_SHARED_SESSION";

/// As [`SHARED`], with terminals that each record the conversation they show
/// (`recorded`, as OpenCode 2); [`SELF_ASKED`] counts how often it is asked.
pub const SELF_SHOWN: &str = "self-shown";
pub static SELF_ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// By pid, what each client of [`SHARED`]'s server shows, none where that is
/// not certain.
pub static SHOWN: Mutex<BTreeMap<u32, Option<Shown>>> = Mutex::new(BTreeMap::new());

/// The turns [`SHARED`]'s server was told to end, in order; one of
/// conversation [`ENDLESS`] never does.
pub static ENDED: Mutex<Vec<SharedTurn>> = Mutex::new(Vec::new());
pub const ENDLESS: &str = "endless";
/// Ending one of the conversations this starts the name of waits for another.
pub const TOGETHER: &str = "together";
static ENDING: (Mutex<usize>, std::sync::Condvar) = (Mutex::new(0), std::sync::Condvar::new());
/// The agents that may yet turn out to be [`SHARED`]'s server's clients.
pub static STARTING: Mutex<Vec<vendetta_harness::wire::Process>> = Mutex::new(Vec::new());
/// The [`SHARED`] clients whose title does not settle what they show: a screen
/// of `Sure` does.
pub static UNREAD: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Makes this a test process serving the fixture harnesses
/// (`vendetta_base::harnesses::serve_in_process`). Every test that reaches a
/// harness, tmux, or the plugins calls it first; later calls do nothing.
pub fn serve() {
    static SERVED: Once = Once::new();
    SERVED.call_once(|| {
        vendetta_base::harnesses::serve_in_process(vec![
            &fixture::Fixture,
            &Bridged,
            &Strict,
            &Recorded,
            &Watched,
            &Stored,
            &Titled,
            &Screened,
            &Keyed,
            &Matched,
            &Shared,
            &SelfShown,
            &Routed,
            &Carried,
        ])
    });
}

struct Bridged;

impl Plugin for Bridged {
    fn id(&self) -> &'static str {
        BRIDGED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": BRIDGED,
            "name": "Bridged",
            "icon": {"glyph": "B", "fallback": "Bridged", "color": "#123456"},
            "capabilities": [
                "mod_bridge",
                "native_interaction",
                "names_at_launch",
                "session_at_launch",
                "idle_bookkeeping",
                "titles_pane",
                "names_messages",
                "saves_messages",
                "restarts_unknown",
            ],
            "detect": {"names": ["bridged-agent"]},
        }))
        .unwrap()
    }
}

struct Strict;

impl Plugin for Strict {
    fn id(&self) -> &'static str {
        STRICT
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": STRICT,
            "name": "Strict",
            "icon": {"glyph": "S", "fallback": "Strict", "color": "#654321"},
            "capabilities": ["launch", "transcripts", "transcript_cwd", "moves", "names_at_launch"],
            "detect": {"names": ["strict-agent"]},
        }))
        .unwrap()
    }
    fn session_roots(&self, home: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
        fixture::Fixture.session_roots(home)
    }
    fn process_session_roots(&self, environment: &[String]) -> Option<Vec<std::path::PathBuf>> {
        environment.iter().find_map(|assignment| {
            let folder = assignment.strip_prefix("FIXTURE_AGENT_DIR=")?;
            Some(vec![std::path::Path::new(folder).join("sessions")])
        })
    }
    fn session_layout(&self, id: &str) -> Option<vendetta_harness::SessionLayout> {
        fixture::Fixture.session_layout(id)
    }
    fn session_header(
        &self,
        reader: &mut dyn std::io::BufRead,
        id: &str,
    ) -> Option<(String, String)> {
        fixture::Fixture.session_header(reader, id)
    }
    fn resume_arguments<'a>(
        &self,
        target: &vendetta_harness::ResumeTarget<'a>,
    ) -> anyhow::Result<Vec<&'a str>> {
        fixture::Fixture.resume_arguments(target)
    }
    fn name_arguments(&self, name: &str) -> Vec<String> {
        vec!["--name".into(), name.into()]
    }
}

struct Carried;

impl Plugin for Carried {
    fn id(&self) -> &'static str {
        CARRIED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": CARRIED,
            "name": "Carried",
            "icon": {"glyph": "C", "fallback": "Carried", "color": "#987654"},
            "capabilities": ["launch", "transcripts", "transcript_cwd", "moves", "saves_messages", "native_interaction"],
            "detect": {"names": ["carried-agent"]},
        }))
        .unwrap()
    }
    fn keeps_log(&self) -> bool {
        true
    }
    fn is_user_input(&self, value: &serde_json::Value) -> bool {
        fixture::Fixture.is_user_input(value)
    }
    fn reminder_content<'v>(&self, value: &'v serde_json::Value) -> Option<&'v serde_json::Value> {
        fixture::Fixture.reminder_content(value)
    }
    fn session_roots(&self, _: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
        let home = vendetta_instance::var_os("FIXTURE_AGENT_DIR");
        let home = home.map(std::path::PathBuf::from);
        home.map(|home| home.join("carried")).into_iter().collect()
    }
    fn session_layout(&self, id: &str) -> Option<vendetta_harness::SessionLayout> {
        Some(vendetta_harness::SessionLayout {
            suffix: format!("{id}.jsonl"),
            exact_name: true,
            max_depth: 2,
            skip_directory: None,
        })
    }
    fn session_header(
        &self,
        reader: &mut dyn std::io::BufRead,
        id: &str,
    ) -> Option<(String, String)> {
        fixture::Fixture.session_header(reader, id)
    }
    fn session_files(
        &self,
        transcript: &std::path::Path,
        id: &str,
    ) -> (std::path::PathBuf, Vec<std::path::PathBuf>) {
        let folder = transcript.parent().unwrap();
        (folder.parent().unwrap().into(), vec![folder.join(id)])
    }
    fn session_place(
        &self,
        root: &std::path::Path,
        name: &std::path::Path,
        id: &str,
    ) -> Option<std::path::PathBuf> {
        let its = name.file_stem().is_some_and(|stem| *stem == *id)
            || name.iter().nth(1).is_some_and(|folder| *folder == *id);
        its.then(|| root.join(name))
    }
    fn accepts_session_path(&self, path: &std::path::Path, id: &str) -> bool {
        path.file_name()
            .is_some_and(|name| *name == *format!("{id}.jsonl"))
    }
    /// A conversation with a `FORMAT words` file beside its transcript goes on from that.
    fn session_state(
        &self,
        transcript: &std::path::Path,
        id: &str,
    ) -> Option<vendetta_harness::SessionState> {
        let file = transcript.with_file_name(format!("{id}.db"));
        let format = std::fs::read_to_string(&file).ok()?;
        let folder = transcript.parent()?.file_name()?.to_str()?;
        Some(vendetta_harness::SessionState {
            state: vendetta_protocol::rpc::homes::ChatState {
                name: format!("{folder}/{id}.db"),
                format: format.split_whitespace().next()?.parse().ok()?,
                ..Default::default()
            },
            file: Some(file),
        })
    }
    fn takes_session(
        &self,
        _: &str,
        state: Option<&vendetta_protocol::rpc::homes::ChatState>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            state.is_none_or(|state| state.format < 2),
            "The harness there is newer"
        );
        Ok(())
    }
    fn project_folder(
        &self,
        transcript: &std::path::Path,
        project: &std::path::Path,
    ) -> Option<std::path::PathBuf> {
        let root = transcript.parent()?.parent()?;
        Some(root.join("memory").join(project.file_name()?))
    }
    fn resume_arguments<'a>(
        &self,
        target: &vendetta_harness::ResumeTarget<'a>,
    ) -> anyhow::Result<Vec<&'a str>> {
        fixture::Fixture.resume_arguments(target)
    }
}

struct Recorded;

impl Plugin for Recorded {
    fn id(&self) -> &'static str {
        RECORDED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": RECORDED,
            "name": "Recorded",
            "icon": {"glyph": "R", "fallback": "Recorded", "color": "#345678"},
            "capabilities": ["transcripts", "idle_until_recorded"],
            "detect": {"names": ["recorded-agent"]},
            "open_transcript_prefix": "presence/",
        }))
        .unwrap()
    }
    fn session_roots(&self, home: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
        fixture::Fixture.session_roots(home)
    }
    fn session_layout(&self, id: &str) -> Option<vendetta_harness::SessionLayout> {
        fixture::Fixture.session_layout(id)
    }
    fn session_header(
        &self,
        reader: &mut dyn std::io::BufRead,
        id: &str,
    ) -> Option<(String, String)> {
        fixture::Fixture.session_header(reader, id)
    }
    fn user_text(&self, value: &serde_json::Value) -> Option<String> {
        fixture::Fixture.user_text(value)
    }
    /// It writes its conversation's name, for as long as it is read.
    fn live(
        &self,
        read: &vendetta_harness::wire::LiveRead,
    ) -> Option<vendetta_harness::live::Answer> {
        let mut live = vendetta_harness::live::Live::new(read.wait_ms.to_string());
        live.write(1, &read.session_id, true);
        Some(live.read(read.after.as_deref()))
    }
}

struct Watched;

impl Plugin for Watched {
    fn id(&self) -> &'static str {
        WATCHED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": WATCHED,
            "name": "Watched",
            "icon": {"glyph": "W", "fallback": "Watched", "color": "#456789"},
            "capabilities": ["transcript_status"],
            "detect": {"names": ["watched-agent"]},
            "open_transcript_prefix": "watched-",
        }))
        .unwrap()
    }
    fn status_records(&self) -> Option<Box<dyn vendetta_harness::StatusRecords>> {
        Some(Box::new(WatchedRecords(None)))
    }
}

struct Titled;

impl Plugin for Titled {
    fn id(&self) -> &'static str {
        TITLED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": TITLED,
            "name": "Titled",
            "icon": {"glyph": "N", "fallback": "Titled", "color": "#6789ab"},
            "capabilities": ["transcripts", "conversation_titles", "titles_pane"],
            "detect": {"names": ["titled-agent"]},
        }))
        .unwrap()
    }
    fn session_roots(&self, home: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
        fixture::Fixture.session_roots(home)
    }
    fn session_layout(&self, id: &str) -> Option<vendetta_harness::SessionLayout> {
        fixture::Fixture.session_layout(id)
    }
    fn session_header(
        &self,
        reader: &mut dyn std::io::BufRead,
        id: &str,
    ) -> Option<(String, String)> {
        fixture::Fixture.session_header(reader, id)
    }
    fn conversation_title(&self, file: &mut std::fs::File, id: &str) -> Option<String> {
        TITLES_ASKED.lock().unwrap().push(id.to_owned());
        fixture::Fixture.conversation_title(file, id)
    }
}

struct Screened;

impl Plugin for Screened {
    fn id(&self) -> &'static str {
        SCREENED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": SCREENED,
            "name": "Screened",
            "icon": {"glyph": "C", "fallback": "Screened", "color": "#789abc"},
            "capabilities": ["screen_prompts"],
            "detect": {"names": ["screened-agent"]},
        }))
        .unwrap()
    }
    fn composer(&self, screen: &str) -> Option<bool> {
        Some(!screen.strip_prefix("❯ ")?.trim().is_empty())
    }
    fn blocker(&self, screen: &str) -> Option<vendetta_harness::native::Blocker> {
        if let Some(name) = screen.strip_prefix("panel ") {
            return Some(vendetta_harness::native::Blocker::Panel {
                name: name.trim().into(),
            });
        }
        let (question, options) = screen.split_once("1. ")?;
        Some(vendetta_harness::native::Blocker::Choice {
            question: Some(question.trim().into()),
            options: options
                .split("2. ")
                .map(|label| vendetta_harness::native::DialogOption {
                    label: label.trim().into(),
                    description: None,
                })
                .collect(),
            cursor: None,
            words: None,
        })
    }
    fn interrupt_step(&self, screen: &str) -> Option<vendetta_harness::native::InterruptStep> {
        use vendetta_harness::native::InterruptStep;
        Some(if screen.contains("working") {
            InterruptStep::Key {
                key: "escape".into(),
            }
        } else {
            InterruptStep::Done
        })
    }
    fn typed(&self, screen: &str, text: &str) -> Option<vendetta_harness::native::Typed> {
        use vendetta_harness::native::Typed;
        Some(if screen.contains(&format!("> {text}")) {
            Typed::Submitted
        } else {
            Typed::Absent
        })
    }
    fn standing(&self, screen: &str) -> Option<String> {
        Some(screen.strip_prefix("❯ ")?.trim().to_owned())
    }
}

struct Matched;

impl Plugin for Matched {
    fn id(&self) -> &'static str {
        MATCHED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": MATCHED,
            "name": "Matched",
            "icon": {"glyph": "M", "fallback": "Matched", "color": "#789abc"},
            "capabilities": ["matches_messages"],
            "detect": {"names": ["matched-agent"]},
        }))
        .unwrap()
    }
}

struct Keyed;

impl Plugin for Keyed {
    fn id(&self) -> &'static str {
        KEYED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": KEYED,
            "name": "Keyed",
            "icon": {"glyph": "K", "fallback": "Keyed", "color": "#789abc"},
            "capabilities": ["terminal_holds"],
            "detect": {"names": ["keyed-agent"]},
            "pane_title": {"steps": [], "asking": ["ASKS"]},
        }))
        .unwrap()
    }
    fn holds(
        &self,
        screen: &vendetta_harness::native::Drawn,
        text: &str,
    ) -> Option<vendetta_harness::native::Holds> {
        use vendetta_harness::native::{Blocker, Holds};
        let line = |row: &Vec<vendetta_harness::native::Run>| {
            let runs = row.iter().map(|run| run.text.as_str());
            runs.collect::<String>().trim_end().to_owned()
        };
        let lines: Vec<String> = screen.rows.iter().map(line).collect();
        let shown = lines.join("\n");
        Some(match shown.strip_prefix('>').map(str::trim) {
            Some("") => Holds::Empty,
            Some(own) if own == text => Holds::Text,
            Some(own) => Holds::Draft {
                command: own.starts_with('/'),
                starts: text.strip_prefix(own).map_or(0, |_| own.len()),
            },
            None if shown.starts_with("approve") => Holds::Approval,
            None if shown.starts_with("pages") => Holds::View(Blocker::Pager {
                text: shown,
                key: 'q',
            }),
            None => {
                let mut view = Screened.blocker(&shown.replace("\u{203a} ", ""))?;
                if let Blocker::Choice {
                    options, cursor, ..
                } = &mut view
                {
                    let listed = &lines[lines.len().saturating_sub(options.len())..];
                    let at = listed.iter().position(|line| line.starts_with('\u{203a}'));
                    *cursor = Some(at.unwrap_or(0));
                }
                Holds::View(view)
            }
        })
    }
}

struct Stored;

fn stored_titles() -> Option<std::path::PathBuf> {
    let home = vendetta_instance::var_os("FIXTURE_AGENT_DIR")?;
    Some(std::path::PathBuf::from(home).join("titles"))
}

impl Plugin for Stored {
    fn id(&self) -> &'static str {
        STORED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": STORED,
            "name": "Stored",
            "icon": {"glyph": "T", "fallback": "Stored", "color": "#56789a"},
            "capabilities": ["conversation_titles", "transcripts", "plugin_transcripts"],
            "detect": {"names": ["stored-agent"]},
        }))
        .unwrap()
    }
    fn session_roots(&self, home: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
        fixture::Fixture.session_roots(home)
    }
    fn session_layout(&self, id: &str) -> Option<vendetta_harness::SessionLayout> {
        fixture::Fixture.session_layout(id)
    }
    fn session_header(
        &self,
        reader: &mut dyn std::io::BufRead,
        id: &str,
    ) -> Option<(String, String)> {
        fixture::Fixture.session_header(reader, id)
    }
    fn stops_turn(&self, value: &serde_json::Value) -> bool {
        fixture::Fixture.stops_turn(value)
    }
    fn user_text(&self, value: &serde_json::Value) -> Option<String> {
        fixture::Fixture.user_text(value)
    }
    fn stored_title(&self, id: &str) -> Option<String> {
        std::fs::read_to_string(stored_titles()?.join(id)).ok()
    }
    fn title_files(&self) -> Vec<std::path::PathBuf> {
        stored_titles().into_iter().collect()
    }
}

struct Shared;

impl Plugin for Shared {
    fn id(&self) -> &'static str {
        SHARED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": SHARED,
            "name": "Shared",
            "icon": {"glyph": "S", "fallback": "Shared", "color": "#789abc"},
            "capabilities": ["transcript_status", "idle_until_recorded"],
            "detect": {
                "names": ["shared-agent"],
                "services": {"commands": [SERVES]},
                "shared_server": {"session_variable": SHARED_SESSION},
            },
            "open_transcript_prefix": "watched-",
        }))
        .unwrap()
    }
    fn status_records(&self) -> Option<Box<dyn vendetta_harness::StatusRecords>> {
        Some(Box::new(WatchedRecords(None)))
    }
    fn clients(&self, query: &ClientsQuery) -> anyhow::Result<Clients> {
        let shown = SHOWN.lock().unwrap();
        let clients = query.clients.iter().filter_map(|client| {
            let shows = shown.get(&client.process.pid)?.clone();
            let says = |screen: &vendetta_harness::native::Drawn| {
                screen.rows.iter().flatten().any(|run| run.text == "Sure")
            };
            let sure = !UNREAD.lock().unwrap().contains(&client.process.pid)
                || client.screen.as_ref().is_some_and(says);
            Some(Client {
                process: client.process.clone(),
                look: !sure && client.screen.is_none(),
                shows: shows.filter(|_| sure),
            })
        });
        Ok(Clients {
            clients: clients.collect(),
            starting: STARTING.lock().unwrap().clone(),
            silent: false,
            watch: None,
        })
    }
    fn end_turn(&self, turn: &SharedTurn) -> anyhow::Result<()> {
        anyhow::ensure!(turn.session_id != ENDLESS, "The turn did not end");
        if turn.session_id.starts_with(TOGETHER) {
            let (ending, another) = &ENDING;
            let mut ending = ending.lock().unwrap();
            *ending += 1;
            another.notify_all();
            let limit = std::time::Duration::from_secs(10);
            let (_ending, alone) = another
                .wait_timeout_while(ending, limit, |ending| *ending < 2)
                .unwrap();
            anyhow::ensure!(!alone.timed_out(), "No other was ended meanwhile");
        }
        ENDED.lock().unwrap().push(turn.clone());
        Ok(())
    }
}

struct SelfShown;

impl Plugin for SelfShown {
    fn id(&self) -> &'static str {
        SELF_SHOWN
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": SELF_SHOWN,
            "name": "Self shown",
            "icon": {"glyph": "O", "fallback": "Self shown", "color": "#789abc"},
            "capabilities": ["launch"],
            "detect": {
                "names": ["self-agent"],
                "services": {"commands": [SERVES]},
                "shared_server": {"session_variable": SHARED_SESSION, "recorded": true},
            },
            "status_source": "plugin",
        }))
        .unwrap()
    }
    fn clients(&self, _query: &ClientsQuery) -> anyhow::Result<Clients> {
        SELF_ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Clients::default())
    }
}

/// Uses Codex's and Google's logins; launches where a test's config gives it a command.
pub const ROUTED: &str = "routed";

struct Routed;

impl Plugin for Routed {
    fn id(&self) -> &'static str {
        ROUTED
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": ROUTED,
            "name": "Routed",
            "icon": {"glyph": "R", "fallback": "Routed", "color": "#89abcd"},
            "capabilities": ["launch", "sandboxes"],
            "detect": {"names": ["routed-agent"]},
            "logins": ["codex", "google"],
        }))
        .unwrap()
    }
    fn sign_in(&self, _: &vendetta_harness::wire::ModelsRequest) -> vendetta_harness::wire::SignIn {
        fixture::signed_in()
    }
}

/// What a [`WATCHED`] transcript says of its agent so far.
struct WatchedRecords(Option<vendetta_protocol::State>);

impl vendetta_harness::StatusRecords for WatchedRecords {
    fn header(&mut self, record: &serde_json::Value) -> Option<(String, bool)> {
        Some((record["id"].as_str()?.to_owned(), true))
    }
    fn observe(&mut self, record: &serde_json::Value) {
        if let Ok(state) = serde_json::from_value(record["state"].clone()) {
            self.0 = Some(state);
        }
    }
    fn status(&self) -> Option<vendetta_harness::Observed> {
        Some(vendetta_harness::Observed {
            state: self.0?,
            question_pending: false,
            question_call: None,
            detail: "Working".into(),
            updated_ms: 1,
            limit_resets_ms: None,
            turn: None,
        })
    }
}

/// A temporary directory with a short, canonical path, removed when dropped or
/// when this process ends, however it ends. On macOS the usual one lies behind
/// the `/var` symlink and is long for a socket's path.
pub fn tempdir() -> std::io::Result<tempfile::TempDir> {
    let made = if cfg!(target_os = "macos") {
        tempfile::Builder::new()
            .prefix("mx")
            .tempdir_in("/private/tmp")
    } else {
        tempfile::tempdir()
    }?;
    reaper::remove_at_end(made.path())?;
    Ok(made)
}
