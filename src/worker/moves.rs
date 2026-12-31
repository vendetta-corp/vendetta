//! Goes on with the chats that move to this computer (`agents::homes`): its copy is fetched, its
//! project's folder found or cloned, and its files put where its harness looks for them. Then the
//! coordinator hears that all is here, and the chat lives here.
//!
//! What sets it off is the coordinator's record alone, told on every link. Each step does nothing
//! a second time, so one cut off anywhere is done again from the start, and nothing waits for a
//! call to arrive. The first message is saved before the chat lives here, held until then: it goes
//! once, whatever ends in between.
//!
//! Each chat goes on in a thread of its own, so none waits for another's clone. What waits here for a
//! chat that left is handed on, and what a move that was given up left here is removed.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vendetta_agents::agents::{folders, harness, harness_link, harnesses, history, homes};
use vendetta_harness::wire::SessionPlaced;
use vendetta_message_log::{Standing, Whole};
use vendetta_people::people::admin::jobs;
use vendetta_projects::projects::placing::{Placed, place_launch};
use vendetta_projects::projects::reconcile::Alerter;
use vendetta_protocol::{
    conversation_identity,
    prompt_lines::Own,
    rpc::{
        homes::{
            COPY_CANNOT, COPY_LACKS, COPY_UNCLEAR, ChatHome, ChatState, HomeAbout, HomeReady,
            HomeState, HomeWaiting, MoveStop,
        },
        people::JobState,
        projects::HOST,
    },
};
use vendetta_protocol_rt::Heartbeat;

/// When a move that could not go on is tried again, if the coordinator says nothing before.
const AGAIN: Duration = Duration::from_secs(30);
/// Short rests after a copy-not-ready refusal (`copy_lacks:`, `copy_unclear:` or `copy_cannot:`): first try again
/// soon, then a bit later, before falling back to [`AGAIN`].
const COPY_AGAIN_FIRST: Duration = Duration::from_secs(2);
const COPY_AGAIN_SECOND: Duration = Duration::from_secs(5);
/// How long one answer of the coordinator's may take: a piece of a file is up to 512 KB.
const ANSWER: Duration = Duration::from_secs(60);

/// After how many tries that failed the owner is told, with two rests between them at least, and
/// after how long of a chat that left and that nobody took: a computer that is off says nothing.
const TELL_AFTER: u32 = 3;
const TELL_LEFT_AFTER: Duration = Duration::from_secs(15 * 60);
/// The most of a reason an alert tells.
const WHY: usize = 120;

/// What keeps moves from going on, told to the owner once for each move: such a chat may run
/// nowhere, and in no list is it seen that it does not go on by itself.
struct Troubles {
    alert: Option<Alerter>,
    of: Mutex<HashMap<String, Trouble>>,
    /// When a move that waits for a whole copy is tried again.
    copies: Mutex<HashMap<String, CopyRetry>>,
}

struct Trouble {
    term: i64,
    since: Instant,
    tries: u32,
    told: bool,
}

impl Troubles {
    fn new(alert: Option<Alerter>) -> Arc<Self> {
        let (of, copies) = Default::default();
        Arc::new(Self { alert, of, copies })
    }

    /// Forgets the moves that are over.
    fn keep(&self, homes: &[&[ChatHome]]) {
        let goes_on = |key: &str| homes.concat().iter().any(|home| home.conversation == key);
        self.of.lock().unwrap().retain(|key, _| goes_on(key));
    }

    /// One more try of `home` failed. The coordinator keeps `why`; the owner is told when it is
    /// `for_good`, or fails again and again.
    fn failed(&self, home: &ChatHome, why: &str, for_good: bool) {
        let trouble = json!({"conversation": home.conversation, "term": home.term, "why": why});
        // Where the coordinator can't be told, its link is what is missing.
        if ask("home_trouble", trouble).is_ok() {
            // A word of any agent may have it tried again at once.
            let limit = vendetta_protocol::timer("CHAT_MOVES_AGAIN", AGAIN) * 2;
            self.tell(home, why, |trouble| {
                trouble.tries += 1;
                for_good || trouble.tries >= TELL_AFTER && trouble.since.elapsed() >= limit
            });
        }
    }

    /// A try of `home` went well: what failed before it is over.
    fn went(&self, home: &ChatHome) {
        let mut all = self.of.lock().unwrap();
        all.retain(|key, trouble| *key != home.conversation || trouble.told);
    }

