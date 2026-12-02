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
/// How long the whole check takes at most: what is left unread passes.
const BUDGET: Duration = Duration::from_millis(2500);
/// Final replies `read_agent_history` returns at most.
const HISTORY: usize = 60;

fn check_links(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let CheckLinks { text } = serde_json::from_value(arguments)?;
    let deadline = Instant::now() + BUDGET;
    let mut unresolved = Vec::new();
    let mut listed: Option<Vec<Value>> = None;
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    for link in links(&text[..end]).into_iter().take(MAX_LINKS) {
        if Instant::now() >= deadline {
            break;
        }
        if let Some(why) = broken(control, &link, &mut listed, deadline) {
            unresolved.push(Unresolved { link, reason: why });
        }
    }
    Ok(serde_json::to_value(Links { unresolved })?)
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

/// Why `link` opens nothing, when it surely does not.
fn broken(
    control: &mut Control,
    link: &str,
    listed: &mut Option<Vec<Value>>,
    deadline: Instant,
) -> Option<String> {
    let lower = link.to_ascii_lowercase();
    if lower.starts_with(reference::PREFIX) {
        let Some(parsed) = reference::parse(link) else {
            return Some(
                "not a chat or reply link: they are vendetta://conversation/HASH and …/HASH/reply/ANCHOR, \
                 32 and 16 hex digits"
                    .into(),
            );
        };
        if listed.is_none() {
            *listed = conversations(control);
        }
        // Unread, nothing is sure.
        let entries = listed.as_ref()?;
        let Some(entry) = entries.iter().find(|entry| {
            entry["conversation_key"]
                .as_str()
                .is_some_and(|key| reference::conversation_hash(key) == parsed.hash)
        }) else {
            return Some("no conversation Vendetta knows has it".into());
        };
        let anchor = parsed.anchor?;
        if Instant::now() >= deadline {
            return None;
        }
        let id = entry["id"].as_str()?;
        let history = control
            .call("read_agent_history", json!({"id": id, "limit": HISTORY}))
            .ok()?;
        let messages = history["messages"].as_array()?;
        if history["supported"] != true
            || messages
                .iter()
                .any(|message| message["anchor"] == anchor.as_str())
            || messages.len() >= HISTORY
        {
            return None;
        }
        return Some("that conversation has no such reply".into());
    }
    if let Some(rest) = lower.strip_prefix("vendetta://page/") {
        let rest = &link[link.len() - rest.len()..];
        let rest = rest.split(['?', '#']).next().unwrap_or_default();
        let Some((plugin, page)) = rest
            .split_once('/')
            .filter(|(p, page)| !p.is_empty() && !page.is_empty())
        else {
            return Some("not a page link: they are vendetta://page/PLUGIN/PAGE".into());
        };
        // A plugin not running now may be restarting: unsure.
        if !vendetta_plugins::ui::runs(plugin) {
            return None;
        }
        // Published, or built when a device opens it.
        if vendetta_plugins::ui::read_page(plugin, page, Some(u64::MAX)).is_ok()
            || vendetta_plugins::ui::wanted(plugin, page)
        {
            return None;
        }
        return Some(format!("the {plugin} plugin has no page {page}"));
    }
    Some("not a kind of link agents send: chat, reply, and page links are".into())
}

/// Every live and recorded conversation, with its handle.
fn conversations(control: &mut Control) -> Option<Vec<Value>> {
    let live = control.call("list_agents", json!({})).ok()?;
    let history = control.call("list_history", json!({"limit": 2000})).ok()?;
    Some(
        live["agents"]
            .as_array()
            .into_iter()
            .chain(history["entries"].as_array())
            .flatten()
            .cloned()
            .collect(),
    )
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
