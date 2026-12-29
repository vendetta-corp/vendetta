//! Goes on with the chats that move to this computer (`agents::homes`): its copy is fetched, its
//! project's folder found or cloned, and its files put where its harness looks for them. Then the
//! coordinator hears that all is here, and the chat lives here.
//!
//! What sets it off is the coordinator's record alone, told on every link. Each step does nothing
//! a second time, so one cut off anywhere is done again from the start, and nothing waits for a
//! call to arrive. The first message is saved before the chat lives here, held until then: it goes
//! once, whatever ends in between.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_agents::agents::{folders, harness, harnesses, history, homes};
use vendetta_harness::wire::SessionPlaced;
use vendetta_message_log::{Standing, Whole};
use vendetta_people::people::admin::jobs;
use vendetta_projects::projects::placing::{Placed, place_launch};
use vendetta_protocol::{
    conversation_identity,
    prompt_lines::Own,
    rpc::{
        homes::{ChatHome, HomeAbout},
        people::JobState,
        projects::HOST,
    },
};
use vendetta_protocol_rt::Heartbeat;

/// When a move that could not go on is tried again, if the coordinator says nothing before.
const AGAIN: Duration = Duration::from_secs(30);
/// How long one answer of the coordinator's may take: a piece of a file is up to 512 KB.
const ANSWER: Duration = Duration::from_secs(60);

pub fn start() -> std::io::Result<()> {
    vendetta_instance::Builder::new()
        .name("moving chats".into())
        .spawn(|| {
            let heartbeat = Heartbeat::new("Moving chats", Duration::from_secs(180));
            let mut seen = 0;
            loop {
                heartbeat.beat();
                if let Err(error) = crate::control::methods::forget_moved() {
                    eprintln!("Moving chats: a first message stays: {error:#}");
                }
                for home in homes::coming() {
                    if let Err(error) = come(&home, &heartbeat) {
                        eprintln!("Moving chats: one does not go on for now");
                        // Where the coordinator can't be told, its link is what is missing.
                        let _ = ask(
                            "home_trouble",
                            json!({"conversation": home.conversation, "term": home.term,
                                "why": format!("{error:#}")}),
                        );
                    }
                }
                let rests = vendetta_protocol::timer("CHAT_MOVES_AGAIN", AGAIN);
                seen = homes::rest(seen, rests);
            }
        })?;
    Ok(())
}

fn ask(method: &str, params: Value) -> Result<Value> {
    vendetta_base::link::ask_coordinator(method, params, ANSWER)
}

/// Whether a chat of this harness can go on at another computer.
pub fn moves(provider: &str) -> bool {
    harness::capabilities(provider).transcript_cwd
}

fn come(home: &ChatHome, heartbeat: &Heartbeat) -> Result<()> {
    #[cfg(test)]
    stays_broken()?;
    let key = &home.conversation;
    let (provider, session) = conversation_identity(key).context("It names no conversation")?;
    ensure!(
        moves(provider),
        "unsupported: a {provider} chat can't go on on another computer yet"
    );
    harnesses::launchable(Some(provider))?;
    let of = json!({"conversation": key, "term": home.term});
    let about: HomeAbout = serde_json::from_value(ask("home_about", of.clone())?)?;
    let mut piece = |method: &str, params: Value| {
        heartbeat.beat();
        ask(method, params)
    };
    let (place, whole) = homes::fetch(&mut piece, key)?;
    heartbeat.beat();
    reached("fetched")?;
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
    };
    heartbeat.beat();
    let transcript = vendetta_agents::agents::harness_link::held(provider)?
        .get()
        .place_session(&placed)?;
    heartbeat.beat();
    reached("placed")?;
    // What was fetched goes once the chat lives here, which nobody may hold then.
    drop(place);
    history::note_moved(key, &title, (&project, &cwd), &transcript)?;
    reached("noted")?;
    let request = request(home);
    crate::control::methods::save_moved(key, &request, &first(&about, &cwd, &whole))?;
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
fn first(about: &HomeAbout, cwd: &str, whole: &Whole) -> String {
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
    format!(
        "{} it was on {from}, and goes on here, on {here} ({system}), in {cwd}.\n\
         Paths, processes and background work named above were on {from}: none of it is here, \
         though large outputs and the plan came along under this computer's folder of the same \
         name. Work that was not pushed stays on {from}, and what ran there may still be running. \
         Look at the folder and its branch before you change anything.{lacks}\n\
         Say in one line that you are here, and wait for what comes next.",
        Own::Moved.line(),
        from = about.from,
    )
}
