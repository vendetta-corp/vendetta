use std::borrow::Cow;

struct Command {
    name: &'static str,
    aliases: &'static [&'static str],
    argument: Option<&'static str>,
    description: &'static str,
}

const COMMANDS: &[Command] = &[
    Command {
        name: "session",
        aliases: &[],
        argument: None,
        description: "create a separate OMP session with fixed launch capabilities",
    },
    Command {
        name: "agents",
        aliases: &[],
        argument: None,
        description: "list live agents and providers",
    },
    Command {
        name: "help",
        aliases: &[],
        argument: None,
        description: "show this menu",
    },
    Command {
        name: "status",
        aliases: &[],
        argument: None,
        description: "inspect the selected agent's state",
    },
    Command {
        name: "todo",
        aliases: &[],
        argument: None,
        description: "read the full authoritative plan in this exact agent topic",
    },
    Command {
        name: "read",
        aliases: &[],
        argument: None,
        description: "read an untrusted terminal snapshot",
    },
    Command {
        name: "photo",
        aliases: &[],
        argument: Some("path"),
        description: "send an exact local image file",
    },
    Command {
        name: "queue",
        aliases: &["q"],
        argument: Some("prompt"),
        description: "native OMP queueing in a live OMP topic (/q alias)",
    },
    Command {
        name: "transcribe",
        aliases: &[],
        argument: None,
        description: "speak the latest fully delivered exact final using configured subscription speech",
    },
    Command {
        name: "stop",
        aliases: &[],
        argument: None,
        description: "Telegram: terminate the exact agent, preserving conversation/topic; Discord: interrupt",
    },
    Command {
        name: "delete",
        aliases: &[],
        argument: None,
        description: "confirm deletion of this exact agent and its topic",
    },
];

pub(super) enum Parsed<'a> {
    Plain,
    OtherBot,
    Invalid(String),
    Slash {
        local: Option<&'static str>,
        text: Cow<'a, str>,
        arguments: &'a str,
    },
}

pub(super) fn parse<'a>(text: &'a str, bot: Option<&str>) -> Parsed<'a> {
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
    text.push_str("/new — In a live Telegram OMP topic (worker or Master), resets the conversation in the same process and topic. Requires idle input with no arguments, native question or approval; uncertain resets are never repeated. Other providers retain their native command behavior.\n");
    text.push_str("\nUnknown slash commands are sent literally through normal guarded agent input. Send commands separately from media and replies. Text, voice and photos use normal input; native questions, approvals, identity and uncertain-delivery guards remain active. Root messages require a unique configured Master. Provider approvals remain local. Ordinary exit and Telegram /stop preserve conversations; a new prompt can restore the exact saved conversation. Uncertain operations are never replayed.");
    text
}
