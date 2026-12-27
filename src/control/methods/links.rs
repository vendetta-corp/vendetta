//! `check_links`: which `vendetta://` links in an agent's final reply open
//! nothing, for its harness integration to tell it before its turn ends.
//! Only what is surely broken is named; anything unsure passes.

use super::*;
use std::time::{Duration, Instant};
use vendetta_protocol::reference;
use vendetta_protocol::rpc::control::{CheckLinks, Links, Unresolved};

pub(super) const METHODS: &[Method] = &[("check_links", check_links)];

/// The most links one reply is checked for, and of text read.
const MAX_LINKS: usize = 32;
const MAX_TEXT: usize = 256 * 1024;
/// How long the whole check takes at most: what is unsure then passes. The
/// harnesses' hooks that ask give up after 3 s and hear nothing.
const BUDGET: Duration = Duration::from_millis(2500);
/// Final replies `read_agent_history` returns at most.
const HISTORY: usize = 60;
const HISTORY_METHOD: &str = "read_agent_history";

fn check_links(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let CheckLinks { text } = serde_json::from_value(arguments)?;
    let deadline = Instant::now() + vendetta_protocol::deadline("CHECK_LINKS", BUDGET);
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut links = links(&text[..end]);
    links.truncate(MAX_LINKS);
    // Every wait on a sandbox, a person, or the coordinator ends by then.
    let unresolved = vendetta_protocol_rt::deadline::by(deadline, || unresolved(control, links));
    Ok(serde_json::to_value(Links { unresolved })?)
}

/// The surely broken of `links`. What this worker says of each comes before
/// anything that may wait, so no such answer is lost to one that hangs.
fn unresolved(control: &mut Control, links: Vec<String>) -> Vec<Unresolved> {
    let mut here = None;
    let judged: Vec<(String, Judged)> = links
        .into_iter()
        .map(|link| {
            let judged = judge(control, &link, &mut here);
            (link, judged)
        })
        .collect();
    let mut there = None;
    judged
        .into_iter()
        .filter_map(|(link, judged)| {
            let (parsed, why) = match judged {
                Judged::Passes => return None,
                Judged::Broken(reason) => return Some(Unresolved { link, reason }),
                Judged::NotHere(parsed, why) => (parsed, why),
                Judged::Reply(parsed, ids) => {
                    let lacks = reply_lacks(&parsed, &ids, |args| {
                        control.call_here(HISTORY_METHOD, args)
                    });
                    if !lacks {
                        return None;
                    }
                    (parsed, NO_REPLY)
                }
            };
            (!opens_elsewhere(control, &parsed, &mut there)).then(|| Unresolved {
                link,
                reason: why.to_owned(),
            })
        })
        .collect()
}

const NO_REPLY: &str = "that conversation has no such reply";

/// What this worker says of a link without waiting on anything else.
enum Judged {
    /// It opens something, or nothing sure can be said.
    Passes,
    /// It surely opens nothing, and why.
    Broken(String),
    /// It opens nothing here, and why it opens nothing at all once no other
    /// worker has it.
    NotHere(reference::Reference, &'static str),
    /// A reply of the conversations with these handles, one of them a
    /// sandbox's or a person's, which is asked for it.
    Reply(reference::Reference, Vec<Value>),
}

/// Conversations as one place lists them.
struct Listing {
    entries: Vec<Value>,
    /// Whether those are all of them.
    whole: bool,
}

/// Each distinct `vendetta://` link in `text`, as written: a Markdown link's
/// target or a bare word, without the punctuation that ends a sentence.
pub(crate) fn links(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("vendetta://") {
        let start = from + at;
        let end = text[start..]
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        ')' | '(' | '<' | '>' | '[' | ']' | '"' | '\'' | '`' | '|'
                    )
            })
            .map_or(text.len(), |len| start + len);
        let link = text[start..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_']);
        if !found.iter().any(|seen| seen == link) {
            found.push(link.to_owned());
        }
        from = end.max(start + 1);
    }
    found
}

