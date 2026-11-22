//! The admin's skills and MCP servers, picked one by one for each person (and
//! the admin's own container projects), as plugin UI (docs/dev/plugin-ui.md,
//! `people`): the contribution `shared-tools`, and a page `share-NAME` built
//! when a device opens it, from the worker's `share_picker`. Switches change
//! picks through the worker (`instance_share_item`, `instance_reload`), and
//! only for the owner: an agent's call is refused.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, time::Instant};
use vendetta_protocol::Client;

pub const PLUGIN: &str = "claude-proxy";
const PREFIX: &str = "share-";
/// The admin's own container projects, picked like a person.
const MACHINES: &str = "_machines";
/// Pages kept at once; the least recently wanted goes first.
const KEPT: usize = 24;
const RELOAD_NOTE: &str =
    "Each reloads once idle; nothing working, asking, or waiting for approval is interrupted.";

/// The pages devices opened, by person, with when each was last wanted.
#[derive(Default)]
pub struct People {
    pages: BTreeMap<String, Instant>,
}

impl People {
    /// The People slot's entry and Settings' Claude Login, and the prefix of
    /// the pages built on request.
    pub fn contribute(&self, client: &Client) -> Result<()> {
        client.call(
            "ui_set_contributions",
            json!({
                "contributions": [{"id": "shared-tools", "slot": "people",
                    "label": "Skills and MCP servers", "icon": {"symbol": "box"},
                    "on": {"page": "share"}}, crate::login::contribution()],
                "on_demand": [PREFIX],
            }),
        )?;
        Ok(())
    }

    /// A device opened `page`: build it, and keep it current from now on.
    pub fn wanted(&mut self, client: &Client, page: &str) -> Result<()> {
        let Some(person) = page.strip_prefix(PREFIX) else {
            return Ok(());
        };
        self.pages.insert(person.to_owned(), Instant::now());
        while self.pages.len() > KEPT {
            let oldest = self
                .pages
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(person, _)| person.clone())
                .expect("over the limit");
            self.pages.remove(&oldest);
            client.call(
                "ui_remove_page",
                json!({"page": format!("{PREFIX}{oldest}")}),
            )?;
        }
        self.publish(client, person)
    }

    /// Every page built again, as picks or states may have changed.
    pub fn refresh(&self, client: &Client) {
        for person in self.pages.keys() {
            if let Err(error) = self.publish(client, person) {
                eprintln!("vendetta-claude-proxy: {person}'s picker: {error:#}");
            }
        }
    }

    fn publish(&self, client: &Client, person: &str) -> Result<()> {
        let picker = client.call("share_picker", json!({"name": person}))?;
        let whom = if person == MACHINES {
            "your container projects".to_owned()
        } else {
            display_name(client, person)
        };
        let mut page = page(person, &whom, &picker);
        page["page"] = json!(format!("{PREFIX}{person}"));
        client.call("ui_set_page", page)?;
        Ok(())
    }

    /// A person's page built again, when a device has it open.
    pub fn changed(&self, client: &Client, person: &str) -> Result<()> {
        if self.pages.contains_key(person) {
            self.publish(client, person)?;
        }
        Ok(())
    }
}

/// One call from a device (`ui_take`'s), answered with a notice, and whose
/// picker it changed. It may wait for a reload: never with the pages held.
pub fn call(client: &Client, taken: &Value) -> Result<(Value, String)> {
    ensure!(
        taken["caller"]["owner"] == true,
        "Only you change what you share, from the apps or a terminal"
    );
    let page = taken["page"].as_str().unwrap_or_default();
    let person = page
        .strip_prefix(PREFIX)
        .context("No such picker")?
        .to_owned();
    let args = &taken["args"];
    let answer = match taken["action"].as_str().unwrap_or_default() {
        "share" => {
            let mut params = json!({"name": person, "item": args["item"], "on": args["on"]});
            if args["reload"] == true {
                params["reload"] = json!(true);
            }
            let said = client.call("instance_share_item", params)?;
            match said["reloads"].as_array() {
                Some(reloads) => json!({"notice": reload_summary(reloads)}),
                None => json!({}),
            }
        }
        "everyone" => {
            client.call(
                "instance_share_item",
                json!({"item": args["item"], "everyone": true, "on": args["on"]}),
            )?;
            json!({})
        }
        "reload" => {
            let said = client.call("instance_reload", json!({"name": person}))?;
            json!({"notice": reload_summary(&[said])})
        }
        other => bail!("No such action: {other}"),
    };
    Ok((answer, person))
}

/// A person's name as the admin's People screen shows it.
pub fn display_name(client: &Client, person: &str) -> String {
    client
        .call("people", json!({}))
        .ok()
        .and_then(|listed| {
            listed["people"]
                .as_array()?
                .iter()
                .find(|entry| entry["name"] == person)
                .and_then(|entry| entry["display_name"].as_str().map(str::to_owned))
        })
        .unwrap_or_else(|| person.to_owned())
}

