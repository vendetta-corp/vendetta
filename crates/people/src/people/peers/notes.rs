//! Notes between people in a shared chat: a message that mentions a person is
//! for the people who see the chat, never the agent. The sharer's worker keeps
//! them, one private file per conversation (`person-notes/`, 0600), bounded,
//! never logged, and removes them with the chat. Nothing here reaches an agent:
//! no prompt, transcript, or sandbox sees them. Who reads or wrote a note is the
//! worker's own person, whichever of the owner's workers their app is on, or the
//! person a link's socket names, never what a caller says.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
};
use vendetta_protocol::rpc::people as wire;
use vendetta_protocol::sandbox_identity;

const DIRECTORY: &str = "person-notes";
/// The most notes a chat keeps; the oldest go first.
pub(crate) const MAX_NOTES: usize = if cfg!(test) { 20 } else { 200 };
/// The longest note, in characters.
pub const MAX_CHARS: usize = 4_000;
/// The most people one note mentions.
const MAX_MENTIONS: usize = 16;
const MAX_FILE: u64 = 4 * 1024 * 1024;

/// One note as kept: names only; display names are read when it is listed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    /// Milliseconds times 1000 plus a count: increasing in a chat.
    pub id: u64,
    pub at_ms: i64,
    /// The author's person name.
    pub from: String,
    pub text: String,
    /// The mentioned people's names, in order, without repeats.
    pub mentions: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    conversation_key: String,
    notes: Vec<Note>,
}

/// One person who sees a shared chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub display_name: String,
}

vendetta_instance::instance_local! {
    /// Writers in this worker take turns; only the worker writes notes.
    static WRITING: Mutex<()> = Mutex::new(());
}

fn directory() -> PathBuf {
    vendetta_protocol_rt::state_directory().join(DIRECTORY)
}

fn file(dir: &Path, conversation_key: &str) -> PathBuf {
    let digest = Sha256::digest(conversation_key.as_bytes());
    let name: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    dir.join(format!("{name}.json"))
}

fn read(dir: &Path, conversation_key: &str) -> Result<Vec<Note>> {
    let path = file(dir, conversation_key);
    let mut raw = Vec::new();
    match fs::File::open(&path) {
        Ok(file) => {
            file.take(MAX_FILE + 1).read_to_end(&mut raw)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    }
    ensure!(raw.len() as u64 <= MAX_FILE, "Invalid notes");
    let kept: Kept = serde_json::from_slice(&raw).context("Invalid notes")?;
    // Another conversation's file by a hash collision is none of this one's.
    if kept.conversation_key != conversation_key {
        return Ok(Vec::new());
    }
    Ok(kept.notes)
}

fn write(dir: &Path, conversation_key: &str, notes: &[Note]) -> Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let path = file(dir, conversation_key);
    if notes.is_empty() {
        return match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    }
    let text = serde_json::to_vec(&Kept {
        conversation_key: conversation_key.to_owned(),
        notes: notes.to_vec(),
    })?;
    let temporary = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)?;
        out.write_all(&text)?;
        out.sync_all()?;
    }
    fs::rename(&temporary, &path)?;
    Ok(())
}

/// A note's text as kept: trimmed, bounded, and without control characters
/// but line breaks and tabs.
fn clean_text(text: &str) -> Result<String> {
    let text = text.trim();
    ensure!(!text.is_empty(), "A note needs text");
    ensure!(
        text.chars().count() <= MAX_CHARS,
        "A note is at most {MAX_CHARS} characters"
    );
    Ok(text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect())
}

/// Adds a note by `from` to a chat that `members` see; gives the note back.
fn add_in(
    dir: &Path,
    conversation_key: &str,
    members: &[Member],
    from: &str,
    text: &str,
    mentions: &[String],
    now_ms: i64,
) -> Result<Note> {
    ensure!(
        members.iter().any(|member| member.name == from),
        "share_none: this is not shared with you, or no longer"
    );
    let text = clean_text(text)?;
    let mut named: Vec<String> = Vec::new();
    // Mentioning oneself does nothing.
    for name in mentions.iter().filter(|name| *name != from) {
        if !named.contains(name) {
            named.push(name.clone());
        }
    }
    ensure!(!named.is_empty(), "A note mentions at least one person");
    ensure!(
        named.len() <= MAX_MENTIONS,
        "A note mentions at most {MAX_MENTIONS} people"
    );
    for name in &named {
        ensure!(
            members.iter().any(|member| &member.name == name),
            "not_in_chat: {name} does not see this chat"
        );
    }
    let _writing = WRITING.lock().unwrap_or_else(|poison| poison.into_inner());
    let mut notes = read(dir, conversation_key).unwrap_or_default();
    let base = u64::try_from(now_ms).unwrap_or(0) * 1000;
    let id = notes.last().map_or(base, |last| (last.id + 1).max(base));
    let note = Note {
        id,
        at_ms: now_ms,
        from: from.to_owned(),
        text,
        mentions: named,
    };
    notes.push(note.clone());
    if notes.len() > MAX_NOTES {
        let extra = notes.len() - MAX_NOTES;
        notes.drain(..extra);
    }
    write(dir, conversation_key, &notes)?;
    Ok(note)
}