    /// Tells the owner of a chat that left and that nobody took for long.
    fn left(&self, home: &ChatHome) {
        let limit = vendetta_protocol::timer("CHAT_MOVES_TELL_LEFT", TELL_LEFT_AFTER);
        let why = "The computer it goes to has not taken it yet";
        self.tell(home, why, |trouble| trouble.since.elapsed() >= limit);
    }

    fn tell(&self, home: &ChatHome, why: &str, is_time: impl FnOnce(&mut Trouble) -> bool) {
        let mut all = self.of.lock().unwrap();
        let new = || Trouble {
            term: home.term,
            since: Instant::now(),
            tries: 0,
            told: false,
        };
        let trouble = all.entry(home.conversation.clone()).or_insert_with(new);
        if trouble.term != home.term {
            *trouble = new();
        }
        if trouble.told || !is_time(trouble) {
            return;
        }
        trouble.told = true;
        drop(all);
        if let Some(alert) = &self.alert {
            alert("A chat's move is stuck", &stuck(home, why));
        }
    }
}

/// One line that names the chat, says what is wrong and where to look.
fn stuck(home: &ChatHome, why: &str) -> String {
    let key = &home.conversation;
    let named = crate::control::methods::last_run(key).map(|run| run.title);
    let line = |text: &str, most: usize| {
        let words = text.split(|c: char| c.is_whitespace() || c.is_control());
        let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
        let text = words.join(" ");
        match text.char_indices().nth(most) {
            Some((end, _)) => format!("{}…", &text[..end]),
            None => text,
        }
    };
    let name = line(&named.unwrap_or_default(), 40);
    let name = match name.is_empty() {
        true => "A chat".to_owned(),
        false => format!("“{name}”"),
    };
    format!(
        "{name} is stuck moving: {}. See: vendetta agent move {key}",
        line(why, WHY).trim_end_matches('.')
    )
}

#[derive(Clone, Copy)]
struct CopyRetry {
    term: i64,
    tries: u32,
    until: Instant,
    seen: u64,
}

pub fn start(
    tmux_socket: PathBuf,
    scans: Option<vendetta_agents::agents::handle::SharedScan>,
    alert: Option<Alerter>,
) -> std::io::Result<()> {
    vendetta_instance::Builder::new()
        .name("moving chats".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("Moving chats", Duration::from_secs(180));
            let mut seen = 0;
            let under_way: Arc<Mutex<BTreeSet<String>>> = Arc::default();
            let stalled: Arc<Mutex<HashMap<String, (i64, u64)>>> = Arc::default();
            let troubles = Troubles::new(alert);
            loop {
                heartbeat.beat();
                if let Err(error) = crate::control::methods::forget_moved() {
                    eprintln!("Moving chats: a first message stays: {error:#}");
                }
                if let Err(error) = crate::control::methods::hand_on(&|| heartbeat.beat()) {
                    eprintln!("Moving chats: a message for one that left waits here: {error:#}");
                }
                if let Err(error) = remove_left(&under_way.lock().unwrap()) {
                    eprintln!("Moving chats: files of one that did not come stay: {error:#}");
                }
                if let Err(error) = drop_marks() {
                    eprintln!("Moving chats: marks of one that left stay: {error:#}");
                }
                let (leaving, left, coming) = (homes::leaving(), homes::left(), homes::coming());
                troubles.keep(&[&leaving, &left, &coming]);
                for home in &left {
                    troubles.left(home);
                }
                let cur_seen = homes::seen();
                stalled
                    .lock()
                    .unwrap()
                    .retain(|key, _| leaving.iter().any(|h| h.conversation == *key));
                troubles
                    .copies
                    .lock()
                    .unwrap()
                    .retain(|key, _| leaving.iter().any(|h| h.conversation == *key));
                let mut earliest_retry: Option<Instant> = None;
                let now = Instant::now();
                for home in leaving {
                    if stalled.lock().unwrap().get(&home.conversation)
                        == Some(&(home.term, cur_seen))
                    {
                        continue;
                    }
                    if let Some(retry) = troubles.copies.lock().unwrap().get(&home.conversation)
                        && retry.term == home.term
                        && retry.seen == cur_seen
                        && now < retry.until
                    {
                        earliest_retry =
                            Some(earliest_retry.map_or(retry.until, |at| at.min(retry.until)));
                        continue;
                    }
                    leave(
                        home,
                        cur_seen,
                        &under_way,
                        &stalled,
                        &troubles,
                        &tmux_socket,
                        scans.clone(),
                    );
                }
                for home in coming {
                    let (socket, scans) = (&tmux_socket, scans.clone());
                    go_on(home, cur_seen, &under_way, &troubles, socket, scans);
                }
                let rests = vendetta_protocol::timer("CHAT_MOVES_AGAIN", AGAIN);
                let rests = earliest_retry
                    .map(|at| at.saturating_duration_since(Instant::now()).min(rests))
                    .unwrap_or(rests);
                seen = homes::rest(seen, rests);
            }
        })?;
    Ok(())
}

