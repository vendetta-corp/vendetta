//! Who this worker's person is, and whom it knows: the admin from its
//! registry, a person from their `[person]` and the directory the admin's
//! link sends. Every worker runs under the admin's account, so a peer is named
//! by the socket it called on (`links/SERVER/CALLER.sock`), never by what it
//! says nor by its uid.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One person on this host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub name: String,
    pub display_name: String,
    pub admin: bool,
    /// The socket this worker calls them on; never sent.
    #[serde(skip)]
    pub socket: PathBuf,
}

/// This worker's person and everyone else it knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Directory {
    pub me: Person,
    pub people: Vec<Person>,
    /// Every worker's link sockets.
    pub links: PathBuf,
}

impl Directory {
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

    /// The socket this worker serves `caller` on.
    pub fn serving(&self, caller: &str) -> PathBuf {
        crate::people::person::link_socket(&self.links, &self.me.name, caller)
    }

    /// The folder of this worker's link sockets.
    pub(crate) fn serving_folder(&self) -> PathBuf {
        self.links.join(&self.me.name)
    }
}

pub fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// The login name of `uid`, from the password database.
pub(crate) fn user_name(uid: u32) -> Option<String> {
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
pub(crate) fn own_name() -> String {
    let uid = current_uid();
    user_name(uid).unwrap_or_else(|| format!("uid{uid}"))
}

/// The names of everyone else this worker's state knows, being added or ready.
pub(crate) fn names(state: &Path) -> Result<std::collections::BTreeSet<String>> {
    let Some(settings) = vendetta_base::settings::person::current() else {
        let registry = crate::people::members::registry::Store::peek(state)?;
        return Ok(registry.instances.into_iter().map(|it| it.name).collect());
    };
    let people = person_directory(state, settings).people;
    Ok(people.into_iter().map(|person| person.name).collect())
}

/// Where an instance keeps the directory its admin last sent.
pub(crate) fn people_path(state: &Path) -> PathBuf {
    state.join("people.json")
}

/// This worker's directory: a person's from their `[person]` and the
/// admin's last directory, else the admin's from the registry.
pub fn directory(state: &Path, display_name: Option<&str>) -> Result<Directory> {
    if let Some(settings) = vendetta_base::settings::person::current() {
        return Ok(person_directory(state, settings));
    }
    let name = own_name();
    let links = crate::people::person::links_root(&crate::people::person::admin_runtime()?);
    let registry = crate::people::members::registry::Store::peek(state)?;
    let mut people: Vec<Person> = registry
        .instances
        .iter()
        .filter(|instance| {
            instance.state == crate::people::members::registry::State::Ready
                && vendetta_protocol::valid_person_name(&instance.name)
                && instance.name != name
        })
        .map(|instance| Person {
            socket: crate::people::person::link_socket(&links, &instance.name, &name),
            name: instance.name.clone(),
            display_name: instance
                .display_name
                .clone()
                .filter(|name| vendetta_protocol::sharing::valid_display_name(name))
                .unwrap_or_else(|| instance.name.clone()),
            admin: false,
        })
        .collect();
    let mut me = Person {
        display_name: display_name
            .filter(|name| vendetta_protocol::sharing::valid_display_name(name))
            .map_or_else(|| name.clone(), str::to_owned),
        socket: PathBuf::new(),
        name,
        admin: true,
    };
    tell_apart(&mut me, &mut people);
    Ok(Directory { me, people, links })
}

fn person_directory(
    state: &Path,
    settings: &vendetta_base::settings::person::Settings,
) -> Directory {
    let me = &settings.name;
    let mut people = vec![Person {
        name: settings.admin.clone(),
        display_name: settings.admin.clone(),
        admin: true,
        socket: crate::people::person::link_socket(&settings.links, &settings.admin, me),
    }];
    let mut me_display = me.clone();
    if let Ok(raw) = std::fs::read(people_path(state))
        && let Ok(sent) = serde_json::from_slice::<Vec<Person>>(&raw)
    {
        merge_sent(&mut people, &mut me_display, me, sent);
    }
    for person in &mut people {
        person.socket = crate::people::person::link_socket(&settings.links, &person.name, me);
    }
    Directory {
        me: Person {
            name: me.clone(),
            display_name: me_display,
            admin: false,
            socket: PathBuf::new(),
        },
        people,
        links: settings.links.clone(),
    }
}

/// People of one display name go by their own names, which are theirs alone:
/// what lists call a project by its sharer's then names one person's.
fn tell_apart(me: &mut Person, people: &mut [Person]) {
    let mut all: Vec<&mut Person> = std::iter::once(me).chain(people).collect();
    loop {
        let shown: Vec<String> = all
            .iter()
            .map(|it| it.display_name.to_lowercase())
            .collect();
        let mut settled = true;
        for (at, person) in all.iter_mut().enumerate() {
            let shared = shown.iter().filter(|name| **name == shown[at]).count() > 1;
            if shared && person.display_name != person.name {
                person.display_name = person.name.clone();
                settled = false;
            }
        }
        if settled {
            return;
        }
    }
}

/// Takes the admin's directory into a person's: everyone else, and the
/// names it gives; never another admin, nor anyone in place of one known.
fn merge_sent(people: &mut Vec<Person>, me_display: &mut String, me: &str, sent: Vec<Person>) {
    for person in sent {
        if !vendetta_protocol::sharing::valid_display_name(&person.display_name) {
            continue;
        }
        if person.name == me {
            *me_display = person.display_name;
            continue;
        }
        if let Some(known) = people.iter_mut().find(|known| known.name == person.name) {
            if known.admin {
                known.display_name = person.display_name;
            }
            continue;
        }
        if !vendetta_protocol::valid_person_name(&person.name) {
            continue;
        }
        people.push(Person {
            admin: false,
            socket: PathBuf::new(),
            ..person
        });
    }
}

/// Saves the directory the admin's link sent, for the next start.
pub(crate) fn save_sent(state: &Path, sent: &[Person]) -> Result<()> {
    vendetta_base::files::write_replacing(&people_path(state), &serde_json::to_string(sent)?, 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, admin: bool) -> Person {
        Person {
            name: name.into(),
            display_name: name.to_uppercase(),
            admin,
            socket: PathBuf::new(),
        }
    }

    #[test]
    fn a_person_takes_names_from_their_admin_but_never_another_admin() {
        let mut people = vec![person("georgi", true)];
        let mut me = "ana".to_string();
        merge_sent(
            &mut people,
            &mut me,
            "ana",
            vec![
                person("georgi", false),
                person("ana", false),
                person("bob", false),
                person("bob", false),
                person("mallory", true),
                Person {
                    display_name: "Bad\"Name".into(),
                    ..person("eve", false)
                },
            ],
        );
        assert_eq!(me, "ANA");
        assert_eq!(
            people,
            vec![
                person("georgi", true),
                person("bob", false),
                person("mallory", false)
            ]
        );
    }

    #[test]
    fn people_of_one_name_go_by_their_own() {
        let named = |name: &str, shown: &str| Person {
            display_name: shown.into(),
            ..person(name, false)
        };
        let mut me = named("georgi", "Georgi");
        // `kim` is the third's name, as Kim Lee is shown once the Anas are told apart.
        let mut people = [
            named("ana", "Ana"),
            named("kim", "ana"),
            named("lee", "Kim"),
            named("bob", "Bob"),
        ];
        tell_apart(&mut me, &mut people);
        assert_eq!(me.display_name, "Georgi");
        let shown: Vec<&str> = people.iter().map(|it| it.display_name.as_str()).collect();
        assert_eq!(shown, ["ana", "kim", "lee", "Bob"]);
    }

    #[test]
    fn sockets_are_never_sent() {
        let sent = serde_json::to_value(Person {
            socket: "/run/x.sock".into(),
            ..person("ana", false)
        })
        .unwrap();
        assert!(sent.get("socket").is_none());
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
