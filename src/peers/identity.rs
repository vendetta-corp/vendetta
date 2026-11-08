//! Who this worker's person is, and whom it knows: the admin from its
//! registry, an instance from its stamp and the directory the admin's link
//! sends. A peer is always named by its uid, never by what it says, except
//! under the test seam, where every worker runs as the same user.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The hidden variable that stands in for distinct uids in tests: a JSON
/// [`TestSeam`]. Read only when set; the worker says so at start.
pub const TEST_ENV: &str = "MUXSCOPE_PEER_TEST";

/// One person on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    pub display_name: String,
    pub uid: u32,
    pub admin: bool,
    /// The abstract socket name its worker listens on.
    pub socket: String,
}

/// This worker's person and everyone else it knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directory {
    pub me: Person,
    pub people: Vec<Person>,
    /// Peers identify themselves by name (the test seam): same-uid processes
    /// are never a boundary, so this only stands in for distinct users.
    pub claimed: bool,
}

impl Directory {
    pub fn by_uid(&self, uid: u32) -> Option<&Person> {
        self.people.iter().find(|person| person.uid == uid)
    }

    pub fn by_name(&self, name: &str) -> Option<&Person> {
        self.people.iter().find(|person| person.name == name)
    }

    /// The display name of `name`, this person included.
    pub fn display_name(&self, name: &str) -> Option<&str> {
        std::iter::once(&self.me)
            .chain(&self.people)
            .find(|person| person.name == name)
            .map(|person| person.display_name.as_str())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TestSeam {
    me: String,
    people: Vec<TestPerson>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TestPerson {
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    admin: bool,
    socket: String,
}

pub fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// The login name of `uid`, from the password database.
pub fn user_name(uid: u32) -> Option<String> {
    let mut buffer = vec![0u8; 16 * 1024];
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: getpwuid_r writes into our own entry and buffer, of the given
    // length, and sets `found` to the entry or null.
    let result = unsafe {
        libc::getpwuid_r(
            uid,
            &mut entry,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        )
    };
    if result != 0 || found.is_null() || entry.pw_name.is_null() {
        return None;
    }
    // SAFETY: pw_name points into our buffer, NUL-terminated.
    let name = unsafe { std::ffi::CStr::from_ptr(entry.pw_name) };
    name.to_str().ok().map(str::to_owned)
}

/// This user's login name, or `uid<N>` when the database has none.
pub fn own_name() -> String {
    let uid = current_uid();
    user_name(uid).unwrap_or_else(|| format!("uid{uid}"))
}

pub fn socket_name(uid: u32) -> String {
    format!("muxscope-peer-{uid}")
}

/// The stamp an instance's `setup` writes, in this user's home.
fn stamp(home: &Path) -> Result<Option<crate::instances::setup::Stamp>> {
    let path = home.join(crate::instances::setup::STAMP);
    if !path.exists() {
        return Ok(None);
    }
    crate::instances::setup::Stamp::read(home).map(Some)
}

/// Where an instance keeps the directory its admin last sent.
pub fn people_path(state: &Path) -> PathBuf {
    state.join("people.json")
}

/// This worker's directory, from the test seam, else the stamp and the
/// admin's last directory, else the registry.
pub fn directory(state: &Path, display_name: Option<&str>) -> Result<Directory> {
    if let Some(seam) = std::env::var_os(TEST_ENV) {
        return seam_directory(seam.to_str().context("MUXSCOPE_PEER_TEST is not UTF-8")?);
    }
    let uid = current_uid();
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    match stamp(&home)? {
        Some(stamp) => {
            let name = stamp.name.clone().unwrap_or_else(own_name);
            let mut people = Vec::new();
            if let Some(admin) = &stamp.admin {
                people.push(Person {
                    name: admin.name.clone(),
                    display_name: admin.name.clone(),
                    uid: admin.uid,
                    admin: true,
                    socket: socket_name(admin.uid),
                });
            }
            let mut me_display = name.clone();
            if let Ok(raw) = std::fs::read(people_path(state))
                && let Ok(sent) = serde_json::from_slice::<Vec<Person>>(&raw)
            {
                merge_sent(&mut people, &mut me_display, uid, sent);
            }
            Ok(Directory {
                me: Person {
                    name,
                    display_name: me_display,
                    uid,
                    admin: false,
                    socket: socket_name(uid),
                },
                people,
                claimed: false,
            })
        }
        None => {
            let name = own_name();
            let registry = crate::instances::registry::Store::peek(state)?;
            let people = registry
                .instances
                .iter()
                .filter(|instance| {
                    instance.state == crate::instances::registry::State::Ready
                        && muxscope_protocol::valid_person_name(&instance.name)
                })
                .filter_map(|instance| {
                    let uid = instance.uid?;
                    Some(Person {
                        name: instance.name.clone(),
                        display_name: instance
                            .display_name
                            .clone()
                            .filter(|name| muxscope_protocol::sharing::valid_display_name(name))
                            .unwrap_or_else(|| instance.name.clone()),
                        uid,
                        admin: false,
                        socket: socket_name(uid),
                    })
                })
                .collect();
            Ok(Directory {
                me: Person {
                    display_name: display_name
                        .filter(|name| muxscope_protocol::sharing::valid_display_name(name))
                        .map_or_else(|| name.clone(), str::to_owned),
                    name,
                    uid,
                    admin: true,
                    socket: socket_name(uid),
                },
                people,
                claimed: false,
            })
        }
    }
}

/// Takes the admin's directory into an instance's: everyone else, and the
/// names it gives, but never a uid the admin's record and this one disagree
/// on, nor this person's own uid for anyone else.
fn merge_sent(people: &mut Vec<Person>, me_display: &mut String, uid: u32, sent: Vec<Person>) {
    for person in sent {
        if !muxscope_protocol::valid_person_name(&person.name)
            || !muxscope_protocol::sharing::valid_display_name(&person.display_name)
        {
            continue;
        }
        if person.uid == uid {
            *me_display = person.display_name;
            continue;
        }
        if let Some(known) = people.iter_mut().find(|known| known.uid == person.uid) {
            if known.admin && known.name == person.name {
                known.display_name = person.display_name;
            }
            continue;
        }
        if people.iter().any(|known| known.name == person.name) {
            continue;
        }
        people.push(Person {
            admin: false,
            socket: socket_name(person.uid),
            ..person
        });
    }
}

/// Saves the directory the admin's link sent, for the next start.
pub fn save_sent(state: &Path, sent: &[Person]) -> Result<()> {
    crate::instances::setup::write_replacing(
        &people_path(state),
        &serde_json::to_string(sent)?,
        0o600,
    )
}

fn seam_directory(raw: &str) -> Result<Directory> {
    let seam: TestSeam = serde_json::from_str(raw).context("Invalid MUXSCOPE_PEER_TEST")?;
    let uid = current_uid();
    let mut me = None;
    let mut people = Vec::new();
    for person in seam.people {
        let entry = Person {
            display_name: person.display_name.unwrap_or_else(|| person.name.clone()),
            name: person.name,
            uid,
            admin: person.admin,
            socket: person.socket,
        };
        if entry.name == seam.me {
            me = Some(entry);
        } else {
            people.push(entry);
        }
    }
    Ok(Directory {
        me: me.context("MUXSCOPE_PEER_TEST lists no `me`")?,
        people,
        claimed: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, uid: u32, admin: bool) -> Person {
        Person {
            name: name.into(),
            display_name: name.to_uppercase(),
            uid,
            admin,
            socket: socket_name(uid),
        }
    }

    #[test]
    fn an_instance_takes_names_from_its_admin_but_never_its_uids() {
        let mut people = vec![person("georgi", 1000, true)];
        let mut me = "ana".to_string();
        merge_sent(
            &mut people,
            &mut me,
            1001,
            vec![
                person("georgi", 1000, false),
                person("ana", 1001, false),
                person("bob", 1002, false),
                // Another name for the admin's uid, or a known name on
                // another uid, never replaces what is known.
                person("mallory", 1000, false),
                person("bob", 1003, false),
                Person {
                    display_name: "Bad\"Name".into(),
                    ..person("eve", 1004, false)
                },
            ],
        );
        assert_eq!(me, "ANA");
        assert_eq!(
            people,
            vec![
                Person {
                    display_name: "GEORGI".into(),
                    ..person("georgi", 1000, true)
                },
                person("bob", 1002, false),
            ]
        );
    }

    #[test]
    fn the_seam_names_each_worker() {
        let directory = seam_directory(
            r#"{"me":"ana","people":[{"name":"georgi","admin":true,"socket":"t-g"},
                {"name":"ana","display_name":"Ana","socket":"t-a"}]}"#,
        )
        .unwrap();
        assert_eq!(directory.me.display_name, "Ana");
        assert!(directory.claimed);
        assert!(directory.by_name("georgi").unwrap().admin);
        assert_eq!(directory.by_name("georgi").unwrap().socket, "t-g");
    }

    #[test]
    fn this_user_has_a_name() {
        assert!(!own_name().is_empty());
        assert_eq!(
            user_name(current_uid()).as_deref(),
            Some(own_name().as_str())
        );
    }
}
