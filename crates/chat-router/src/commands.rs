//! Slash command parsing and per-transport command listing.

use serde_json::{Value, json};
use std::borrow::Cow;

struct Command {
    name: &'static str,
    aliases: &'static [&'static str],
    argument: Option<&'static str>,
    description: &'static str,
    /// What an app chat's command list says of it, if the app can run it.
    app: App,
}

enum App {
    /// Not from the app.
    No,
    /// With its description.
    Same,
    /// With its own description.
    Text(&'static str),
}

const COMMANDS: &[Command] = &[
    Command {
        name: "session",
        aliases: &[],
        argument: None,
        description: "create a separate agent session with fixed launch capabilities",
        app: App::No,
    },
    Command {
        name: "agents",
        aliases: &[],
        argument: None,
        description: "list live agents and providers",
        app: App::Same,
    },
    Command {
        name: "help",
        aliases: &[],
        argument: None,
        description: "show this menu",
        app: App::Same,
    },
    Command {
        name: "status",
        aliases: &[],
        argument: None,
        description: "inspect the selected agent's state",
        app: App::Same,
    },
    Command {
        name: "progress",
        aliases: &[],
        argument: None,
        description: "show the agent's Progress",
        app: App::Same,
    },
    Command {
        name: "usage",
        aliases: &["cost", "stats", "context"],
        argument: None,
        description: "show the agent's model, context, tokens, cost, and plan limits (/cost, /stats, /context aliases)",
        app: App::Text("show the agent's model, context, tokens, cost, and plan limits"),
    },
    Command {
        name: "read",
        aliases: &[],
        argument: None,
        description: "read an untrusted terminal snapshot",
        app: App::Same,
    },
    Command {
        name: "photo",
        aliases: &[],
        argument: Some("path"),
        description: "send an exact local image file",
        app: App::Same,
    },
    Command {
        name: "queue",
        aliases: &["q"],
        argument: Some("prompt"),
        description: "queue a prompt for a live agent that queues prompts (/q alias)",
        app: App::Same,
    },
    Command {
        name: "stop",
        aliases: &[],
        argument: None,
        description: "Telegram: terminate the exact agent, preserving conversation/topic; Discord: interrupt",
        app: App::Text("terminate the exact agent, preserving its conversation"),
    },
    Command {
        name: "delete",
        aliases: &[],
        argument: None,
        description: "confirm deletion of this exact agent and its topic",
        app: App::Text("confirm deletion of this exact agent and its chat"),
    },
    Command {
        name: "undelete",
        aliases: &[],
        argument: None,
        description: "take back a deletion that waits for this chat's computer",
        app: App::Same,
    },
    Command {
        name: "mute",
        aliases: &[],
        argument: None,
        description: "stop this agent's messages notifying you; its alerts still sound",
        app: App::Same,
    },
    Command {
        name: "unmute",
        aliases: &[],
        argument: None,
        description: "let this agent's messages notify you again",
        app: App::Same,
    },
    Command {
        name: "keep",
        aliases: &[],
        argument: None,
        description: "keep this conversation from auto-delete",
        app: App::Same,
    },
    Command {
        name: "unkeep",
        aliases: &[],
        argument: None,
        description: "let auto-delete remove this conversation once it has been stopped long enough",
        app: App::Same,
    },
];

pub enum Parsed<'a> {
    Plain,
    OtherBot,
    Invalid(String),
    Slash {
        local: Option<&'static str>,
        text: Cow<'a, str>,
        arguments: &'a str,
    },
}

pub(crate) fn parse<'a>(text: &'a str, bot: Option<&str>) -> Parsed<'a> {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('/') {
        return Parsed::Plain;
    }
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let token = &trimmed[1..end];
    let arguments = &trimmed[end..];
    let (name, addressed) = match token.split_once('@') {
        Some((name, recipient)) => {
            if !bot.is_some_and(|bot| bot.eq_ignore_ascii_case(recipient)) {
                return Parsed::OtherBot;
            }
            (name, true)
        }
        None => (token, false),
    };
    let command = COMMANDS
        .iter()
        .find(|command| command.name == name || command.aliases.contains(&name));
    if let Some(command) = command
        && command.argument.is_some() == arguments.trim().is_empty()
    {
        return Parsed::Invalid(format!(
            "Use /{}{}. Nothing was sent.",
            command.name,
            command
                .argument
                .map(|argument| format!(" <{argument}>"))
                .unwrap_or_default()
        ));
    }
    let canonical = command.map_or(name, |command| command.name);
    let normalized = if addressed || canonical != name {
        Cow::Owned(format!(
            "{}/{}{}",
            &text[..text.len() - trimmed.len()],
            canonical,
            arguments
        ))
    } else {
        Cow::Borrowed(text)
    };
    Parsed::Slash {
        local: command.map(|command| command.name),
        text: normalized,
        arguments,
    }
}