/// What its owner set for a chat that another computer has now holds there: an old mark would keep
/// what is left here from being deleted with it.
fn drop_marks() -> Result<()> {
    use vendetta_agents::agents::kept::{self, EPHEMERAL, KEPT};
    let left =
        |key: &str| homes::elsewhere(key).is_some_and(|home| home.state == HomeState::Settled);
    for store in [&KEPT, &EPHEMERAL] {
        if store.current().iter().any(|key| left(key)) {
            store.update(|kept| Ok(kept::forget(kept, left)))?;
        }
    }
    // Its group's keeper has it join again there, and here once it is back.
    vendetta_agents::agents::group_members::forget(|member| left(&member.conversation))
}

/// Whether a `home_ready` refusal cannot resolve on its own without the owner acting (giving up
/// or passing `--knowing`): don't re-ask every 30s until the coordinator sends a new update.
/// Those about the copy ([`copy_not_ready`]) are deliberately excluded: a slow upload or late look may
/// finish seconds later.
fn permanent_refusal(message: &str) -> bool {
    message.contains("owner_only:") || message.contains("declared:")
}

/// Whether a `home_ready` refusal may resolve on its own once an upload or the home's look ends.
fn copy_not_ready(message: &str) -> bool {
    [COPY_LACKS, COPY_UNCLEAR, COPY_CANNOT]
        .iter()
        .any(|copy| message.contains(&format!("{copy}:")))
}

fn copy_retry_delay(tries: u32) -> Duration {
    let usual = vendetta_protocol::timer("CHAT_MOVES_AGAIN", AGAIN);
    let short = match tries {
        1 => vendetta_protocol::timer("CHAT_MOVES_COPY_AGAIN", COPY_AGAIN_FIRST),
        2 => vendetta_protocol::timer("CHAT_MOVES_COPY_AGAIN_2", COPY_AGAIN_SECOND),
        _ => return usual,
    };
    short.min(usual)
}

/// How many consecutive [`copy_not_ready`] retries before reporting `home_trouble`.
const COPY_TROUBLE_AFTER: u32 = 3;