/// A row's status in words and its tone.
fn status(status: &str) -> (&'static str, &'static str) {
    match status {
        "shared" => ("On", "ok"),
        "off" => ("Off", "muted"),
        "own" => ("Theirs wins", "muted"),
        _ => ("Unavailable", "muted"),
    }
}

/// The picker page: a header with the picker's state, search, and Reload when
/// it is offered; each skill and server, grouped by kind, with its switch and
/// Everyone.
fn page(person: &str, whom: &str, picker: &Value) -> Value {
    let machines = person == MACHINES;
    let their = if machines {
        "Your container projects’"
    } else {
        "Their"
    };
    let mut nodes = Map::new();
    let detail = picker["state"]["detail"].as_str().unwrap_or_default();
    let mut header = json!({"kind": "header", "title": "Skills and MCP servers",
        "subtitle": format!("For {whom} · {detail}"), "search": true,
        "search_label": "Search skills and servers", "trailing": []});
    if picker["actions"]
        .as_array()
        .is_some_and(|actions| actions.iter().any(|action| action == "reload"))
    {
        header["trailing"] = json!(["reload"]);
        nodes.insert("reload".into(), json!({
            "kind": "button", "label": "Reload their sessions", "icon": {"symbol": "list"},
            "style": "secondary",
            "ask": {"title": "Reload their sessions",
                "text": format!("{their} running conversations get what you share after a reload. Reload them now?"),
                "note": RELOAD_NOTE, "cancel": "Later",
                "choices": [{"label": "Reload now", "style": "primary", "on": {"action": "reload"}}]},
        }));
    }
    nodes.insert("head".into(), header);
    let items = picker["items"].as_array().cloned().unwrap_or_default();
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for item in &items {
        let (Some(id), Some(title)) = (item["id"].as_str(), item["title"].as_str()) else {
            continue;
        };
        let key = format!("item:{id}");
        let actions: Vec<&str> = item["actions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let everyone = item["everyone"] == true;
        let picked = everyone || actions.contains(&"unshare");
        let (said, tone) = status(item["status"].as_str().unwrap_or_default());
        let subtitle = item["subtitle"].as_str().unwrap_or_default();
        let detail = item["detail"].as_str().unwrap_or_default();
        let mut row = json!({"kind": "toggle_row", "title": title, "status": said, "tone": tone,
            "value": picked, "search": [title, subtitle, detail]});
        if !detail.is_empty() {
            row["detail"] = json!(detail);
        }
        if everyone {
            row["locked"] = json!(true);
        }
        if everyone || actions.contains(&"share") || actions.contains(&"unshare") {
            let flip = |reload: bool| {
                let mut args = json!({"item": id, "on": !picked});
                if reload {
                    args["reload"] = json!(true);
                }
                json!({"action": "share", "args": args})
            };
            row["on"] = flip(false);
            if !picked && item["reload"] == true {
                row["ask"] = json!({"title": format!("Share {title}"),
                    "text": format!("{their} running conversations get it after a reload. Reload them now?"),
                    "note": RELOAD_NOTE,
                    "choices": [{"label": "Later", "on": flip(false)},
                                {"label": "Reload now", "style": "primary", "on": flip(true)}]});
            }
        }
        let all = if actions.contains(&"unshare_all") {
            Some(true)
        } else {
            actions.contains(&"share_all").then_some(false)
        };
        if let (Some(on), false) = (all, machines) {
            let ask = if on {
                json!({"title": format!("Stop sharing {title} with everyone?"),
                    "text": "Each person keeps it only where you turned it on for them.",
                    "choices": [{"label": "Stop sharing with everyone", "style": "primary",
                        "on": {"action": "everyone", "args": {"item": id, "on": false}}}]})
            } else {
                json!({"title": format!("Share {title} with everyone?"),
                    "text": "Everyone has it, now and people you add later, until you stop it here.",
                    "choices": [{"label": "Share with everyone", "style": "primary",
                        "on": {"action": "everyone", "args": {"item": id, "on": true}}}]})
            };
            row["actions"] = json!([{"label": "Everyone", "icon": {"symbol": "team"},
                "pressed": on, "aria": format!("Share {title} with everyone"),
                "on": {"action": "everyone", "args": {"item": id, "on": !on}}, "ask": ask}]);
        }
        nodes.insert(key.clone(), row);
        match groups.iter_mut().find(|(group, _)| group == subtitle) {
            Some((_, keys)) => keys.push(key),
            None => groups.push((subtitle.to_owned(), vec![key])),
        }
    }
    let mut sections = Vec::new();
    for (index, (title, keys)) in groups.into_iter().enumerate() {
        let key = format!("group:{index}");
        nodes.insert(
            key.clone(),
            json!({"kind": "section", "title": title, "children": keys}),
        );
        sections.push(key);
    }
    if sections.is_empty() {
        nodes.insert(
            "none".into(),
            json!({"kind": "empty", "title": "Nothing to share yet",
            "text": "Your skills and MCP servers show here once the Claude proxy reads them."}),
        );
        sections.push("none".into());
    }
    nodes.insert(
        "groups".into(),
        json!({"kind": "sections", "children": sections}),
    );
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "axis": "column", "children": ["head", "groups"]}),
    );
    json!({"title": "Skills and MCP servers", "root": "top", "nodes": nodes})
}