fn forget_in(dir: &Path, conversation_key: &str) -> Result<bool> {
    let _writing = WRITING.lock().unwrap_or_else(|poison| poison.into_inner());
    let path = file(dir, conversation_key);
    if read(dir, conversation_key).unwrap_or_default().is_empty() && !path.exists() {
        return Ok(false);
    }
    write(dir, conversation_key, &[])?;
    Ok(true)
}

/// The people who see one of this worker's own conversations: its person
/// and everyone its project is shared with. `None` when it is not shared.
pub fn members(conversation_key: &str) -> Option<Vec<Member>> {
    let peers = super::peers()?;
    sandbox_identity(conversation_key)?;
    let shares = super::shares::current();
    let given = shares.given(&[conversation_key]);
    if given.is_empty() {
        return None;
    }
    let directory = peers.directory();
    let mut members = vec![Member {
        name: directory.me.name.clone(),
        display_name: directory.me.display_name.clone(),
    }];
    for share in given {
        members.push(Member {
            display_name: directory
                .display_name(&share.person)
                .unwrap_or(&share.person)
                .to_owned(),
            name: share.person.clone(),
        });
    }
    Some(members)
}

/// The person `name` as `reader` is shown them: themselves as `me`, since a
/// worker that asks for them may know them by another name.
fn member(members: &[Member], name: &str, reader: &str) -> wire::NotePerson {
    let display = members
        .iter()
        .find(|member| member.name == name)
        .map_or(name, |member| member.display_name.as_str());
    wire::NotePerson {
        name: name.to_owned(),
        display_name: display.to_owned(),
        me: name == reader,
    }
}

fn shown(members: &[Member], note: &Note, reader: &str) -> wire::PersonNote {
    wire::PersonNote {
        id: note.id,
        at_ms: note.at_ms,
        from: member(members, &note.from, reader),
        text: note.text.clone(),
        mentions: note
            .mentions
            .iter()
            .map(|name| member(members, name, reader))
            .collect(),
    }
}

fn shared_members(conversation_key: &str) -> Result<Vec<Member>> {
    members(conversation_key).context("not_shared: only a shared chat has notes between people")
}

/// One call about a chat's notes, as asked.
pub(super) enum Ask {
    People(wire::ChatPeople),
    List(wire::PersonNotes),
    Add(wire::AddPersonNote),
}

impl Ask {
    pub(super) fn read(method: &str, args: &Value) -> Result<Self> {
        ensure!(args.is_object(), "{method} takes an object");
        Ok(match method {
            "chat_people" => Self::People(Deserialize::deserialize(args)?),
            "person_notes" => Self::List(Deserialize::deserialize(args)?),
            "add_person_note" => Self::Add(Deserialize::deserialize(args)?),
            _ => bail!("Not a call about notes between people: {method}"),
        })
    }

    pub(super) fn key(&self) -> &str {
        match self {
            Self::People(ask) => &ask.conversation_key,
            Self::List(ask) => &ask.conversation_key,
            Self::Add(ask) => &ask.conversation_key,
        }
    }

    /// Its answer for one of this worker's own chats, to `person`, whom the
    /// caller has checked: the worker's own, or a link's.
    pub(super) fn answer(&self, person: &str) -> Result<Value> {
        Ok(match self {
            Self::People(ask) => serde_json::to_value(people(&ask.conversation_key, person)?)?,
            Self::List(ask) => serde_json::to_value(list(&ask.conversation_key, person)?)?,
            Self::Add(ask) => serde_json::to_value(add(ask, person)?)?,
        })
    }
}

/// `chat_people`: who sees one of this worker's shared chats.
fn people(conversation_key: &str, reader: &str) -> Result<wire::ChatPeopleList> {
    let members = shared_members(conversation_key)?;
    Ok(wire::ChatPeopleList {
        people: members
            .iter()
            .map(|one| member(&members, &one.name, reader))
            .collect(),
    })
}

/// `person_notes`: a shared chat's notes, oldest first.
fn list(conversation_key: &str, reader: &str) -> Result<wire::NoteList> {
    let members = shared_members(conversation_key)?;
    let notes = read(&directory(), conversation_key)?;
    Ok(wire::NoteList {
        notes: notes
            .iter()
            .map(|note| shown(&members, note, reader))
            .collect(),
    })
}