/// Checks one chat waiting to leave this computer: once its turn and background work end (or
/// immediately when idle or `home.now`), stops it and tells the coordinator (`home_ready`).
fn leave(
    home: ChatHome,
    start_seen: u64,
    under_way: &Arc<Mutex<BTreeSet<String>>>,
    stalled: &Arc<Mutex<HashMap<String, (i64, u64)>>>,
    troubles: &Arc<Troubles>,
    tmux_socket: &Path,
    scans: Option<vendetta_agents::agents::handle::SharedScan>,
) {
    let key = home.conversation.clone();
    if !under_way.lock().unwrap().insert(key.clone()) {
        return;
    }
    let done = Done(key, start_seen, under_way.clone());
    let stalled = stalled.clone();
    let troubles = troubles.clone();
    let tmux_socket = tmux_socket.to_path_buf();
    let spawned = vendetta_instance::Builder::new()
        .name("leaving chat".into())
        .spawn(move || {
            let done = done;
            let heartbeat = Heartbeat::new("Leaving a chat", Duration::from_secs(180));
            match try_leave(&home, &heartbeat, &tmux_socket, scans) {
                Ok(()) => {
                    troubles.went(&home);
                    troubles.copies.lock().unwrap().remove(&home.conversation);
                }
                Err(error) => {
                    let why = format!("{error:#}");
                    eprintln!("Moving chats: waiting chat does not advance for now");
                    if copy_not_ready(&why) {
                        let count = {
                            let mut map = troubles.copies.lock().unwrap();
                            let entry = map.entry(home.conversation.clone()).or_insert(CopyRetry {
                                term: home.term,
                                tries: 0,
                                until: Instant::now(),
                                seen: start_seen,
                            });
                            if entry.term != home.term {
                                entry.term = home.term;
                                entry.tries = 0;
                            }
                            entry.tries = entry.tries.saturating_add(1);
                            entry.until = Instant::now() + copy_retry_delay(entry.tries);
                            entry.seen = start_seen;
                            entry.tries
                        };
                        if count >= COPY_TROUBLE_AFTER {
                            // An upload may go on well all this time.
                            troubles.failed(&home, &why, false);
                        }
                        drop(done);
                        homes::wake();
                        return;
                    }
                    troubles.copies.lock().unwrap().remove(&home.conversation);
                    let for_good = permanent_refusal(&why);
                    if for_good {
                        stalled
                            .lock()
                            .unwrap()
                            .insert(home.conversation.clone(), (home.term, start_seen));
                    }
                    troubles.failed(&home, &why, for_good);
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("Moving chats: waiting chat does not advance for now: {error}");
    }
}

/// This worker's own agents, no other's.
fn control(
    tmux_socket: &Path,
    scans: Option<vendetta_agents::agents::handle::SharedScan>,
) -> Result<crate::control::methods::Control> {
    let terminals = vendetta_agents::terminals::terminal::open(Some(tmux_socket.to_path_buf()))?;
    Ok(crate::control::methods::Control::opened(
        terminals,
        vendetta_agents::agents::handle::Open {
            local_only: true,
            without_peers: true,
            scans,
            ..Default::default()
        },
    ))
}

fn try_leave(
    home: &ChatHome,
    heartbeat: &Heartbeat,
    tmux_socket: &Path,
    scans: Option<vendetta_agents::agents::handle::SharedScan>,
) -> Result<()> {
    heartbeat.beat();
    let mut control = control(tmux_socket, scans)?;
    let stop = if home.now {
        MoveStop::Now
    } else {
        MoveStop::WhenDone
    };
    let stood = crate::control::methods::chat_stands_local(
        &mut control,
        &home.conversation,
        Some(stop),
        home.for_manager,
    )?;
    heartbeat.beat();
    if stood.runs {
        if home.now {
            let _ = ask(
                "home_waiting",
                serde_json::to_value(HomeWaiting {
                    conversation: home.conversation.clone(),
                    term: home.term,
                    waiting: None,
                })?,
            );
            bail!("chat_runs: Its agent did not exit after Stop; force stop it, then try again");
        }
        let _ = ask(
            "home_waiting",
            serde_json::to_value(HomeWaiting {
                conversation: home.conversation.clone(),
                term: home.term,
                waiting: stood
                    .waiting
                    .or(Some(vendetta_protocol::rpc::homes::MoveWaiting::Turn)),
            })?,
        );
        return Ok(());
    }
    ask(
        "home_ready",
        serde_json::to_value(HomeReady {
            conversation: home.conversation.clone(),
            term: home.term,
            stood,
        })?,
    )?;
    Ok(())
}

/// Goes on with one move, unless that is under way.
fn go_on(
    mut home: ChatHome,
    start_seen: u64,
    under_way: &Arc<Mutex<BTreeSet<String>>>,
    troubles: &Arc<Troubles>,
    tmux_socket: &Path,
    scans: Option<vendetta_agents::agents::handle::SharedScan>,
) {
    let key = home.conversation.clone();
    if !under_way.lock().unwrap().insert(key.clone()) {
        return;
    }
    let done = Done(key, start_seen, under_way.clone());
    let (troubles, tmux_socket) = (troubles.clone(), tmux_socket.to_path_buf());
    let spawned = vendetta_instance::Builder::new()
        .name("moving chat".into())
        .spawn(move || {
            let _done = done;
            let heartbeat = Heartbeat::new("Moving a chat", Duration::from_secs(180));
            while let Err(error) = come(&home, &heartbeat, &tmux_socket, scans.clone()) {
                let newer = homes::coming().into_iter();
                let mut newer = newer.filter(|one| one.conversation == home.conversation);
                // Given up and begun again meanwhile.
                if let Some(newer) = newer.find(|one| one.term > home.term) {
                    home = newer;
                    continue;
                }
                eprintln!("Moving chats: one does not go on for now");
                troubles.failed(&home, &format!("{error:#}"), false);
                break;
            }
        });
    if let Err(error) = spawned {
        eprintln!("Moving chats: one does not go on for now: {error}");
    }
}

/// Its move is under way no more once this goes. If a newer word arrived while it ran, wakes the
/// loop immediately so upgrades like `--now` never wait 30 s.
struct Done(String, u64, Arc<Mutex<BTreeSet<String>>>);

impl Drop for Done {
    fn drop(&mut self) {
        let under_way = self.2.lock();
        under_way
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&self.0);
        if homes::seen() != self.1 {
            homes::wake();
        }
    }
}

/// The notes of chats whose files were put here by a move, where there were none before.
fn notes() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("moves-placed")
}

fn note_of(key: &str) -> PathBuf {
    notes().join(vendetta_message_log::hash(key.as_bytes()))
}

pub(crate) fn note_placed(key: &str) -> Result<()> {
    vendetta_protocol_rt::private_state_directory(&notes())?;
    vendetta_protocol_rt::write_private(&note_of(key), key.as_bytes())
}

/// Removes what a move put here of a chat that lives elsewhere after all, and never ran here.
pub(crate) fn remove_left(under_way: &BTreeSet<String>) -> Result<()> {
    #[cfg(test)]
    stays_broken()?;
    let coming = homes::coming();
    for note in std::fs::read_dir(notes()).into_iter().flatten() {
        let note = note?.path();
        let key = std::fs::read_to_string(&note)?;
        if under_way.contains(&key) || coming.iter().any(|home| home.conversation == key) {
            continue;
        }
        let (provider, session) =
            conversation_identity(&key).context("A note names no conversation")?;
        let elsewhere = homes::elsewhere(&key);
        // While it waits or moves on from here, this is still where all of it is.
        if (elsewhere.as_ref()).is_some_and(|home| home.state != HomeState::Settled) {
            continue;
        }
        if elsewhere.is_some() && history::forget_moved(&key)? {
            if let Some(found) = harness::sessions::locate(provider, session, None)? {
                remove_files(provider, session, &found.path)?;
            }
            folders::forget(&[key]);
        }
        std::fs::remove_file(note)?;
    }
    Ok(())
}

/// Removes a conversation's own files: each folder that has its id for a name, and each file that has;
/// and the file its harness goes on from, with what SQLite keeps beside one.
/// Its transcript goes last, by which one that was cut off is found again.
fn remove_files(provider: &str, session: &str, transcript: &Path) -> Result<()> {
    let of = vendetta_harness::wire::SessionRef {
        session_id: session.to_owned(),
        hint: Some(transcript.to_owned()),
    };
    let named = harness_link::held(provider)?.get().session_files(&of)?;
    let named = named.unwrap_or_default();
    let state = named.state_path.into_iter().flat_map(|file| {
        ["", "-wal", "-shm", "-journal"].map(|end| {
            let mut name = file.clone().into_os_string();
            name.push(end);
            PathBuf::from(name)
        })
    });
    let files = named.files.into_iter();
    let its = |path: &Path| {
        let mut folders = path.ancestors().skip(1);
        let folder = folders.find(|folder| folder.file_name().is_some_and(|name| name == session));
        folder.map(Path::to_owned).or_else(|| {
            let its = path.file_stem().is_some_and(|stem| stem == session);
            its.then(|| path.to_owned())
        })
    };
    let all: BTreeSet<PathBuf> = files
        .filter_map(|file| its(&file.path))
        .chain(state)
        .collect();
    let (last, first): (Vec<_>, Vec<_>) = (all.into_iter())
        .chain([transcript.to_owned()])
        .partition(|path| transcript.starts_with(path));
    for path in first.into_iter().chain(last) {
        let removed = match path.is_dir() {
            true => std::fs::remove_dir_all(&path),
            false => std::fs::remove_file(&path),
        };
        match removed {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

fn ask(method: &str, params: Value) -> Result<Value> {
    vendetta_base::link::ask_coordinator(method, params, ANSWER)
}

/// Refuses a move that the coordinator is too old for.
pub(crate) fn ensure_coordinator_moves() -> Result<()> {
    use vendetta_protocol::rpc::coordinator::MOVES_PROTOCOL;
    ensure!(
        vendetta_base::link::link().is_none_or(|link| link.protocol() >= MOVES_PROTOCOL),
        "coordinator_unreachable: Update Vendetta on the coordinator's computer first: no chat moves \
         through one this old"
    );
    Ok(())
}

/// Whether a chat of this harness can go on at another computer.
pub fn moves(provider: &str) -> bool {
    harness::capabilities(provider).moves
}

fn come(
    home: &ChatHome,
    heartbeat: &Heartbeat,
    tmux_socket: &Path,
    scans: Option<vendetta_agents::agents::handle::SharedScan>,
) -> Result<()> {
    #[cfg(test)]
    stays_broken()?;
    let key = &home.conversation;
    let (provider, session) = conversation_identity(key).context("It names no conversation")?;
    ensure!(
        moves(provider),
        "unsupported: a {provider} chat can't go on on another computer yet"
    );
    harnesses::launchable(Some(provider))?;
    ensure_coordinator_moves()?;
    let of = json!({"conversation": key, "term": home.term});
    let about: HomeAbout = serde_json::from_value(ask("home_about", of.clone())?)?;
    let mut piece = |method: &str, params: Value| {
        heartbeat.beat();
        ask(method, params)
    };
    let (place, whole) = homes::fetch(&mut piece, key)?;
    heartbeat.beat();
    reached("fetched")?;
    let state: Option<ChatState> = whole
        .state
        .clone()
        .map(serde_json::from_value)
        .transpose()?;
    if let Some(state) = &state {
        let mut files = whole.files.iter();
        ensure!(
            files.any(|file| file.name == state.name && file.modified.is_some()),
            "{COPY_CANNOT}: The copy of this chat lacks what it goes on from"
        );
    }
    let title = about.title.clone().unwrap_or_default();
    let (project, cwd) = folder(provider, session, &about, heartbeat)?;
    // Before its file, which names the other computer's.
    folders::save(provider, session, &cwd)?;
    reached("folder")?;
    let placed = SessionPlaced {
        session_id: session.to_owned(),
        own: place
            .path()
            .join(vendetta_agents::agents::message_log::fetch::OWN),
        shared: Some(
            place
                .path()
                .join(vendetta_agents::agents::message_log::fetch::SHARED),
        )
        .filter(|shared| shared.is_dir()),
        project: vendetta_agents::agents::message_log::files::project_of(Path::new(&cwd))
            .unwrap_or_else(|| PathBuf::from(&cwd)),
        state,
    };
    heartbeat.beat();
    crate::control::methods::end_outdated(&mut control(tmux_socket, scans)?, key)?;
    heartbeat.beat();
    if history::recorded(key).is_empty()
        && harness::sessions::locate(provider, session, None)?.is_none()
    {
        note_placed(key)?;
    }
    let transcript = vendetta_agents::agents::harness_link::held(provider)?
        .get()
        .place_session(&placed)?;
    heartbeat.beat();
    reached("placed")?;
    // What was fetched goes once the chat lives here, which nobody may hold then.
    drop(place);
    history::note_moved(key, &title, (&project, &cwd), &transcript)?;
    vendetta_agents::agents::message_log::arrived(provider, session);
    reached("noted")?;
    let options = as_there(key, &about)?;
    let request = request(home);
    let first = first(&about, &cwd, &whole, options);
    crate::control::methods::save_moved(key, &request, &first)?;
    reached("said")?;
    ask("home_settle", of)?;
    Ok(())
}

#[cfg(test)]
vendetta_instance::instance_local! {
    /// After which step a test has the worker stop, as if it were killed there; those it reached.
    pub(crate) static BREAKS: std::sync::Mutex<(Option<&'static str>, Vec<&'static str>)> =
        std::sync::Mutex::new((None, Vec::new()));
}

/// One a test broke off does nothing more, and holds no lock, until the test has it go on.
#[cfg(test)]
fn stays_broken() -> Result<()> {
    let breaks = BREAKS.lock().unwrap();
    let step = breaks.0.filter(|step| breaks.1.contains(step));
    ensure!(
        step.is_none(),
        "It broke off after: {}",
        step.unwrap_or_default()
    );
    Ok(())
}

/// The move did `step`, and may break off here.
#[cfg_attr(not(test), expect(clippy::unnecessary_wraps, unused_variables))]
fn reached(step: &'static str) -> Result<()> {
    #[cfg(test)]
    {
        let mut breaks = BREAKS.lock().unwrap();
        breaks.1.push(step);
        ensure!(breaks.0 != Some(step), "It breaks off after: {step}");
    }
    Ok(())
}

/// Has the chat keep what its owner set for it where it was, and its model and effort. What of its
/// options stayed there, as its agent is told.
fn as_there(key: &str, about: &HomeAbout) -> Result<&'static str> {
    use vendetta_agents::agents::{kept, launch, names};
    if let Some(marks) = &about.marks {
        if let Some(name) = &marks.name {
            names::set(key, name)?;
        }
        let keys = [key.to_owned()];
        kept::update(|kept| kept::set(kept, &keys, marks.kept))?;
        kept::EPHEMERAL.update(|kept| kept::set(kept, &keys, marks.ephemeral))?;
    }
    let Some(options) = &about.launch else {
        return Ok(
            "Which model and options it was started with there could not be asked: it has this \
             computer's, unless it ran here before.",
        );
    };
    let run = crate::control::methods::last_run(key).context("The chat is not listed here")?;
    launch::came_with(&run, options, |provider, taken| {
        vendetta_projects::rules::check(HOST, provider, taken).is_ok()
    })?;
    Ok(match options.others {
        true => {
            "It keeps its model and effort. The other options it was started with there stayed."
        }
        false => "",
    })
}

/// The first message's id: one for each move of a conversation.
fn request(home: &ChatHome) -> String {
    let conversation = vendetta_message_log::hash(home.conversation.as_bytes());
    format!("moved-{}-{}", home.term, &conversation[..32])
}

/// The project label and folder the chat goes on in: the one it has here already, else its
/// project's checkout, cloned where there is none, else a new one in Chats.
fn folder(
    provider: &str,
    session: &str,
    about: &HomeAbout,
    heartbeat: &Heartbeat,
) -> Result<(String, String)> {
    let known = match folders::saved(provider, session)? {
        Some(known) => Some(known),
        None => harness::sessions::locate(provider, session, None)?.map(|found| found.cwd),
    };
    if let Some(cwd) = known.filter(|cwd| Path::new(cwd).is_dir()) {
        return vendetta_agents::agents::chats::place("", &cwd, None);
    }
    let Some(id) = &about.project else {
        return vendetta_agents::agents::chats::place("", "", about.title.as_deref());
    };
    // Twice: a clone is asked for first, and is a checkout then.
    for _ in 0..2 {
        match place_launch(json!({"project_id": id, "place": HOST}))? {
            Placed::Launch { args, .. } => {
                let text = |name: &str| args[name].as_str().unwrap_or_default().to_owned();
                return Ok((text("project"), text("cwd")));
            }
            Placed::Answer(answer) => cloned(&answer, heartbeat)?,
        }
    }
    bail!("The project was cloned, and is not listed here")
}

/// Waits for the clone that `answer` names.
fn cloned(answer: &Value, heartbeat: &Heartbeat) -> Result<()> {
    let id = answer["job"]["id"]
        .as_str()
        .context("The project is not on this computer")?;
    loop {
        heartbeat.beat();
        let job = jobs::list().into_iter().find(|job| job.id == id);
        let job = job.context("The clone of its project was cut off")?;
        match job.state {
            JobState::Running => std::thread::sleep(Duration::from_millis(200)),
            JobState::Done => return Ok(()),
            JobState::Failed => bail!(
                "Its project could not be cloned: {}",
                job.error.unwrap_or_default()
            ),
        }
    }
}

/// What the agent is told first. It has all that was said, which speaks of another computer.
fn first(about: &HomeAbout, cwd: &str, whole: &Whole, options: &str) -> String {
    let system = match std::env::consts::OS {
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    };
    let here = vendetta_projects::projects::registry::me();
    let lacks = match whole.standing() {
        Standing::Whole => String::new(),
        Standing::Lacks {
            files, messages, ..
        } => format!(
            "\nThe copy it goes on from lacks {messages} of its last messages and {files} files: \
             ask when something seems to be missing."
        ),
        Standing::Unclear => {
            "\nWhether the copy it goes on from has the last messages can't be told: ask when \
             something seems to be missing."
                .to_owned()
        }
    };
    let options = match options {
        "" => String::new(),
        options => format!("\n{options}"),
    };
    format!(
        "{} it was on {from}, and goes on here, on {here} ({system}), in {cwd}.\n\
         Paths, processes and background work named above were on {from}: none of it is here, \
         though large outputs and the plan came along under this computer's folder of the same \
         name. Work that was not pushed stays on {from}, and what ran there may still be running. \
         Look at the folder and its branch before you change anything.{options}{lacks}\n\
         Say in one line that you are here, and wait for what comes next.",
        Own::Moved.line(),
        from = about.from,
    )
}