/// What a reload did, in words: "2 reloaded · 1 reloads when idle", and the
/// machines it could not reach.
fn reload_summary(reloads: &[Value]) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for state in reloads
        .iter()
        .flat_map(|reload| reload["sessions"].as_array().cloned().unwrap_or_default())
        .map(|session| session["state"].as_str().unwrap_or_default().to_owned())
    {
        match counts.iter_mut().find(|(seen, _)| *seen == state) {
            Some((_, count)) => *count += 1,
            None => counts.push((state, 1)),
        }
    }
    let unreachable: Vec<String> = reloads
        .iter()
        .flat_map(|reload| {
            reload["unreachable"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect();
    let mut said: Vec<String> = counts
        .iter()
        .map(|(state, count)| match state.as_str() {
            "reloaded" => format!("{count} reloaded"),
            "reloading" => format!("{count} reloading"),
            "pending" => format!(
                "{count} {} when idle",
                if *count == 1 { "reloads" } else { "reload" }
            ),
            "restart" => format!("{count} told to restart"),
            "uncertain" => format!("{count} uncertain"),
            "failed" => format!("{count} failed"),
            other => format!("{count} {}", other.replace('_', " ")),
        })
        .collect();
    if said.is_empty() {
        said.push("No running conversations to reload".to_owned());
    }
    if !unreachable.is_empty() {
        said.push(format!("Could not reach {}", unreachable.join(", ")));
    }
    said.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker() -> Value {
        json!({"state": {"status": "shared", "detail": "1 shared"}, "actions": ["reload"],
        "items": [
            {"id": "mcp:gate", "title": "gate", "subtitle": "MCP server", "status": "off",
             "detail": "Runs as you", "everyone": false, "reload": true, "actions": ["share", "share_all"]},
            {"id": "skill:a", "title": "a", "subtitle": "Skill", "status": "shared",
             "everyone": true, "reload": false, "actions": ["unshare_all"]},
            {"id": "skill:leaky", "title": "leaky", "subtitle": "Skill", "status": "unavailable",
             "detail": "looks like it holds a secret", "everyone": false, "actions": []},
        ]})
    }

    #[test]
    fn a_picker_page_groups_rows_with_their_switches() {
        let page = page("ana", "Ana", &picker());
        let nodes = &page["nodes"];
        assert_eq!(nodes["head"]["subtitle"], "For Ana · 1 shared");
        assert_eq!(nodes["head"]["trailing"], json!(["reload"]));
        assert_eq!(nodes["group:0"]["title"], "MCP server");
        assert_eq!(
            nodes["group:1"]["children"],
            json!(["item:skill:a", "item:skill:leaky"])
        );
        let gate = &nodes["item:mcp:gate"];
        assert_eq!(
            (gate["value"].as_bool(), gate["status"].as_str()),
            (Some(false), Some("Off"))
        );
        assert_eq!(gate["on"]["args"], json!({"item": "mcp:gate", "on": true}));
        assert_eq!(
            gate["ask"]["choices"][1]["on"]["args"]["reload"],
            json!(true)
        );
        assert_eq!(
            gate["actions"][0]["on"]["args"],
            json!({"item": "mcp:gate", "on": true})
        );
        let all = &nodes["item:skill:a"];
        assert_eq!(
            (all["value"].as_bool(), all["locked"].as_bool()),
            (Some(true), Some(true))
        );
        assert_eq!(all["actions"][0]["pressed"], json!(true));
        assert!(nodes["item:skill:leaky"].get("on").is_none());
        // Your container projects: no Everyone.
        let machines = page_for_machines();
        assert!(machines["nodes"]["item:mcp:gate"].get("actions").is_none());
    }

    fn page_for_machines() -> Value {
        page(MACHINES, "your container projects", &picker())
    }

    #[test]
    fn reloads_are_counted_in_words() {
        let said = [
            json!({"sessions": [{"state": "reloaded"}, {"state": "pending"}, {"state": "reloaded"}]}),
        ];
        assert_eq!(reload_summary(&said), "2 reloaded · 1 reloads when idle");
        assert_eq!(
            reload_summary(&[json!({"sessions": []})]),
            "No running conversations to reload"
        );
        // What a machine answers, and one the host could not reach.
        let machines = [
            json!({"sessions": [{"state": "reloading"}, {"state": "restart"}],
            "unreachable": ["home"]}),
        ];
        assert_eq!(
            reload_summary(&machines),
            "1 reloading · 1 told to restart · Could not reach home"
        );
        assert_eq!(
            reload_summary(&[json!({"sessions": [], "unreachable": ["home"]})]),
            "No running conversations to reload · Could not reach home"
        );
    }
}
