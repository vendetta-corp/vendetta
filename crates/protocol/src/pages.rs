//! The names of pages agents write, a page's its file name without `.html`, and
//! the web base their links ([`crate::web`]) start with. The coordinator's app has
//! the pages of every worker, each named with its worker ([`fleet_page`]). A
//! worker keeps its sandboxes' and what others share with it, each named with
//! its sandbox and person ([`PageNames`]).

use std::collections::{BTreeMap, BTreeSet};

/// What a page of `worker` is called away from it: on the coordinator's app,
/// and on another worker's.
pub fn fleet_page(worker: &str, page: &str) -> String {
    format!("{worker}~{page}")
}

/// The page of `worker` that `name` is, as [`fleet_page`] names it.
pub fn page_of<'a>(worker: &str, name: &'a str) -> Option<&'a str> {
    name.strip_prefix(worker)?
        .strip_prefix('~')
        .filter(|page| !page.is_empty())
}

/// The file name a sandbox's page takes in its host's pages folder.
pub fn sandbox_page(sandbox: &str, page: &str) -> String {
    format!("{sandbox}--{page}")
}

/// The file name a page of another person's shared sandbox agent takes here:
/// each person's copy is their own, its state too.
pub fn shared_page(person: &str, sandbox: &str, page: &str) -> String {
    format!("{person}--{sandbox}--{page}")
}

/// Whose a page kept here is: a sandbox's of this worker, or of `person`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageOwner {
    pub person: Option<String>,
    pub sandbox: String,
}

impl PageOwner {
    /// What the names of its pages here start with.
    pub fn prefix(&self) -> String {
        match &self.person {
            Some(person) => shared_page(person, &self.sandbox, ""),
            None => sandbox_page(&self.sandbox, ""),
        }
    }
}

/// The names the pages in one pages folder may start with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageNames {
    /// This worker's sandboxes.
    pub sandboxes: BTreeSet<String>,
    /// The other people, each with the sandboxes of theirs known here.
    pub people: BTreeMap<String, BTreeSet<String>>,
    /// The other workers ([`fleet_page`]).
    pub workers: BTreeSet<String>,
}

impl PageNames {
    pub fn add(&mut self, owner: PageOwner) {
        match owner.person {
            Some(person) => self.people.entry(person).or_default().insert(owner.sandbox),
            None => self.sandboxes.insert(owner.sandbox),
        };
    }

    /// Whose the page `name` is: of the names it starts with, the longest's. A
    /// person's sandbox not known here ends at the next `--`; one known goes
    /// before it, and this worker's own before both. None for this worker's own
    /// page, and for another worker's.
    pub fn owner(&self, name: &str) -> Option<PageOwner> {
        let elsewhere = |worker: &String| page_of(worker, name).is_some();
        if self.workers.iter().any(elsewhere) {
            return None;
        }
        let own = self.sandboxes.iter().map(|sandbox| {
            let owner = PageOwner {
                person: None,
                sandbox: sandbox.clone(),
            };
            (2, owner)
        });
        let shared = self.people.iter().flat_map(|(person, sandboxes)| {
            let of = |sandbox: &str| PageOwner {
                person: Some(person.clone()),
                sandbox: sandbox.to_owned(),
            };
            let unknown = name
                .strip_prefix(person.as_str())
                .and_then(|rest| rest.strip_prefix("--"))
                .and_then(|rest| rest.split_once("--"))
                .filter(|(sandbox, _)| !sandbox.is_empty())
                .map(|(sandbox, _)| (0, of(sandbox)));
            let known: Vec<_> = sandboxes.iter().map(|sandbox| (1, of(sandbox))).collect();
            known.into_iter().chain(unknown)
        });
        own.chain(shared)
            .map(|(rank, owner)| (owner.prefix().len(), rank, owner))
            .filter(|(length, _, owner)| {
                name.len() > *length && name.starts_with(owner.prefix().as_str())
            })
            .max_by(|(a, first, _), (b, second, _)| (a, first).cmp(&(b, second)))
            .map(|(.., owner)| owner)
    }
}

/// Whether `name` splits at `--` in one way only, and at no `~`: whatever names
/// there are, it is one sandbox's alone.
pub fn splits_once(name: &str) -> bool {
    let bytes = name.as_bytes();
    !name.contains('~') && bytes.windows(2).filter(|pair| *pair == b"--").count() == 1
}