/// `add_person_note`: a note by `from`.
fn add(note: &wire::AddPersonNote, from: &str) -> Result<wire::NoteAdded> {
    let conversation_key = note.conversation_key.as_str();
    let members = shared_members(conversation_key)?;
    let note = add_in(
        &directory(),
        conversation_key,
        &members,
        from,
        &note.text,
        &note.mentions,
        chrono::Utc::now().timestamp_millis(),
    )?;
    publish(conversation_key);
    Ok(wire::NoteAdded {
        note: shown(&members, &note, from),
    })
}

/// Removes a deleted chat's notes.
pub fn forget(conversation_key: &str) {
    if forget_in(&directory(), conversation_key).unwrap_or(false) {
        publish(conversation_key);
    }
}

fn publish(conversation_key: &str) {
    if let Some(peers) = super::peers() {
        (peers.context.publish)(&vendetta_protocol::Event::PersonNotes {
            conversation_key: conversation_key.to_owned(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members() -> Vec<Member> {
        ["georgi", "ana", "bob"]
            .iter()
            .map(|name| Member {
                name: (*name).into(),
                display_name: name.to_uppercase(),
            })
            .collect()
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    const KEY: &str = "sandbox:proj:claude:conversation:abc";

    #[test]
    fn a_call_about_notes_takes_an_object() {
        for method in ["chat_people", "person_notes"] {
            assert!(Ask::read(method, &serde_json::json!({"conversation_key": KEY})).is_ok());
            assert!(Ask::read(method, &serde_json::json!([KEY])).is_err());
        }
    }

    #[test]
    fn a_note_is_kept_privately_and_listed_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join(DIRECTORY);
        let first = add_in(
            &notes,
            KEY,
            &members(),
            "ana",
            " hi \u{7} @bob ",
            &names(&["bob", "bob"]),
            5,
        )
        .unwrap();
        assert_eq!(first.text, "hi  @bob");
        assert_eq!(first.mentions, names(&["bob"]));
        let second = add_in(
            &notes,
            KEY,
            &members(),
            "georgi",
            "ok",
            &names(&["ana", "bob"]),
            5,
        )
        .unwrap();
        assert!(second.id > first.id);
        assert_eq!(read(&notes, KEY).unwrap(), vec![first, second]);
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&notes), 0o700);
        assert_eq!(mode(&file(&notes, KEY)), 0o600);
        assert!(
            read(&notes, "sandbox:proj:claude:conversation:other")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn only_people_of_the_chat_write_or_are_mentioned() {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join(DIRECTORY);
        let refused = |from: &str, text: &str, mentions: &[&str]| {
            add_in(&notes, KEY, &members(), from, text, &names(mentions), 1)
                .unwrap_err()
                .to_string()
        };
        assert!(refused("eve", "hi", &["ana"]).starts_with("share_none"));
        assert!(refused("ana", "hi", &["eve"]).starts_with("not_in_chat"));
        assert_eq!(
            refused("ana", "hi", &[]),
            "A note mentions at least one person"
        );
        assert_eq!(
            refused("ana", "hi", &["ana"]),
            "A note mentions at least one person"
        );
        assert_eq!(refused("ana", "  ", &["bob"]), "A note needs text");
        assert!(refused("ana", &"x".repeat(MAX_CHARS + 1), &["bob"]).contains("at most"));
        assert!(read(&notes, KEY).unwrap().is_empty());
    }

    #[test]
    fn a_chat_keeps_its_newest_notes_and_forgets_them_with_the_chat() {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join(DIRECTORY);
        for n in 0..MAX_NOTES + 5 {
            add_in(
                &notes,
                KEY,
                &members(),
                "ana",
                &format!("{n}"),
                &names(&["bob"]),
                1,
            )
            .unwrap();
        }
        let kept = read(&notes, KEY).unwrap();
        assert_eq!(kept.len(), MAX_NOTES);
        assert_eq!(kept[0].text, "5");
        assert!(forget_in(&notes, KEY).unwrap());
        assert!(!file(&notes, KEY).exists());
        assert!(!forget_in(&notes, KEY).unwrap());
    }

    #[test]
    fn listed_notes_carry_display_names_and_say_who_reads_them() {
        let note = Note {
            id: 1,
            at_ms: 2,
            from: "ana".into(),
            text: "hi".into(),
            mentions: names(&["bob", "gone"]),
        };
        let value = serde_json::to_value(shown(&members(), &note, "bob")).unwrap();
        assert_eq!(
            value["from"],
            serde_json::json!({"name": "ana", "display_name": "ANA"})
        );
        assert_eq!(
            value["mentions"],
            serde_json::json!([
                {"name": "bob", "display_name": "BOB", "me": true},
                {"name": "gone", "display_name": "gone"}
            ])
        );
    }
}