/// What this worker, its sandboxes and its people, as it last read them, say
/// of `link`; `here` keeps their listing for the next.
fn judge(control: &mut Control, link: &str, here: &mut Option<Listing>) -> Judged {
    let lower = link.to_ascii_lowercase();
    if lower.starts_with(reference::PREFIX) {
        let Some(parsed) = reference::parse(link) else {
            return Judged::Broken(
                "not a chat or reply link: they are vendetta://conversation/HASH and …/HASH/reply/ANCHOR, \
                 32 and 16 hex digits"
                    .into(),
            );
        };
        let here = here.get_or_insert_with(|| conversations(control));
        if !here.whole {
            return Judged::Passes;
        }
        let named = named(&here.entries, &parsed);
        if named.is_empty() {
            // A sandbox lists its own agents only: the link may open on its host.
            return match vendetta_instance::var_os(vendetta_protocol::SANDBOX_ENV) {
                Some(_) => Judged::Passes,
                None => Judged::NotHere(parsed, "no conversation Vendetta knows has it"),
            };
        }
        if parsed.anchor.is_none() {
            return Judged::Passes;
        }
        let ids = named.iter().map(|entry| entry["id"].clone()).collect();
        let own = |entry: &&Value| {
            let key = entry["conversation_key"].as_str().unwrap_or_default();
            vendetta_protocol::conversation_identity(key).is_some()
        };
        if !named.iter().all(own) {
            return Judged::Reply(parsed, ids);
        }
        return if reply_lacks(&parsed, &ids, |args| {
            control.call_here(HISTORY_METHOD, args)
        }) {
            Judged::NotHere(parsed, NO_REPLY)
        } else {
            Judged::Passes
        };
    }
    if let Some(rest) = lower.strip_prefix("vendetta://page/") {
        let rest = &link[link.len() - rest.len()..];
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let Some((plugin, page)) = rest
            .split_once('/')
            .filter(|(p, page)| !p.is_empty() && !page.is_empty())
        else {
            return Judged::Broken("not a page link: they are vendetta://page/PLUGIN/PAGE".into());
        };
        // A plugin not running now may be restarting: unsure.
        if !vendetta_plugins::ui::runs(plugin) {
            return Judged::Passes;
        }
        // Published, or built when a device opens it.
        if vendetta_plugins::ui::read_page(plugin, page, Some(u64::MAX)).is_ok()
            || vendetta_plugins::ui::wanted(plugin, page)
        {
            return Judged::Passes;
        }
        return Judged::Broken(format!("the {plugin} plugin has no page {page}"));
    }
    Judged::Broken("not a kind of link agents send: chat, reply, and page links are".into())
}

/// Whether another worker's conversation is what a link names, or may be: one
/// that does not answer in time leaves it unsure. `there` keeps their listing.
fn opens_elsewhere(
    control: &mut Control,
    parsed: &reference::Reference,
    there: &mut Option<Listing>,
) -> bool {
    use crate::worker::fleet;
    let there = there.get_or_insert_with(|| {
        let (entries, whole) = if control.sees_fleet() {
            fleet::conversations(control)
        } else {
            let alone = !vendetta_projects::projects::registry::coordinated();
            (Vec::new(), alone)
        };
        Listing { entries, whole }
    });
    if !there.whole {
        return true;
    }
    let ids: Vec<Value> = named(&there.entries, parsed)
        .iter()
        .map(|entry| entry["id"].clone())
        .collect();
    !ids.is_empty()
        && !reply_lacks(parsed, &ids, |args| {
            fleet::read_by(control, HISTORY_METHOD, &args)
        })
}

/// The conversations `parsed` names: two places may hold it, after a move.
fn named<'a>(entries: &'a [Value], parsed: &reference::Reference) -> Vec<&'a Value> {
    let own = vendetta_base::enrollment::worker_id();
    entries
        .iter()
        .filter(|entry| reference::names_entry(entry, own.as_deref(), &parsed.hash))
        .collect()
}

/// Whether `parsed` names a reply that none of the conversations `ids` has:
/// false when any may have it. `history` reads one's final replies.
fn reply_lacks(
    parsed: &reference::Reference,
    ids: &[Value],
    mut history: impl FnMut(Value) -> Result<Value>,
) -> bool {
    let Some(anchor) = &parsed.anchor else {
        return false;
    };
    let out_of_time = || vendetta_protocol_rt::deadline::left().is_some_and(|left| left.is_zero());
    ids.iter().all(|id| {
        if id.is_null() || out_of_time() {
            return false;
        }
        let Ok(history) = history(json!({"id": id, "limit": HISTORY})) else {
            return false;
        };
        let Some(messages) = history["messages"].as_array() else {
            return false;
        };
        history["supported"] == true
            && messages.len() < HISTORY
            && messages
                .iter()
                .all(|message| message["anchor"] != anchor.as_str())
    })
}

/// Every live and recorded conversation of this worker, its sandboxes and its
/// people that the caller may see, with its handle.
fn conversations(control: &mut Control) -> Listing {
    let mut listing = Listing {
        entries: Vec::new(),
        whole: true,
    };
    for (method, args, list) in [
        ("list_agents", json!({}), "agents"),
        ("list_history", json!({"limit": 2000}), "entries"),
    ] {
        match control.call_here(method, args) {
            Ok(mut read) => {
                if let Value::Array(entries) = read[list].take() {
                    listing.entries.extend(entries);
                }
            }
            Err(_) => listing.whole = false,
        }
    }
    listing
}

#[cfg(test)]
mod tests {
    use super::links;

    #[test]
    fn finds_each_link_once_as_markdown_or_a_bare_word() {
        let text = "Done: [the fix](vendetta://conversation/ab/reply/cd), see vendetta://page/diff/change-1. \
                    Again [x](vendetta://conversation/ab/reply/cd) and `VENDETTA://page/apps/gym`, \
                    <vendetta://topic/1>";
        assert_eq!(
            links(text),
            [
                "vendetta://conversation/ab/reply/cd",
                "vendetta://page/diff/change-1",
                "VENDETTA://page/apps/gym",
                "vendetta://topic/1",
            ]
        );
        assert!(links("no links here").is_empty());
    }
}