/// An app chat's commands: the agent's own, less the names this router
/// handles itself, and the router's own that work from the app, with
/// `source: "vendetta"`; by name. `capabilities` are its harness's: `/queue`
/// for one that `queues_prompts`, and `/new` as this router's conversation
/// reset for one that `resets_from_chat`.
pub fn app_commands(capabilities: &[impl AsRef<str>], agent: &[Value]) -> Vec<Value> {
    let has = |capability: &str| capabilities.iter().any(|c| c.as_ref() == capability);
    let (queues, resets) = (has("queues_prompts"), has("resets_from_chat"));
    let ours = COMMANDS
        .iter()
        .filter(|command| queues || command.name != "queue")
        .filter_map(|command| {
            let description = match command.app {
                App::No => return None,
                App::Same => command.description,
                App::Text(text) => text,
            };
            Some(json!({
                "name": command.name,
                "description": description,
                "hint": command.argument.map(|argument| format!("<{argument}>")),
                "source": "vendetta",
            }))
        });
    let reset = resets.then(|| {
        json!({
            "name": "new",
            "description": "reset the conversation in the same process and chat; idle, without arguments",
            "hint": null,
            "source": "vendetta",
        })
    });
    let shadowed = |name: &str| {
        (resets && name == "new")
            || COMMANDS
                .iter()
                .any(|command| command.name == name || command.aliases.contains(&name))
    };
    let mut commands: Vec<Value> = agent
        .iter()
        .filter(|command| command["name"].as_str().is_some_and(|name| !shadowed(name)))
        .cloned()
        .chain(ours)
        .chain(reset)
        .collect();
    commands.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    commands
}

// Detection only: workers retain literal provider command routing. Master reset
// validates the normalized command and rejects arguments.
pub(super) fn new_command(text: &str) -> bool {
    text.split_whitespace().next() == Some("/new")
}

pub(super) fn help() -> String {
    let mut text = String::from("Agent messaging commands:\n");
    for command in COMMANDS {
        text.push_str(&format!(
            "/{}{} — {}\n",
            command.name,
            command
                .argument
                .map(|argument| format!(" <{argument}>"))
                .unwrap_or_default(),
            command.description
        ));
    }
    text.push_str("/new — In a live Telegram topic of an agent that resets from chat (worker or Master), resets the conversation in the same process and topic. Requires idle input with no arguments, native question or approval; uncertain resets are never repeated. Other agents keep their own /new.\n");
    text.push_str("\nUnknown slash commands are sent literally through normal guarded agent input. Send commands separately from media and replies. Text, voice and photos use normal input; native question, approval and identity guards remain active. Root messages require a unique configured Master. Provider approvals remain local. Ordinary exit and Telegram /stop preserve conversations; a new prompt can restore the exact saved conversation. Uncertain operations are never replayed.");
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(commands: &[Value]) -> Vec<(&str, &str)> {
        commands
            .iter()
            .map(|c| (c["name"].as_str().unwrap(), c["source"].as_str().unwrap()))
            .collect()
    }

    #[test]
    fn app_chats_offer_the_agents_commands_and_the_routers_own() {
        let agent = [
            json!({"name":"compact","description":"","hint":null,"source":"builtin"}),
            json!({"name":"status","description":"provider status","hint":null,"source":"builtin"}),
            json!({"name":"q","description":"","hint":null,"source":"user"}),
            json!({"name":"new","description":"start a new chat","hint":"[prompt]","source":"builtin"}),
            json!({"name":"session","description":"","hint":null,"source":"builtin"}),
            json!({"name":"context","description":"context grid","hint":null,"source":"builtin"}),
        ];
        let codex = app_commands(&["launch", "transcripts"], &agent);
        assert_eq!(
            names(&codex),
            [
                ("agents", "vendetta"),
                ("compact", "builtin"),
                ("delete", "vendetta"),
                ("help", "vendetta"),
                ("keep", "vendetta"),
                ("mute", "vendetta"),
                ("new", "builtin"),
                ("photo", "vendetta"),
                ("progress", "vendetta"),
                ("read", "vendetta"),
                ("status", "vendetta"),
                ("stop", "vendetta"),
                ("undelete", "vendetta"),
                ("unkeep", "vendetta"),
                ("unmute", "vendetta"),
                ("usage", "vendetta"),
            ]
        );
        let status = codex.iter().find(|c| c["name"] == "status").unwrap();
        assert_eq!(status["description"], "inspect the selected agent's state");
        assert!(status["hint"].is_null());
        let stop = codex.iter().find(|c| c["name"] == "stop").unwrap();
        assert!(!stop["description"].as_str().unwrap().contains("Telegram"));
        // A harness the worker does not list takes neither /queue nor this router's /new.
        let unknown = app_commands(&[] as &[&str], &agent);
        assert!(!unknown.iter().any(|c| c["name"] == "queue"));
        assert_eq!(names(&unknown), names(&codex));
        let omp = app_commands(&["queues_prompts", "resets_from_chat"], &agent);
        let queue = omp.iter().find(|c| c["name"] == "queue").unwrap();
        assert_eq!(queue["hint"], "<prompt>");
        let new = omp.iter().find(|c| c["name"] == "new").unwrap();
        assert_eq!(new["source"], "vendetta");
        assert_eq!(omp.iter().filter(|c| c["name"] == "new").count(), 1);
        // Every app command parses as this router's own, with its hint's argument.
        for command in &omp {
            let name = command["name"].as_str().unwrap();
            if command["source"] != "vendetta" || name == "new" {
                continue;
            }
            let text = match command["hint"].as_str() {
                Some(_) => format!("/{name} value"),
                None => format!("/{name}"),
            };
            assert!(
                matches!(parse(&text, None), Parsed::Slash { local: Some(local), .. } if local == name),
                "{name}"
            );
        }
        assert!(new_command("/new"));
    }
}