/// Refuses a name for a new sandbox or person that could begin another's
/// pages, saying what to pick.
pub fn check_new_page_name(name: &str) -> Result<(), String> {
    if !name.contains("--") && !name.starts_with('-') && !name.ends_with('-') {
        return Ok(());
    }
    let parts: Vec<&str> = name.split('-').filter(|part| !part.is_empty()).collect();
    let instead = match parts.is_empty() {
        true => String::new(),
        false => format!(", for example {}", parts.join("-")),
    };
    Err(format!(
        "{name} has two dashes together, or one at its start or end: pick a name without{instead}"
    ))
}

/// The address of the page at the app endpoint's `public_url`, which web links start with
/// without a `web_address`: `https://host:port/` for `wss://host:port/v1`.
pub fn web_base(public_url: &str) -> Option<String> {
    let (scheme, rest) = public_url.trim().split_once("://")?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "wss" | "https" => "https",
        "ws" | "http" => "http",
        _ => return None,
    };
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty() && !host.contains(['@', ' ']) && !host.chars().any(char::is_control))
        .then(|| format!("{scheme}://{host}/"))
}

/// Percent-encodes everything but RFC 3986's unreserved characters.
pub(crate) fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Percent-decodes to UTF-8; `+` stays a plus.
pub fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_links_use_the_public_url_as_an_https_origin() {
        let url = "wss://arch.example.ts.net:8743/v1";
        assert_eq!(
            web_base(url).as_deref(),
            Some("https://arch.example.ts.net:8743/")
        );
        assert_eq!(web_base("wss://host").as_deref(), Some("https://host/"));
        for bad in [
            "",
            "host:8743/v1",
            "ftp://host/",
            "wss:///v1",
            "wss://user@host/v1",
        ] {
            assert_eq!(web_base(bad), None, "{bad}");
        }
    }

    fn owner(person: Option<&str>, sandbox: &str) -> PageOwner {
        PageOwner {
            person: person.map(str::to_owned),
            sandbox: sandbox.to_owned(),
        }
    }

    #[test]
    fn a_page_is_the_longest_names_that_it_starts_with() {
        let mut names = PageNames::default();
        for known in [
            owner(None, "lab"),
            owner(None, "lab--x"),
            owner(None, "lab-"),
            owner(None, "ana"),
            owner(None, "bo--s"),
            owner(Some("bo"), "s"),
            owner(Some("bo"), "t"),
            owner(Some("bo"), "t--u"),
        ] {
            names.add(known);
        }
        names.people.entry("ana".into()).or_default();
        names.workers.insert("lab--far".into());
        for (name, whose) in [
            ("plan", None),
            ("lab--", None),
            ("lab--plan", Some(owner(None, "lab"))),
            ("lab--plan--b", Some(owner(None, "lab"))),
            ("lab--x--plan", Some(owner(None, "lab--x"))),
            ("lab--x", Some(owner(None, "lab"))),
            ("lab---plan", Some(owner(None, "lab-"))),
            ("lab--far~plan", None),
            ("ana--plan", Some(owner(None, "ana"))),
            // Whatever sandbox of theirs it is.
            ("ana--s--plan", Some(owner(Some("ana"), "s"))),
            // Named alike to the end, it is this worker's own.
            ("bo--s--plan", Some(owner(None, "bo--s"))),
            ("bo--t--plan", Some(owner(Some("bo"), "t"))),
            ("bo--t--u--plan", Some(owner(Some("bo"), "t--u"))),
        ] {
            assert_eq!(names.owner(name), whose, "{name}");
        }
    }

    #[test]
    fn a_new_name_begins_no_others_pages() {
        for name in ["lab", "lab-x", "lab_x.y", "a-b-c"] {
            assert_eq!(check_new_page_name(name), Ok(()), "{name}");
        }
        for (name, instead) in [
            ("lab--x", "lab-x"),
            ("lab-", "lab"),
            ("-lab", "lab"),
            ("a---b-", "a-b"),
        ] {
            let refused = check_new_page_name(name).unwrap_err();
            assert!(
                refused.ends_with(&format!("for example {instead}")),
                "{refused}"
            );
        }
        assert!(check_new_page_name("--").is_err());
        assert!(splits_once("lab--plan"));
        for name in ["plan", "lab---plan", "lab--x--plan", "lab--far~plan"] {
            assert!(!splits_once(name), "{name}");
        }
    }

    #[test]
    fn a_page_away_from_its_worker_is_named_with_it() {
        let name = fleet_page("build box", "2026-10-29-arms");
        assert_eq!(name, "build box~2026-10-29-arms");
        assert_eq!(page_of("build box", &name), Some("2026-10-29-arms"));
        for other in ["build", "build box~2026", "mini"] {
            assert_eq!(page_of(other, &name), None, "{other}");
        }
        assert_eq!(page_of("build box", "build box~"), None);
    }
}
