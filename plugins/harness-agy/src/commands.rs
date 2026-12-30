//! agy's built-ins that run from a message, as its `/` list names them
//! (agy 1.5.26). Those that open a panel or a picker (`/config`, `/resume`,
//! `/permissions`, `/mcp`) stay the terminal's. Without a terminal its server
//! says what it takes ([`reported`]).

use vendetta_harness::Command;
use vendetta_harness::wire::Reported;

const BUILTINS: &[(&str, &str, Option<&str>)] = &[
    (
        "add-dir",
        "Add a directory to the workspace",
        Some("<path>"),
    ),
    (
        "btw",
        "Ask a side question without interrupting the current task",
        Some("<question>"),
    ),
    (
        "compact",
        "Compact the conversation now (summarize history to free up the context window)",
        None,
    ),
    (
        "codesearch",
        "Search code in the workspace",
        Some("<query>"),
    ),
    (
        "effort",
        "Set the reasoning effort",
        Some("<low|medium|high|xhigh|max>"),
    ),
    (
        "goal",
        "Run until the specified goal is completely finished",
        Some("<goal>"),
    ),
    (
        "model",
        "Set a model, or run a single prompt on another model",
        Some("<model>"),
    ),
    (
        "plan",
        "Plan carefully before executing a task",
        Some("<task>"),
    ),
    ("rename", "Rename the current conversation", Some("<name>")),
    (
        "schedule",
        "Run an instruction on a recurring schedule or as a one-time timer",
        Some("<instruction>"),
    ),
];

pub(crate) fn list() -> Vec<Command> {
    BUILTINS
        .iter()
        .map(|(name, description, hint)| Command {
            name: (*name).into(),
            description: (*description).into(),
            hint: hint.map(Into::into),
            source: "builtin".into(),
        })
        .collect()
}

/// What agy's server said it takes, with `/model` and `/effort`, which its keeper answers.
pub(crate) fn reported(reported: Vec<Reported>) -> Vec<Command> {
    let own = list().into_iter();
    let own = own.filter(|command| matches!(command.name.as_str(), "effort" | "model"));
    let hint = |name: &str| {
        let known = BUILTINS.iter().find(|(known, ..)| *known == name);
        known.and_then(|(_, _, hint)| hint.map(str::to_owned))
    };
    let said = reported.into_iter().map(|command| Command {
        hint: hint(&command.name),
        name: command.name,
        description: command.description,
        source: command.source,
    });
    own.chain(said).collect()
}
