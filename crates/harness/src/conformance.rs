//! What every harness must satisfy, run by each harness's own tests over
//! its fixtures: `conformance::run(&Its, &Fixtures { … })`.

use crate::{Harness, detect};
use crate::{Plugin, served::Served};
use serde_json::Value;
use vendetta_protocol::{Declaration, State};

/// What a harness's tests show it.
#[derive(Default)]
pub struct Fixtures<'a> {
    /// Process names and NUL-separated command lines that are its agents.
    pub agents: &'a [(&'a str, &'a [u8])],
    /// Ones that are not: its services, other programs, prompts naming it.
    pub not_agents: &'a [(&'a str, &'a [u8])],
    /// Hook events and their input, with the state each records, or none
    /// for an event it ignores.
    pub hook_events: &'a [(&'a str, Value, Option<State>)],
    /// Pane titles as `(terminal, conversation, project, cwd)` and the
    /// agent's title its declared rule makes of each.
    pub pane_titles: &'a [PaneTitleCase<'a>],
}

/// A pane's title, the conversation's own, the project and working
/// directory, and the agent's title they make.
pub type PaneTitleCase<'a> = (&'a str, Option<&'a str>, &'a str, &'a str, &'a str);

/// Panics, naming the rule, where `plugin` breaks the contract.
pub fn run(plugin: &'static dyn Plugin, fixtures: &Fixtures<'_>) {
    let declaration = plugin.declaration();
    let id = declaration.id.clone();
    if let Err(error) = crate::check(&declaration) {
        panic!("{id}'s declaration is refused: {error:#}");
    }
    let declared: Declaration = serde_json::from_str(&crate::declare(plugin).unwrap()).unwrap();
    assert_eq!(
        declared, declaration,
        "{id}'s declaration must survive JSON"
    );
    assert_eq!(
        Served::new(plugin).hello().unwrap().id,
        id,
        "{id} must answer hello as itself"
    );

    let detect = &declaration.detect;
    assert!(
        !detect.names.is_empty() || !detect.scripts.is_empty() || !detect.python_modules.is_empty(),
        "{id} must declare how its agents are told apart"
    );
    for (name, command_line) in fixtures.agents {
        assert!(
            detect::identifies(detect, name, command_line),
            "{id} must identify {name} {}",
            String::from_utf8_lossy(command_line)
        );
    }
    for (name, command_line) in fixtures.not_agents {
        assert!(
            !detect::identifies(detect, name, command_line),
            "{id} must not identify {name} {}",
            String::from_utf8_lossy(command_line)
        );
    }

    if let Some(settings) = plugin.hook_settings() {
        assert!(!settings.events.is_empty(), "{id}'s hooks run on no event");
        assert!(
            !settings.file.is_empty() && !settings.folder.is_empty(),
            "{id}'s hook settings name no file"
        );
        let handler = (settings.handler)("'/bin/x' hook");
        assert!(
            handler.to_string().contains("/bin/x"),
            "{id}'s hook handler must run the command it is given"
        );
    }
    for (event, input, state) in fixtures.hook_events {
        assert_eq!(
            plugin.hook_status(event, input).map(|status| status.state),
            *state,
            "{id}'s hook event {event}"
        );
    }

    for (terminal, conversation, project, cwd, expected) in fixtures.pane_titles {
        let title = declaration
            .pane_title
            .apply(terminal, *conversation, project, cwd);
        assert_eq!(&title, expected, "{id}'s pane title of {terminal:?}");
    }

    if declaration.has(vendetta_protocol::Capability::Completes) {
        let prompt = "Say yes.";
        let command = Served::new(plugin)
            .complete_command(&crate::wire::CompleteRequest {
                prompt: prompt.into(),
                effort: Some("low".into()),
                model: None,
                program: Vec::new(),
            })
            .unwrap_or_else(|error| {
                panic!("{id} declares completes but gives no command: {error:#}")
            });
        assert!(
            command.stdin.as_deref() == Some(prompt)
                || command.argv.iter().any(|arg| arg.contains(prompt)),
            "{id}'s complete_command must carry the prompt"
        );
    }

    if declaration.has(vendetta_protocol::Capability::Talks) {
        let system = "Answer in one short sentence.";
        let command = Served::new(plugin)
            .talk_command(&crate::wire::TalkRequest {
                system: system.into(),
                effort: Some("low".into()),
                model: None,
                ..Default::default()
            })
            .unwrap_or_else(|error| panic!("{id} declares talks but gives no command: {error:#}"));
        assert!(
            command.argv.iter().any(|arg| arg.contains(system)),
            "{id}'s talk_command must carry the instructions"
        );
    }

    if let Some(extension) = plugin.extension().unwrap() {
        assert!(!extension.files.is_empty(), "{id}'s extension has no files");
        assert!(
            !extension.next.is_empty(),
            "{id}'s extension says nothing to do next"
        );
        for file in &extension.files {
            assert!(
                file.path.is_absolute() && !file.contents.is_empty(),
                "{id}'s extension file {} must be absolute and not empty",
                file.path.display()
            );
        }
    }
}
