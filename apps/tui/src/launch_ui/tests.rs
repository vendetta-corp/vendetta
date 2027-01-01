//! Tests for the chooser launch dialog and session profile selection.

use super::*;
use crossterm::event::KeyModifiers;

#[test]
fn profiles_follow_provider_and_always_offer_inheritance() {
    let omp: Profile =
        serde_json::from_value(serde_json::json!({"name": "omp-reader", "provider": "omp"}))
            .unwrap();
    let claude: Profile =
        serde_json::from_value(serde_json::json!({"name": "claude-reader", "provider": "claude"}))
            .unwrap();
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![omp, claude]);
    dialog.seed_provider("claude");
    assert_eq!(dialog.profiles().count(), 1);
    assert!(dialog.arguments().unwrap().get("session_profile").is_none());
    dialog.profile = 1;
    let args = dialog.arguments().unwrap();
    assert_eq!(args["provider"], "claude");
    assert_eq!(args["session_profile"]["name"], "claude-reader");
    assert_eq!(args["session_profile"]["provider"], "claude");
    dialog.seed_provider("omp");
    assert_eq!(dialog.profile, 0);
    assert!(dialog.arguments().unwrap().get("session_profile").is_none());
    dialog.profile = 1;
    assert_eq!(
        dialog.arguments().unwrap()["session_profile"]["name"],
        "omp-reader"
    );
    dialog.seed_provider("codex");
    assert_eq!(dialog.profiles().count(), 0);
    dialog.profile = 1;
    assert!(dialog.arguments().is_err());
}
#[test]
fn terminal_launches_take_their_project_from_cwd() {
    let mut dialog = Dialog::new(String::new(), "/tmp".into(), vec![]).in_window();
    dialog.field = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Project)
        .unwrap();
    dialog.paste("ignored");
    assert_eq!(dialog.project, "");
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "cwd": "/tmp", "place": "host", "placement": "terminal",
            "model": "opus", "effort": "medium"})
    );
    assert!(
        Dialog::new(String::new(), "/tmp".into(), vec![])
            .arguments()
            .is_err()
    );
}

#[test]
fn invalid_input_cannot_reach_launch_confirmation() {
    let keys = Keys::default();
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let mut dialog = Dialog::new("project".into(), "relative".into(), vec![]);
    dialog.key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
        &keys,
        terminals,
    );
    assert!(!dialog.confirming() && !dialog.dispatched && dialog.receiver.is_none());
    assert_eq!(dialog.error, "Give the folder's full path, starting with /");
    dialog.cwd = "/nonexistent-vendetta-folder".into();
    dialog.key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
        &keys,
        terminals,
    );
    assert!(!dialog.confirming() && !dialog.dispatched && dialog.receiver.is_none());
    assert_eq!(
        dialog.error,
        "/nonexistent-vendetta-folder is not an existing folder"
    );
    dialog.cwd = "/tmp".into();
    dialog.project = "  ".into();
    dialog.key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
        &keys,
        terminals,
    );
    assert!(!dialog.confirming() && !dialog.dispatched && dialog.receiver.is_none());
    assert_eq!(
        dialog.error,
        "Enter a project name, or clear the folder to start a chat"
    );
}

#[test]
fn no_project_and_no_folder_starts_a_chat() {
    let mut dialog = Dialog::new(String::new(), String::new(), vec![]);
    dialog.seed_provider("claude");
    let args = dialog.arguments().unwrap();
    assert!(
        args.get("project").is_none() && args.get("cwd").is_none(),
        "{args}"
    );
    let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(screen.contains("a new folder in Chats"), "{screen}");
    // A folder alone is a project's: it needs its name.
    dialog.cwd = "/tmp".into();
    assert!(dialog.arguments().is_err());
    // A new terminal window always takes a folder.
    let terminal = Dialog::new(String::new(), String::new(), vec![]).in_window();
    assert!(terminal.arguments().is_err());
}

#[test]
fn model_and_effort_follow_the_provider() {
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
    dialog.seed_provider("claude");
    // No place says what it starts with: the first model and its effort, sent by name.
    let args = dialog.arguments().unwrap();
    assert_eq!([&args["model"], &args["effort"]], ["opus", "medium"]);
    // Suggestions cycle from there, both ways.
    dialog.field = at(&dialog, Input::Model);
    // A suggested model shows by its name; the launch takes its id.
    let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(screen.contains("Opus (latest)"), "{screen}");
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.model, "sonnet");
    assert_eq!(dialog.arguments().unwrap()["model"], "sonnet");
    press(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.model, "");
    press(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.model, "haiku");
    // Any other model may be typed.
    press(&mut dialog, KeyCode::Backspace);
    assert_eq!(dialog.model, "haik");
    dialog.model.clear();
    dialog.paste("-x");
    assert!(dialog.arguments().is_err());
    dialog.model = "claude-fable-5-1".into();
    assert!(rendered(|frame| dialog.draw(frame, &Keys::default())).contains("claude-fable-5-1"));
    dialog.field = at(&dialog, Input::Effort);
    press(&mut dialog, KeyCode::Right);
    let args = dialog.arguments().unwrap();
    assert_eq!(
        (&args["model"], &args["effort"]),
        (&"claude-fable-5-1".into(), &"high".into())
    );
    // Another provider keeps an effort it has, never the model.
    dialog.field = 0;
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.provider, "opencode");
    assert!(!dialog.inputs().contains(&Input::Effort));
    assert!(dialog.arguments().unwrap().get("effort").is_none());
    assert_eq!(dialog.model, "");
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.provider, "codex");
    let args = dialog.arguments().unwrap();
    assert_eq!([&args["model"], &args["effort"]], ["gpt", "medium"]);
    dialog.seed_provider("omp");
    dialog.effort = "high".into();
    dialog.field = 0;
    press(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.arguments().unwrap()["effort"], "high");
    // A profile that names its model leaves Model on the default.
    let profile: Profile = serde_json::from_value(
        serde_json::json!({"name": "fast", "model": "haiku", "provider": "claude"}),
    )
    .unwrap();
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![profile]);
    dialog.seed_provider("claude");
    dialog.profile = 1;
    dialog.model = "opus".into();
    assert!(dialog.arguments().is_err());
}

/// The worker says what Claude starts with here, and what each model takes.
#[test]
fn the_model_and_effort_it_starts_with_are_chosen_from_the_start() {
    crate::launch_options::tests::placed(serde_json::json!({
        "providers": [{"provider": "claude", "models": [
            {"id": "haiku", "name": "Haiku", "efforts": []},
            {"id": "opus", "name": "Opus 5.5", "efforts": ["low", "medium", "high"]},
            {"id": "fable", "name": "Fable 5", "efforts": ["low", "high", "max"]},
        ]}],
        "defaults": {"host": {"claude": [
            {"model": "opus", "effort": "medium", "efforts": {"fable": "high"}},
        ]}},
    }));
    let profile: Profile = serde_json::from_value(
        serde_json::json!({"name": "fast", "model": "haiku", "provider": "claude"}),
    )
    .unwrap();
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![profile]);
    dialog.seed_provider("claude");
    let shows = |dialog: &Dialog, field: &str, value: &str| {
        let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
        let mut rows = screen.lines();
        let row = rows.find(|row| row.contains(field)).unwrap_or_default();
        assert!(row.contains(value), "{field} is not {value}: {screen}");
    };
    shows(&dialog, "Model  ", "Opus 5.5");
    shows(&dialog, "Effort  ", "medium");
    // Untouched, what it shows is sent.
    let args = dialog.arguments().unwrap();
    assert_eq!([&args["model"], &args["effort"]], ["opus", "medium"]);
    // Its keys go on from there, and back on it nothing is picked.
    dialog.field = at(&dialog, Input::Effort);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.arguments().unwrap()["effort"], "high");
    press(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.effort, "");
    // Another model starts at its own effort, and takes its own.
    dialog.field = at(&dialog, Input::Model);
    press(&mut dialog, KeyCode::Right);
    shows(&dialog, "Model  ", "Fable 5");
    shows(&dialog, "Effort  ", "high");
    dialog.field = at(&dialog, Input::Effort);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.effort, "max");
    // Back on the first, which has no such effort, its own is sent.
    dialog.field = at(&dialog, Input::Model);
    press(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.model, "");
    shows(&dialog, "Effort  ", "medium");
    assert_eq!(dialog.arguments().unwrap()["effort"], "medium");
    // One that takes no effort shows none.
    press(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.model, "haiku");
    assert!(!dialog.inputs().contains(&Input::Effort));
    // A profile's model is the one it starts with.
    press(&mut dialog, KeyCode::Right);
    dialog.profile = 1;
    dialog.field = 0;
    shows(&dialog, "Model  ", "Haiku");
    assert!(!dialog.inputs().contains(&Input::Effort));
    let args = dialog.arguments().unwrap();
    assert!(args.get("model").is_none() && args.get("effort").is_none());
}

fn at(dialog: &Dialog, wanted: Input) -> usize {
    dialog
        .inputs()
        .iter()
        .position(|input| *input == wanted)
        .unwrap_or_else(|| panic!("no {wanted:?}"))
}

fn press(dialog: &mut Dialog, code: KeyCode) -> bool {
    dialog.key(
        KeyEvent::new(code, KeyModifiers::empty()),
        &Keys::default(),
        &crate::terminal::tests::terminals("/unused".into()),
    )
}

#[test]
fn the_type_choice_starts_a_manager_with_an_optional_request() {
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
    // An ordinary launch's fields keep their places; the type follows them.
    assert_eq!(dialog.input(), Input::Provider);
    let typed = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Type);
    assert_eq!(typed, Some(6));
    assert!(!dialog.inputs().contains(&Input::Request));
    assert!(dialog.arguments().unwrap().get("manager").is_none());
    dialog.field = 6;
    press(&mut dialog, KeyCode::Right);
    assert!(dialog.manager());
    assert_eq!(dialog.inputs().last(), Some(&Input::Request));
    // No request, no task; a manager may start with no members.
    let args = dialog.arguments().unwrap();
    assert_eq!(args["manager"], true);
    assert!(args.get("task").is_none() && args.get("members").is_none());
    dialog.field = dialog.inputs().len() - 1;
    for c in "Plan".chars() {
        press(&mut dialog, KeyCode::Char(c));
    }
    dialog.paste(" the\r\nrelease\u{7}");
    assert_eq!(dialog.task, "Plan the\nrelease ");
    assert_eq!(dialog.arguments().unwrap()["task"], "Plan the\nrelease");
    // Back to an ordinary agent: the request stays unsent.
    dialog.field = 6;
    press(&mut dialog, KeyCode::Left);
    assert!(!dialog.manager());
    let args = dialog.arguments().unwrap();
    assert!(args.get("manager").is_none() && args.get("task").is_none());
}

#[test]
fn a_group_is_offered_where_chats_makes_one_and_asks_nothing_else_here() {
    let types = |window: bool, offers: bool| {
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
        dialog.seed_provider("claude");
        (dialog.window, dialog.offers_group) = (window, offers);
        dialog.field = at(&dialog, Input::Type);
        let mut seen = Vec::new();
        for _ in 0..3 {
            press(&mut dialog, KeyCode::Right);
            seen.push(match (dialog.manager(), dialog.group) {
                (true, false) => "manager",
                (false, true) => "group",
                _ => "agent",
            });
        }
        seen
    };
    assert_eq!(types(false, false), ["manager", "agent", "manager"]);
    assert_eq!(types(false, true), ["manager", "group", "agent"]);
    assert_eq!(types(true, true), ["group", "agent", "group"]);

    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
    dialog.seed_provider("claude");
    dialog.offers_group = true;
    dialog.field = at(&dialog, Input::Type);
    press(&mut dialog, KeyCode::Left);
    assert!(dialog.group);
    assert_eq!(dialog.inputs(), [Input::Type]);
    // Back to an agent, on the same field.
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.inputs()[dialog.field], Input::Type);
}

#[test]
fn a_new_manager_takes_its_teams_model_and_effort() {
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
    dialog.seed_provider("claude");
    // An agent has no team.
    assert!(!dialog.inputs().contains(&Input::TeamModel));
    dialog.field = at(&dialog, Input::Type);
    press(&mut dialog, KeyCode::Right);
    assert!(dialog.manager());
    let type_at = at(&dialog, Input::Type);
    assert_eq!(
        dialog.inputs()[type_at..],
        [
            Input::Type,
            Input::TeamModel,
            Input::TeamEffort,
            Input::Request
        ]
    );
    // Left to the config, nothing is sent.
    assert!(dialog.arguments().unwrap().get("team").is_none());
    // The model cycles the suggestions or is typed; the effort cycles.
    dialog.field = at(&dialog, Input::TeamModel);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.team_model, "opus");
    assert_eq!(dialog.model, "", "the manager's own model moved");
    assert_eq!(
        dialog.arguments().unwrap()["team"],
        serde_json::json!({"claude": {"model": "opus"}})
    );
    press(&mut dialog, KeyCode::Backspace);
    press(&mut dialog, KeyCode::Char('x'));
    dialog.field = at(&dialog, Input::TeamEffort);
    press(&mut dialog, KeyCode::Left);
    assert_eq!(
        dialog.arguments().unwrap()["team"],
        serde_json::json!({"claude": {"model": "opux", "effort": "max"}})
    );
    assert_eq!(dialog.arguments().unwrap()["effort"], "medium");
    dialog.team_model = "-x".into();
    assert!(
        dialog
            .arguments()
            .unwrap_err()
            .to_string()
            .starts_with("Team model:")
    );
    dialog.team_model.clear();
    // Only the effort.
    assert_eq!(
        dialog.arguments().unwrap()["team"],
        serde_json::json!({"claude": {"effort": "max"}})
    );
    // Another provider keeps an effort it has, never the model.
    dialog.team_model = "opus".into();
    dialog.field = 0;
    press(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.provider, "omp");
    assert_eq!(dialog.team_model, "");
    assert_eq!(
        dialog.arguments().unwrap()["team"],
        serde_json::json!({"omp": {"effort": "max"}})
    );
    // A provider that lists no model hides both.
    dialog.seed_provider("opencode");
    assert!(!dialog.inputs().contains(&Input::TeamModel));
    assert!(!dialog.inputs().contains(&Input::TeamEffort));
    assert!(dialog.arguments().unwrap().get("team").is_none());
    // Back to an agent: the team stays unsent.
    dialog.team_model = "big".into();
    dialog.field = at(&dialog, Input::Type);
    press(&mut dialog, KeyCode::Left);
    assert!(!dialog.inputs().contains(&Input::TeamModel));
    assert!(dialog.arguments().unwrap().get("team").is_none());
    // A terminal window starts no manager, so asks no team.
    let mut window = Dialog::new(String::new(), "/tmp".into(), vec![]).in_window();
    window.manager = true;
    assert!(!window.inputs().contains(&Input::TeamModel));
    assert_eq!(team_default("high"), "Default (high)");
}

#[test]
fn a_new_managers_team_fields_render_after_its_type() {
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
    dialog.seed_provider("claude");
    dialog.manager = true;
    let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
    let line = |label: &str| {
        screen
            .lines()
            .position(|line| line.contains(label))
            .unwrap_or_else(|| panic!("no {label}: {screen}"))
    };
    assert!(line("Type") < line("Team model"));
    assert!(line("Team model") < line("Team effort"));
    assert!(line("Team effort") < line("Request"));
    assert!(
        screen
            .lines()
            .nth(line("Team effort"))
            .unwrap()
            .contains("Default")
    );
}

fn rendered(draw: impl FnOnce(&mut Frame)) -> String {
    crate::test_support::screen(100, 40, draw)
}

fn press_team(dialog: &mut TeamDialog, code: KeyCode) -> bool {
    dialog.key(
        KeyEvent::new(code, KeyModifiers::empty()),
        &Keys::default(),
        &crate::terminal::tests::terminals("/unused".into()),
    )
}

#[test]
fn a_managers_team_dialog_shows_and_saves_each_providers_choice() {
    let mut dialog = TeamDialog::new("k-1".into(), "Lead".into(), "shop".into());
    // The configured default provider first.
    assert_eq!(dialog.provider(), crate::launch_options::default_provider());
    assert_eq!(dialog.provider(), "claude");
    // Nothing changes or saves before the team is read.
    press_team(&mut dialog, KeyCode::Right);
    press_team(&mut dialog, KeyCode::Enter);
    assert!(!dialog.busy() && dialog.provider() == "claude");
    assert!(rendered(|frame| dialog.draw(frame, &Keys::default())).contains("…"));
    dialog.take_choices(serde_json::json!({
        "claude": {"model": "opus", "effort": "high"},
        "omp": {"effort": "low"},
    }));
    assert_eq!(
        (dialog.model.as_str(), dialog.effort.as_str()),
        ("opus", "high")
    );
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"manager": "k-1", "provider": "claude", "model": "opus", "effort": "high"})
    );
    // Another provider shows its own choice; one with none, the defaults.
    press_team(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.provider(), "omp");
    assert_eq!((dialog.model.as_str(), dialog.effort.as_str()), ("", "low"));
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"manager": "k-1", "provider": "omp", "effort": "low"})
    );
    press_team(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.provider(), "codex");
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"manager": "k-1", "provider": "codex"})
    );
    // OpenCode takes no effort, so shows none.
    press_team(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.provider(), "opencode");
    assert!(!dialog.inputs().contains(&TeamInput::Effort));
    let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(!screen.contains("Effort"), "{screen}");
    // Back on Claude: the model is typed, the effort cycled to default.
    press_team(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.provider(), "claude");
    press_team(&mut dialog, KeyCode::Tab);
    press_team(&mut dialog, KeyCode::Backspace);
    press_team(&mut dialog, KeyCode::Char('x'));
    dialog.paste("-y");
    assert_eq!(dialog.model, "opux-y");
    press_team(&mut dialog, KeyCode::Tab);
    for _ in 0..3 {
        press_team(&mut dialog, KeyCode::Left);
    }
    assert_eq!(dialog.effort, "");
    let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(screen.contains("Default"), "{screen}");
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"manager": "k-1", "provider": "claude", "model": "opux-y"})
    );
    // A refusal keeps the dialog and its values; nothing cancels a save.
    let (sender, receiver) = mpsc::channel();
    dialog.saving = Some(receiver);
    assert!(!press_team(&mut dialog, KeyCode::Esc));
    sender
        .send(Err("claude's effort is one of low".into()))
        .unwrap();
    assert_eq!(dialog.outcome(), None);
    assert!(!dialog.busy());
    assert_eq!(dialog.error, "Not saved: claude's effort is one of low");
    assert_eq!(dialog.model, "opux-y");
    let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(screen.contains("Not saved"), "{screen}");
    // A save closes it with what the provider's agents now run on.
    let (sender, receiver) = mpsc::channel();
    dialog.saving = Some(receiver);
    sender
        .send(Ok(
            serde_json::json!({"manager": "k-1", "choices": {"claude": {"model": "opux-y"}}}),
        ))
        .unwrap();
    assert_eq!(
        dialog.outcome().as_deref(),
        Some("Lead's new Claude agents run on model opux-y, effort default (medium).")
    );
    // A model that is no word is refused before anything is sent.
    dialog.model = "two words".into();
    press_team(&mut dialog, KeyCode::Enter);
    assert!(!dialog.busy());
    assert_eq!(dialog.error, "A model name is one word.");
    assert!(press_team(&mut dialog, KeyCode::Esc));
}

#[test]
fn tagged_agents_fix_the_type_and_a_terminal_cannot_start_a_manager() {
    let members = vec![
        Member {
            key: "omp:one".into(),
            name: "One".into(),
        },
        Member {
            key: "codex:two".into(),
            name: "Two".into(),
        },
    ];
    let dialog = Dialog::new("project".into(), "/tmp".into(), vec![]).managing(members);
    assert_eq!(dialog.input(), Input::Provider);
    assert!(!dialog.inputs().contains(&Input::Type));
    assert_eq!(
        dialog.arguments().unwrap()["members"],
        serde_json::json!(["omp:one", "codex:two"])
    );
    let mut window = Dialog::new(String::new(), "/tmp".into(), vec![]).in_window();
    window.field = 6;
    press(&mut window, KeyCode::Right);
    assert!(!window.manager());
    assert!(
        window.error.contains("cannot start one"),
        "{}",
        window.error
    );
    window.manager = true;
    assert!(window.arguments().is_err());
}

#[test]
fn a_shared_project_launch_names_its_sharer_and_opens_nothing_here() {
    let mut dialog =
        Dialog::new(String::new(), String::new(), Vec::new()).in_shared(SharedProject {
            person: "georgi".into(),
            project: "groceries".into(),
            by: "Georgi".into(),
            gone: None,
        });
    dialog.seed_provider("claude");
    assert!(!dialog.inputs().contains(&Input::Folder));
    let arguments = dialog.arguments().unwrap();
    assert_eq!(arguments["person"], "georgi");
    assert_eq!(arguments["project"], "groceries");
    assert_eq!(arguments["provider"], "claude");
    assert!(arguments.get("cwd").is_none());
    let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(screen.contains("groceries · Georgi's sandbox"), "{screen}");
    let started = launched(
        &serde_json::json!({"sandbox": {"name": "groceries"},
                "process_key": "k", "shared": {"person": "georgi"}}),
        |_| panic!("nothing of another person's opens here"),
    )
    .unwrap();
    assert!(started.target.is_none());
    assert!(started.warning.unwrap().contains("sharer's sandbox"));
}

#[test]
fn a_sandbox_agent_opens_through_its_attach_pane_never_its_own_receipt() {
    let receipt = serde_json::json!({
        "sandbox": {"name": "g", "state": "running", "target": "$9:@9.%9", "pane": "%9"},
        "process_key": "vendetta:machine:v1/1:g/5:inner",
        "server_key": "host,1",
        "target": "$1:@2.%41",
        "pane": "%41",
    });
    let mut asked = None;
    let opened = launched(&receipt, |key| {
        asked = Some(key.to_owned());
        Ok(crate::terminal::TerminalRef::new(
            "host,1".into(),
            "$1:@2.%3".into(),
        ))
    })
    .unwrap();
    assert_eq!(asked.as_deref(), Some("vendetta:machine:v1/1:g/5:inner"));
    assert_eq!(
        opened.target,
        Some(LaunchedTarget::Pane(crate::terminal::TerminalRef::new(
            "host,1".into(),
            "$1:@2.%3".into(),
        )))
    );

    // Opening refused, it says so and opens nothing; a host launch never asks the sandbox.
    let refused = launched(
        &serde_json::json!({"sandbox": {"name": "g"}, "process_key": "k"}),
        |_| anyhow::bail!("sandbox_unreachable: The sandbox g is not answering."),
    )
    .unwrap();
    assert!(refused.target.is_none());
    let warning = refused.warning.unwrap();
    assert!(
        warning.ends_with(": The sandbox g is not answering."),
        "{warning}"
    );
    let host = launched(
        &serde_json::json!({"server_key": "host,1", "target": "$1:@1.%1"}),
        |_| panic!("a host agent is never a sandbox's"),
    )
    .unwrap();
    assert_eq!(
        host.target,
        Some(LaunchedTarget::Pane(crate::terminal::TerminalRef::new(
            "host,1".into(),
            "$1:@1.%1".into(),
        )))
    );
    assert_eq!(host.on, None);
}

/// Another computer's pane is not here, whatever has its number: the notice
/// names the computer.
#[test]
fn an_agent_on_another_computer_says_where_it_started() {
    let own = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let key = vendetta_protocol::worker_key("00112233aabbccdd", &own).unwrap();
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
    let (sender, receiver) = mpsc::channel();
    dialog.set_pending_for_test(receiver);
    let receipt = serde_json::json!({"place": "desk", "process_key": key,
        "server_key": "host,1", "target": "$1:@1.%1"});
    let started = launched(&receipt, |_| panic!("no sandbox's"));
    sender.send(Ok(started.unwrap())).unwrap();
    assert!(matches!(dialog.outcome(), Some(Ok(None))));
    assert_eq!(dialog.started_on(), Some("desk"));
    assert!(!dialog.warned());
}

#[test]
fn a_manager_without_its_brief_says_so_and_never_launches_again() {
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]).managing(vec![]);
    let (sender, receiver) = mpsc::channel();
    dialog.set_pending_for_test(receiver);
    sender
        .send(Ok(Launched {
            target: Some(LaunchedTarget::Pane(crate::terminal::TerminalRef::new(
                "test,1".into(),
                "$1:@1.%1".into(),
            ))),
            warning: Some(
                "The manager started, but it did not take its brief: The manager is not running."
                    .into(),
            ),
            on: None,
        }))
        .unwrap();
    assert!(matches!(dialog.outcome(), Some(Ok(Some(_)))));
    assert!(dialog.warned());
    assert!(dialog.warning.contains("The manager is not running"));
    assert!(!press(&mut dialog, KeyCode::Enter));
    assert!(!dialog.busy());
    assert!(press(&mut dialog, KeyCode::Esc));
}

#[test]
fn cancelled_review_and_uncertain_result_do_not_dispatch() {
    let keys = Keys::default();
    let terminals = &crate::terminal::tests::terminals("/unused".into());
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
    assert!(!dialog.key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
        &keys,
        terminals
    ));
    assert!(dialog.confirming() && !dialog.dispatched);
    assert!(dialog.key(
        KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()),
        &keys,
        terminals
    ));
    dialog.dispatched = true;
    dialog.reviewed = None;
    assert!(!dialog.key(
        KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
        &keys,
        terminals
    ));
    assert!(dialog.receiver.is_none());
}

#[test]
fn a_pages_draft_is_a_new_agents_first_message() {
    let draft = "Issue #12 in me/app: Crash\nhttps://git.example.dev/me/app/issues/12\n\n";
    let mut dialog = Dialog::new("app".into(), "/tmp".into(), vec![]).with_draft(draft.into());
    // The first message is asked, focused, the draft in it to finish.
    assert_eq!(dialog.input(), Input::Request);
    for c in "fix it".chars() {
        press(&mut dialog, KeyCode::Char(c));
    }
    let args = dialog.arguments().unwrap();
    assert_eq!(
        args["prompt"],
        "Issue #12 in me/app: Crash\nhttps://git.example.dev/me/app/issues/12\n\nfix it"
    );
    assert!(args.get("task").is_none() && args.get("manager").is_none());
    let shown = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(shown.contains("First message"), "{shown}");
    // As a manager, the same words are its request.
    let typed = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Type);
    dialog.field = typed.unwrap();
    press(&mut dialog, KeyCode::Right);
    let args = dialog.arguments().unwrap();
    assert!(args["task"].as_str().unwrap().ends_with("fix it"));
    assert!(args.get("prompt").is_none());
    // Without a draft, an agent's launch asks no first message.
    let plain = Dialog::new("app".into(), "/tmp".into(), vec![]);
    assert!(!plain.inputs().contains(&Input::Request));
    // A terminal window's launch takes none.
    let window = Dialog::new(String::new(), "/tmp".into(), vec![])
        .in_window()
        .with_draft(draft.into());
    assert!(!window.inputs().contains(&Input::Request));
    assert!(window.arguments().unwrap().get("prompt").is_none());
}

#[test]
fn a_first_message_not_sent_is_said() {
    let launched = launched(
        &serde_json::json!({"target": "$1:@1.%1", "server_key": "k",
            "prompted": false, "prompt_error": "it never took input"}),
        |_| unreachable!(),
    )
    .unwrap();
    assert!(
        launched
            .warning
            .unwrap()
            .contains("your first message was not sent: it never took input")
    );
}

/// A project with a checkout here, a clonable lab, and a Mac its remote does
/// not answer from, defaulting to the lab.
fn placed_projects() -> Vec<ListedProject> {
    serde_json::from_value(serde_json::json!([
        {"id": "chats", "name": "Chats", "chats": true,
         "places": [{"place": "host", "os": "linux"}]},
        {"id": "git:https://git.example.dev/u/repo", "name": "repo", "default_place": "lab",
         "checkouts": [{"place": "host", "path": "/tmp"}],
         "places": [
            {"place": "host", "os": "linux", "checkout": "/tmp"},
            {"place": "lab", "os": "linux", "tags": ["gpu", "fast"], "clonable": true},
            {"place": "mac", "os": "macos",
             "reason": "project_unreachable: git.example.dev did not answer"}]}
    ]))
    .unwrap()
}

/// A default its places do not list (a sandbox running another project, as
/// the owner's had on 2026-12-13) never runs: the first place listed does.
#[test]
fn a_default_the_places_do_not_list_starts_on_the_first() {
    let mut projects = placed_projects();
    projects[1].record.default_place = "company".into();
    let dialog = Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(projects);
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "git:https://git.example.dev/u/repo",
            "place": "host", "model": "opus", "effort": "medium"})
    );
}

/// Several computers: Auto first, and where a launch starts unless the owner
/// set the project's place, or typed a folder, which is here.
#[test]
fn auto_is_the_place_unless_the_owner_set_one_or_typed_a_folder() {
    let id = "git:https://git.example.dev/u/repo";
    let mut projects = placed_projects();
    for listed in &mut projects {
        listed.auto = true;
    }
    let dialog =
        Dialog::new("repo".into(), "/tmp/src".into(), vec![]).with_projects(projects.clone());
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": id, "place": "auto",
            "model": "opus", "effort": "medium"})
    );
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(
        text.contains("Auto · Your computers in turn · default")
            && text.contains("on the next of your computers")
            && !text.contains("src, on"),
        "{text}"
    );
    // The computer named may have the folder here in its checkout too.
    let mut named =
        Dialog::new("repo".into(), "/tmp/src".into(), vec![]).with_projects(projects.clone());
    named.field = at(&named, Input::Place);
    press(&mut named, KeyCode::Right);
    assert_eq!(named.arguments().unwrap()["subdir"], "src");

    // The coordinator is away: Auto is this computer, and says so.
    let mut away = projects.clone();
    away[1].auto_here = true;
    let away = Dialog::new("repo".into(), "/tmp/src".into(), vec![]).with_projects(away);
    assert_eq!(away.arguments().unwrap()["place"], "auto");
    let text = rendered(|frame| away.draw(frame, &Keys::default()));
    assert!(
        text.contains("Auto · This computer, while") && !text.contains("your computers"),
        "{text}"
    );
    let review = away.review("Claude", "Enter");
    assert!(
        review.starts_with("Starts Claude in this computer"),
        "{review}"
    );

    // A tagged agent's new manager takes its turn too.
    let manager = Dialog::new("repo".into(), "/tmp/src".into(), vec![])
        .with_projects(projects.clone())
        .managing(vec![Member {
            key: "k".into(),
            name: "Fix".into(),
        }]);
    let arguments = manager.arguments().unwrap();
    assert_eq!(arguments["place"], "auto");
    assert_eq!(arguments["members"], serde_json::json!(["k"]));
    assert!(arguments.get("subdir").is_none(), "{arguments}");
    assert!(
        dialog
            .review("Claude", "Enter")
            .starts_with("Starts Claude in the next of your computers"),
        "{}",
        dialog.review("Claude", "Enter")
    );
    let mut typed =
        Dialog::new("repo".into(), "/tm".into(), vec![]).with_projects(projects.clone());
    typed.field = at(&typed, Input::Folder);
    typed.paste("p");
    assert_ne!(typed.arguments().unwrap()["place"], "auto");

    // A chat has a place too, this computer among them.
    let mut chat =
        Dialog::new(String::new(), String::new(), vec![]).with_projects(projects.clone());
    assert_eq!(
        chat.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "chats", "place": "auto",
            "model": "opus", "effort": "medium"})
    );
    chat.field = at(&chat, Input::Place);
    press(&mut chat, KeyCode::Right);
    assert_eq!(
        chat.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "chats", "place": "host",
            "model": "opus", "effort": "medium"})
    );

    projects[1].record.pinned = true;
    let pinned = Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(projects);
    assert_eq!(pinned.arguments().unwrap()["place"], "lab");
}

#[test]
fn the_place_defaults_to_the_projects_and_says_what_each_offers() {
    let mut dialog =
        Dialog::new("repo".into(), "/tmp/src/app".into(), vec![]).with_projects(placed_projects());
    let place = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Place)
        .expect("a project with places asks for one");
    assert_eq!(dialog.inputs()[place - 1], Input::Project);
    // Its default place: the checkout there, or a clone, by the project's id.
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "git:https://git.example.dev/u/repo",
            "place": "lab", "subdir": "src/app", "model": "opus", "effort": "medium"})
    );
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(
        text.contains("lab · Linux · gpu, fast · Clones it there first · default"),
        "{text}"
    );
    assert!(text.contains("a new clone/src/app on lab"), "{text}");
    // A refusal says why, and never reaches the confirmation.
    dialog.field = place;
    press(&mut dialog, KeyCode::Right);
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(
        text.contains("‹ mac · macOS ›")
            && text.contains("Can't start here: git.example.dev did not answer")
            && text.contains("none on mac"),
        "{text}"
    );
    press(&mut dialog, KeyCode::Enter);
    assert!(!dialog.confirming());
    assert!(
        dialog.error == "Can't start here: git.example.dev did not answer",
        "{}",
        dialog.error
    );
    // Here, in its checkout, by the project's id too: a folder launch by a
    // name its sandbox shares would start in that sandbox.
    press(&mut dialog, KeyCode::Right);
    dialog.cwd = "/tmp".into();
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "git:https://git.example.dev/u/repo",
            "place": "host", "model": "opus", "effort": "medium"})
    );
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(text.contains("This computer · Linux · In /tmp"), "{text}");
    // Here with a folder the owner did not type outside it (a sandbox pane's):
    // its checkout here.
    let mut prefilled = Dialog::new("repo".into(), "/var/lib/vendetta".into(), vec![])
        .with_projects(placed_projects());
    prefilled.field = place;
    press(&mut prefilled, KeyCode::Left);
    assert_eq!(
        prefilled.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "git:https://git.example.dev/u/repo",
            "place": "host", "model": "opus", "effort": "medium"})
    );
    let text = rendered(|frame| prefilled.draw(frame, &Keys::default()));
    assert!(
        text.contains("Folder  /tmp") && !text.contains("/var/lib"),
        "{text}"
    );
    // A folder the owner types outside it starts there, as before.
    let mut outside =
        Dialog::new("repo".into(), "/va".into(), vec![]).with_projects(placed_projects());
    outside.field = place;
    press(&mut outside, KeyCode::Left);
    outside.field = place + 1;
    outside.paste("r");
    assert_eq!(
        outside.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project": "repo", "cwd": "/var", "place": "host",
            "model": "opus", "effort": "medium"})
    );
    // Chats and a project with no record ask for no place.
    for project in ["Chats", "elsewhere"] {
        let dialog =
            Dialog::new(project.into(), "/var".into(), vec![]).with_projects(placed_projects());
        assert!(!dialog.inputs().contains(&Input::Place));
    }
}

#[test]
fn here_with_no_checkout_it_clones_by_the_projects_id() {
    // Another worker's checkout is the folder the chooser opened with.
    let projects: Vec<ListedProject> = serde_json::from_value(serde_json::json!([
        {"id": "git:https://git.example.dev/u/repo", "name": "repo",
         "checkouts": [{"place": "arch", "path": "/home/u/repo"}],
         "places": [
            {"place": "host", "os": "macos", "clonable": true},
            {"place": "arch", "os": "linux", "checkout": "/home/u/repo"}]}
    ]))
    .unwrap();
    let mut dialog = Dialog::new("repo".into(), "/nonexistent-u/repo".into(), vec![])
        .with_projects(projects.clone());
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "git:https://git.example.dev/u/repo",
            "place": "host", "model": "opus", "effort": "medium"})
    );
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(
        text.contains("This computer · macOS · Clones it there first · default")
            && text.contains("a new clone here")
            && !text.contains("/nonexistent-u"),
        "{text}"
    );
    // A folder the owner types is theirs: it starts there, by folder.
    dialog.field = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Folder)
        .unwrap();
    dialog.paste("x");
    assert!(
        dialog
            .arguments()
            .unwrap_err()
            .to_string()
            .contains("/nonexistent-u/repox is not an existing folder")
    );
    // A folder here outside every checkout starts there, by folder, as before.
    let here = std::env::temp_dir().display().to_string();
    let dialog = Dialog::new("repo".into(), here.clone(), vec![]).with_projects(projects);
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project": "repo", "cwd": here, "place": "host",
            "model": "opus", "effort": "medium"})
    );
}

#[test]
fn a_launch_waiting_for_its_clone_lets_the_dialog_close() {
    let mut dialog = Dialog::new("repo".into(), "/nonexistent-u/repo".into(), vec![]);
    let (_sender, receiver) = mpsc::channel();
    dialog.set_pending_for_test(receiver);
    // Waiting for its receipt: nothing closes it.
    assert!(dialog.busy() && !press(&mut dialog, KeyCode::Esc));
    dialog.making.lock().unwrap().answered(
        serde_json::json!({"place": "mac"}),
        &Ok(serde_json::json!({"place": "mac", "clone": {},
            "job": {"id": "j1", "step": "clone", "steps": ["clone"]}})),
        false,
    );
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(
        text.contains("Cloning the project on mac…")
            && text.contains("Esc closes this; keep the chooser open until the agent starts."),
        "{text}"
    );
    assert!(!dialog.busy() && !press(&mut dialog, KeyCode::Char('x')));
    assert!(press(&mut dialog, KeyCode::Esc));
}

#[test]
fn a_dialog_opened_before_the_harnesses_takes_the_default_once_they_arrive() {
    let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
    // As when the worker had listed no harness yet.
    dialog.provider.clear();
    dialog.adopt_default_provider();
    assert_eq!(dialog.provider, crate::launch_options::default_provider());
    assert!(!dialog.provider.is_empty());
    // A choice the owner made stays.
    press(&mut dialog, KeyCode::Right);
    let chosen = dialog.provider.clone();
    assert_ne!(chosen, crate::launch_options::default_provider());
    dialog.adopt_default_provider();
    assert_eq!(dialog.provider, chosen);
}

#[test]
fn the_review_names_a_sandbox_projects_sandbox_and_its_box() {
    let sandboxes = vec![
        crate::sandboxes_ui::Project {
            name: "groceries".into(),
            state: "stopped".into(),
            on_host: Some("lab".into()),
            repo: "/nonexistent-vendetta-groceries".into(),
            worker: None,
        },
        crate::sandboxes_ui::Project {
            name: "pantry".into(),
            state: "running".into(),
            on_host: None,
            repo: String::new(),
            worker: None,
        },
    ];
    let dialog = |project: &str| {
        Dialog::new(project.into(), "/tmp".into(), vec![]).with_sandboxes(sandboxes.clone())
    };
    let mut on_host = dialog("groceries").with_draft("Buy milk".into());
    assert_eq!(
        on_host.review("Claude", "Enter"),
        "Starts Claude in the sandbox groceries on the host lab, shown in the project's Agents window, then sends it your first message. Enter confirms."
    );
    // The folder is the sandbox's clone, which the worker chooses: none needed here.
    on_host.cwd = "/nonexistent-vendetta-groceries".into();
    assert_eq!(on_host.arguments().unwrap()["project"], "groceries");
    assert_eq!(
        dialog("pantry").review("Claude", "Enter"),
        "Starts Claude in the sandbox pantry on this host, shown in the project's Agents window. Enter confirms."
    );
    let manager = dialog("groceries").managing(vec![Member {
        key: "k".into(),
        name: "Fix".into(),
    }]);
    assert_eq!(
        manager.review("Claude", "Enter"),
        "Starts Claude in the sandbox groceries on the host lab as a manager of 1 agent, shown in the project's Agents window, then sends it its brief: the manager instructions, its team, and your request. Enter confirms."
    );
    // Any other project starts here, and a host folder must exist.
    let mut host = dialog("shop");
    assert_eq!(
        host.review("Claude", "Enter"),
        "Starts Claude in the project's Agents window. Enter confirms."
    );
    host.cwd = "/nonexistent-vendetta-groceries".into();
    assert!(host.arguments().is_err());
    // The review shows it once confirming.
    let mut shown = dialog("groceries");
    shown.reviewed = Some(serde_json::Value::Null);
    let screen = rendered(|frame| shown.draw(frame, &Keys::default()));
    assert!(screen.contains("the sandbox groceries"), "{screen}");
}

#[test]
fn the_review_names_the_place_and_the_sandbox_and_box_it_is() {
    let projects: Vec<ListedProject> = serde_json::from_value(serde_json::json!([
        {"id": "git:https://git.example.dev/u/shop", "name": "shop", "default_place": "shop",
         "checkouts": [{"place": "host", "path": "/tmp"}],
         "places": [
            {"place": "host", "os": "linux", "checkout": "/tmp"},
            {"place": "shop", "kind": "sandbox", "os": "linux",
             "checkout": "/home/agent/projects/shop"},
            {"place": "lab", "os": "linux", "clonable": true}]}
    ]))
    .unwrap();
    let sandboxes = vec![crate::sandboxes_ui::Project {
        name: "shop".into(),
        state: "running".into(),
        on_host: Some("pi".into()),
        repo: String::new(),
        worker: None,
    }];
    let mut dialog = Dialog::new("shop".into(), "/tmp".into(), vec![])
        .with_projects(projects)
        .with_sandboxes(sandboxes);
    assert_eq!(
        dialog.review("Claude", "Enter"),
        "Starts Claude in its checkout in the sandbox shop on the host pi, shown in the project's Agents window. Enter confirms."
    );
    // Its Place row names the same host.
    let text = shown(&dialog);
    assert!(text.contains("shop · Sandbox on pi · Linux"), "{text}");
    // A place that is no sandbox reads as before; computers list first.
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Left);
    assert_eq!(
        dialog.review("Claude", "Enter"),
        "Starts Claude in a new clone on lab, made first. Enter confirms."
    );
}

#[test]
fn a_worktree_folder_prefills_the_main_checkout_and_a_typed_one_wins() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("repo");
    let worktree = root.path().join("repo-wt/feature");
    std::fs::create_dir_all(main.join("src")).unwrap();
    std::fs::create_dir_all(worktree.join("src")).unwrap();
    std::fs::create_dir_all(worktree.join("only-here")).unwrap();
    let (main, worktree) = (main.display().to_string(), worktree.display().to_string());
    // The worktree was seen last; the worker still starts here in the main one.
    let projects: Vec<ListedProject> = serde_json::from_value(serde_json::json!([
        {"id": "git:https://git.example.dev/u/repo", "name": "repo",
         "checkouts": [{"place": "host", "path": main, "seen_ms": 1},
                       {"place": "host", "path": worktree, "seen_ms": 2, "worktree": true}],
         "places": [{"place": "host", "os": "linux", "checkout": main}]}
    ]))
    .unwrap();
    let opened = |folder: String| {
        Dialog::new("repo".into(), folder, vec![])
            .with_projects(projects.clone())
            .at_main_checkout()
    };
    // The focused agent runs in the worktree: the main checkout, at the same
    // folder within it when it has one.
    let id = "git:https://git.example.dev/u/repo";
    for (folder, expected, subdir) in [
        (worktree.clone(), main.clone(), None),
        (
            format!("{worktree}/src"),
            format!("{main}/src"),
            Some("src"),
        ),
        (format!("{worktree}/only-here"), main.clone(), None),
        (format!("{main}/src"), format!("{main}/src"), Some("src")),
    ] {
        let dialog = opened(folder);
        assert_eq!(dialog.cwd, expected);
        let mut expected = serde_json::json!({"provider": "claude", "project_id": id, "place": "host",
                "model": "opus", "effort": "medium"});
        if let Some(subdir) = subdir {
            expected["subdir"] = subdir.into();
        }
        assert_eq!(dialog.arguments().unwrap(), expected);
    }
    // A worktree the owner types starts there, by its folder.
    let mut typed = opened(worktree.clone());
    let folder = typed
        .inputs()
        .iter()
        .position(|input| *input == Input::Folder)
        .unwrap();
    typed.field = folder;
    // Editing marks the folder typed; then the worktree's own folder.
    press(&mut typed, KeyCode::Backspace);
    typed.cwd = format!("{worktree}/src");
    assert_eq!(
        typed.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "cwd": format!("{worktree}/src"), "place": "host",
            "model": "opus", "effort": "medium"})
    );
}

/// Logins per harness, and a Mac that denies Claude and Codex, and omp on
/// its own Claude login, starting omp there on Codex.
fn placed_logins() -> Vec<ListedProject> {
    crate::launch_options::tests::placed(serde_json::json!({
        "providers": [
            {"provider": "claude",
             "logins": [{"provider": "claude", "source": "own", "label": "Claude · This worker"},
                        {"provider": "claude", "source": "coordinator",
                         "label": "Claude · Coordinator"}],
             "default_login": {"provider": "claude", "source": "coordinator"}},
            {"provider": "omp",
             "logins": [{"provider": "claude", "source": "own", "label": "Claude · This worker"},
                        {"provider": "codex", "source": "own", "label": "Codex · This worker"},
                        {"provider": "native", "source": "own", "label": "omp's own login"}],
             "default_login": {"provider": "claude", "source": "own"},
             "models": [{"id": "anthropic/opus", "name": "anthropic/opus", "login": "claude"},
                        {"id": "openai-codex/gpt", "name": "openai-codex/gpt", "login": "codex"}]}
        ],
        "placement": {"mac": {
            "claude": {"reason": "Claude stays off the Mac"},
            "codex": {"reason": "no Codex on the Mac"},
            "omp": {"logins": [{"provider": "claude", "source": "own",
                                "reason": "own Claude stays home"}],
                    "default_login": {"provider": "codex", "source": "own"}}}}
    }));
    serde_json::from_value(serde_json::json!([
        {"id": "git:repo", "name": "repo", "default_place": "host",
         "checkouts": [{"place": "host", "path": "/tmp"}],
         "places": [
            {"place": "host", "os": "linux", "checkout": "/tmp"},
            {"place": "mac", "os": "macos", "checkout": "/Users/u/repo"}]}
    ]))
    .unwrap()
}

#[test]
fn the_login_row_offers_each_login_and_placement_grays_what_a_place_denies() {
    let mut dialog =
        Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(placed_logins());
    dialog.seed_provider("claude");
    // After the harness, preselecting its default login; create sends the pick.
    assert_eq!(at(&dialog, Input::Login), at(&dialog, Input::Provider) + 1);
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(text.contains("Login  Claude on the coordinator"), "{text}");
    assert_eq!(
        dialog.arguments().unwrap()["login"],
        serde_json::json!({"provider": "claude", "source": "coordinator"})
    );
    dialog.field = at(&dialog, Input::Login);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(
        dialog.arguments().unwrap()["login"],
        serde_json::json!({"provider": "claude", "source": "own"})
    );
    // On the Mac Claude and Codex are denied: the pick moves to the first
    // allowed harness, on placement's default login there, and its models.
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.provider, "omp");
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(text.contains("Login  Codex on mac"), "{text}");
    assert_eq!(
        dialog.arguments().unwrap()["login"],
        serde_json::json!({"provider": "codex", "source": "own"})
    );
    dialog.field = at(&dialog, Input::Model);
    // The one model this login runs is the one it starts on.
    assert!(text.contains("Model  openai-codex/gpt"), "{text}");
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.model, "");
    // A denied login shows, grayed with its reason, and refuses the launch;
    // the next is its own login. A suggested model of another login goes
    // back to Default; a typed one stays.
    dialog.model = "openai-codex/gpt".into();
    dialog.field = at(&dialog, Input::Login);
    press(&mut dialog, KeyCode::Right);
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(text.contains("omp's own login"), "{text}");
    assert_eq!(dialog.model, "");
    dialog.model = "my/typed".into();
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.model, "my/typed");
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(
        text.contains("Claude on mac can't be used here: own Claude stay"),
        "{text}"
    );
    press(&mut dialog, KeyCode::Enter);
    assert!(!dialog.confirming());
    assert!(
        dialog
            .error
            .contains("Claude on mac can't be used here: own Claude stays home"),
        "{}",
        dialog.error
    );
    // So does a denied harness, whose Login row has nothing allowed; changing
    // harness takes its default login.
    dialog.field = at(&dialog, Input::Provider);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.provider, "claude");
    assert_eq!(dialog.login, None);
    assert_eq!(dialog.model, "");
    let text = rendered(|frame| dialog.draw(frame, &Keys::default()));
    assert!(
        text.contains("Claude can't start here: Claude stays off the Mac")
            && text.contains("Login  None allowed here"),
        "{text}"
    );
    press(&mut dialog, KeyCode::Enter);
    assert!(!dialog.confirming());
    assert!(
        dialog
            .error
            .contains("Claude can't start here: Claude stays off the Mac"),
        "{}",
        dialog.error
    );
    // Here omp may take its own Claude; on the Mac again that pick moves to
    // the default allowed there.
    dialog.seed_provider("omp");
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.placement_place(), "host");
    assert_eq!(
        dialog.arguments().unwrap()["login"],
        serde_json::json!({"provider": "claude", "source": "own"})
    );
    press(&mut dialog, KeyCode::Right);
    assert_eq!(
        dialog.arguments().unwrap()["login"],
        serde_json::json!({"provider": "codex", "source": "own"})
    );
    // A harness with no logins listed has no row and sends none.
    dialog.seed_provider("opencode");
    assert!(!dialog.inputs().contains(&Input::Login));
    assert!(dialog.arguments().unwrap().get("login").is_none());
}

#[test]
fn a_denied_pick_moves_to_the_allowed_default_on_open_project_change_and_refresh() {
    let mut projects = placed_logins();
    let mut on_mac = projects[0].clone();
    on_mac.record.id = "git:mac".into();
    on_mac.record.name = "mac-repo".into();
    on_mac.record.default_place = "mac".into();
    projects.push(on_mac);
    // Opened on a project the Mac runs: Claude is denied there.
    let mut dialog =
        Dialog::new("mac-repo".into(), "/tmp".into(), vec![]).with_projects(projects.clone());
    dialog.seed_provider("claude");
    assert_eq!(dialog.placement_place(), "mac");
    assert_eq!(dialog.provider, "omp");
    assert_eq!(
        dialog.arguments().unwrap()["login"],
        serde_json::json!({"provider": "codex", "source": "own"})
    );
    // The project changes to one on this host, then back: omp's own Claude,
    // allowed here, is denied on the Mac and moves to its default there.
    dialog.project = "repo".into();
    dialog.settle();
    dialog.login = Some(crate::launch_options::Pick {
        provider: vendetta_app_wire::LoginProvider::Claude,
        source: vendetta_app_wire::LoginSource::Own,
    });
    dialog.project = "mac-repo".into();
    dialog.settle();
    assert_eq!(
        dialog.arguments().unwrap()["login"],
        serde_json::json!({"provider": "codex", "source": "own"})
    );
    // Stepping onto a denied harness leaves it, grayed, until something changes.
    dialog.field = at(&dialog, Input::Provider);
    press(&mut dialog, KeyCode::Right);
    dialog.settle();
    assert_eq!(dialog.provider, "claude");
    // The options read again: the pick is judged anew, moving to the first
    // harness allowed there now that the default is not.
    crate::launch_options::tests::placed(serde_json::json!({
        "providers": [{"provider": "omp",
             "logins": [{"provider": "codex", "source": "own", "label": "Codex · This worker"}]}],
        "placement": {"mac": {"claude": {"reason": "Claude stays off the Mac"}}}
    }));
    dialog.settle();
    assert_eq!(dialog.provider, "codex");
}

#[test]
fn a_refused_start_says_the_servers_message_without_its_code() {
    for (error, said) in [
        (
            "harness_denied: claude may not run on mac: Claude stays off the Mac",
            "claude may not run on mac: Claude stays off the Mac".to_owned(),
        ),
        (
            "login_denied: claude's own login may not be used on mac: kept home",
            "claude's own login may not be used on mac: kept home".to_owned(),
        ),
        (
            "login_sandbox: a sandbox's agents take the logins its Sharing grants",
            "a sandbox's agents take the logins its Sharing grants".to_owned(),
        ),
        (
            "sandbox_stopped: shop is stopped",
            "shop is stopped".to_owned(),
        ),
        (
            "Control request create_agent timed out",
            "Control request create_agent timed out\nLaunch may have started. Inspect before trying again."
                .to_owned(),
        ),
    ] {
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
        let (sender, receiver) = mpsc::channel();
        dialog.set_pending_for_test(receiver);
        sender.send(Err(error.to_owned())).unwrap();
        assert!(dialog.outcome().unwrap().is_err());
        assert_eq!(dialog.error, said);
    }
}

fn sandbox_named(name: &str) -> crate::sandboxes_ui::Project {
    crate::sandboxes_ui::Project {
        name: name.into(),
        state: "running".into(),
        repo: "/srv/repo".into(),
        ..Default::default()
    }
}

/// `repo` with a checkout here and a sandbox of its own name, starting on
/// `default`; Claude and omp each on two logins, OpenCode outside sandboxes.
fn sandboxed(default: &str) -> Vec<ListedProject> {
    let mut projects = placed_logins();
    projects[0].record.default_place = default.into();
    projects[0].places[1] = serde_json::from_value(serde_json::json!(
        {"place": "repo", "kind": "sandbox", "os": "linux", "checkout": "/src/repo"}
    ))
    .unwrap();
    projects
}

fn shown(dialog: &Dialog) -> String {
    rendered(|frame| dialog.draw(frame, &Keys::default()))
}

/// The issue's first case: the place decides, not the project's name.
#[test]
fn a_sandbox_picked_in_a_host_project_shows_and_sends_no_login() {
    let mut dialog =
        Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(sandboxed("host"));
    dialog.seed_provider("claude");
    assert!(shown(&dialog).contains("Login  Claude on the coordinator"));
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    let text = shown(&dialog);
    assert!(
        text.contains("repo · Sandbox on this computer · Linux · In /src/repo")
            && text.contains("Folder  /src/repo in the sandbox")
            && !text.contains("Login"),
        "{text}"
    );
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "git:repo", "place": "repo",
            "model": "opus", "effort": "medium"})
    );
    // The Login row went, and the keys are still on Place.
    assert_eq!(dialog.input(), Input::Place);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.input(), Input::Place);
    assert_eq!(dialog.arguments().unwrap()["place"], "host");
    assert!(dialog.arguments().unwrap()["login"].is_object());
}

/// The issue's second case, in a project a sandbox shares its name with.
#[test]
fn a_host_picked_in_a_project_named_like_a_sandbox_keeps_its_login() {
    let mut dialog = Dialog::new("repo".into(), "/tmp".into(), vec![])
        .with_projects(sandboxed("repo"))
        .with_sandboxes(vec![sandbox_named("repo")]);
    dialog.seed_provider("claude");
    assert!(!dialog.inputs().contains(&Input::Login));
    assert!(
        dialog
            .review("Claude", "Enter")
            .contains("the sandbox repo")
    );
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Left);
    let text = shown(&dialog);
    assert!(text.contains("Login  Claude on the coordinator"), "{text}");
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "git:repo", "place": "host",
            "login": {"provider": "claude", "source": "coordinator"}, "model": "opus", "effort": "medium"})
    );
    assert_eq!(
        dialog.review("Claude", "Enter"),
        "Starts Claude in the project's Agents window. Enter confirms."
    );
    // A folder typed outside its checkouts starts on this host, never by the
    // name, which would start it in the sandbox.
    dialog.field = at(&dialog, Input::Folder);
    press(&mut dialog, KeyCode::Backspace);
    dialog.cwd = "/usr".into();
    let args = dialog.arguments().unwrap();
    assert_eq!(
        (&args["cwd"], &args["place"]),
        (&"/usr".into(), &"host".into())
    );
    assert!(args.get("project_id").is_none(), "{args}");
    // The row names no checkout or clone: it starts in the folder.
    let text = shown(&dialog);
    assert!(
        text.contains("This computer · Linux ") && !text.contains("Linux · In /tmp"),
        "{text}"
    );
}

/// A sandbox runs only the harnesses made for one; back outside it, the
/// harness the owner picked is back.
#[test]
fn a_sandbox_offers_only_what_it_runs_and_a_host_gets_its_harness_back() {
    let profile: Profile =
        serde_json::from_value(serde_json::json!({"name": "reader", "provider": "claude"}))
            .unwrap();
    let mut dialog =
        Dialog::new("repo".into(), "/tmp".into(), vec![profile]).with_projects(sandboxed("host"));
    dialog.seed_provider("opencode");
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.provider, "claude");
    // Its profiles stay on the host.
    assert_eq!(dialog.profiles().count(), 0);
    dialog.field = at(&dialog, Input::Provider);
    let mut offered = Vec::new();
    for _ in 0..3 {
        offered.push(dialog.provider.clone());
        press(&mut dialog, KeyCode::Right);
    }
    offered.sort();
    assert_eq!(offered, ["claude", "codex", "omp"]);
    dialog.seed_provider("opencode");
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.provider, "opencode");
}

/// The issue's third case: the pick stays, says why, and starts nothing.
#[test]
fn a_picked_place_that_goes_away_stays_and_refuses_until_it_is_back() {
    let listed = sandboxed("host");
    let mut without = listed.clone();
    without[0].places.pop();
    let mut dialog =
        Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(listed.clone());
    dialog.seed_provider("claude");
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    press(&mut dialog, KeyCode::Enter);
    assert!(dialog.confirming());
    dialog.relist(&without, None, Default::default());
    assert!(
        !dialog.confirming(),
        "it starts elsewhere than was reviewed"
    );
    let text = shown(&dialog);
    assert!(
        text.contains("repo · Sandbox on this computer · Linux")
            && text.contains("Sandbox repo is no longer listed")
            && !text.contains("Login"),
        "{text}"
    );
    press(&mut dialog, KeyCode::Enter);
    assert!(!dialog.confirming());
    assert_eq!(dialog.error, "Sandbox repo is no longer listed");
    // Back: the same pick starts.
    dialog.relist(&listed, None, Default::default());
    assert_eq!(dialog.error, "");
    assert_eq!(dialog.arguments().unwrap()["place"], "repo");
    // The next place from one that is gone is the first listed.
    dialog.relist(&without, None, Default::default());
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.arguments().unwrap()["place"], "host");
    // Another worker that stopped answering, picked from its place.
    let mac = placed_logins();
    let mut unlinked = mac.clone();
    unlinked[0].places.pop();
    let mut dialog = Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(mac);
    dialog.seed_provider("omp");
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    dialog.relist(&unlinked, None, Default::default());
    let text = shown(&dialog);
    assert!(
        text.contains("‹ mac · macOS ›") && text.contains("mac is unreachable"),
        "{text}"
    );
}

#[test]
fn a_project_that_goes_away_starts_nothing_and_a_renamed_one_keeps_its_form() {
    let listed = sandboxed("host");
    let other = placed_projects();
    let mut dialog =
        Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(listed.clone());
    dialog.seed_provider("claude");
    // Not read yet is not gone.
    dialog.relist(&[], Some(&[]), Default::default());
    assert!(dialog.arguments().is_ok());
    let mut renamed = listed.clone();
    renamed[0].record.name = "shop".into();
    dialog.relist(&renamed, None, Default::default());
    assert_eq!(dialog.project, "shop");
    assert_eq!(dialog.arguments().unwrap()["project_id"], "git:repo");
    dialog.relist(&other, None, Default::default());
    let text = shown(&dialog);
    assert!(text.contains("shop is no longer listed"), "{text}");
    assert!(dialog.arguments().is_err());
    // Another project typed is that one.
    dialog.field = at(&dialog, Input::Project);
    dialog.paste("ping");
    assert!(!shown(&dialog).contains("no longer listed"));
    assert_eq!(dialog.input(), Input::Project);

    // A sandbox no record lists, deleted meanwhile: never its folder here.
    let mut dialog = Dialog::new("pantry".into(), "/tmp".into(), vec![])
        .with_projects(other.clone())
        .with_sandboxes(vec![sandbox_named("pantry")]);
    dialog.seed_provider("claude");
    assert!(dialog.arguments().is_ok());
    dialog.relist(&other, Some(&[]), Default::default());
    assert!(shown(&dialog).contains("pantry is no longer listed"));
    assert!(dialog.arguments().is_err());
}

/// A place picked belongs to its project: another starts on its own default.
#[test]
fn a_place_picked_stays_with_its_project() {
    let mut projects = sandboxed("host");
    let mut other = projects[0].clone();
    other.record.id = "git:other".into();
    other.record.name = "other".into();
    projects.push(other);
    let mut dialog = Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(projects);
    dialog.seed_provider("claude");
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.placement_place(), "repo");
    dialog.project = "other".into();
    dialog.settle();
    assert_eq!(dialog.placement_place(), "host");
}

/// Rules read a sandbox no record lists by its name, wherever its box is.
#[test]
fn a_sandbox_with_no_record_is_read_by_its_own_rules() {
    crate::launch_options::tests::placed(serde_json::json!({
        "providers": [],
        "placement": {"pantry": {"claude": {"reason": "Claude stays out of it"}}}
    }));
    let mut sandbox = sandbox_named("pantry");
    sandbox.on_host = Some("pi".into());
    let mut dialog =
        Dialog::new("pantry".into(), String::new(), vec![]).with_sandboxes(vec![sandbox.clone()]);
    dialog.seed_provider("claude");
    assert_eq!(dialog.provider, "codex");
    dialog.field = at(&dialog, Input::Provider);
    while dialog.provider != "claude" {
        press(&mut dialog, KeyCode::Right);
    }
    let text = shown(&dialog);
    assert!(
        text.contains("Claude can't start here: Claude stays out of it"),
        "{text}"
    );
    assert!(dialog.arguments().is_err());
    // Another worker's sandbox of that name is no sandbox here.
    sandbox.worker = Some("mac".into());
    let dialog = Dialog::new("pantry".into(), "/tmp".into(), vec![]).with_sandboxes(vec![sandbox]);
    assert_eq!(
        dialog.review("Claude", "Enter"),
        "Starts Claude in the project's Agents window. Enter confirms."
    );
}

#[test]
fn a_shared_project_offers_its_sandboxs_harnesses_and_waits_for_its_sharer() {
    let mut dialog = Dialog::new(String::new(), String::new(), vec![]).in_shared(SharedProject {
        person: "ana".into(),
        project: "soup".into(),
        by: "Ana".into(),
        gone: None,
    });
    dialog.seed_provider("opencode");
    assert_eq!(dialog.provider, "claude");
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "person": "ana", "project": "soup",
            "model": "opus", "effort": "medium"})
    );
    assert_eq!(
        dialog.review("Claude", "Enter"),
        "Starts Claude in Ana's sandbox. Enter confirms."
    );
    press(&mut dialog, KeyCode::Enter);
    assert!(dialog.confirming());
    dialog.sharer_gone(Some(ShareGone::Unreachable));
    assert!(!dialog.confirming());
    let text = shown(&dialog);
    assert!(text.contains("Ana's Vendetta is unreachable"), "{text}");
    press(&mut dialog, KeyCode::Enter);
    assert!(!dialog.confirming());
    dialog.sharer_gone(Some(ShareGone::Ended));
    let text = shown(&dialog);
    assert!(text.contains("soup is no longer shared with you"), "{text}");
    dialog.sharer_gone(None);
    assert_eq!(dialog.error, "");
    assert!(dialog.arguments().is_ok());
}

/// The Folder shows the first member's worktree, and the manager starts there.
#[test]
fn a_manager_starts_in_its_first_members_worktree() {
    let root = tempfile::tempdir().unwrap();
    let [main, worktree] = ["repo", "repo-wt"].map(|name| {
        let folder = root.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        folder.display().to_string()
    });
    let projects: Vec<ListedProject> = serde_json::from_value(serde_json::json!([
        {"id": "git:repo", "name": "repo",
         "checkouts": [{"place": "host", "path": main},
                       {"place": "host", "path": worktree, "worktree": true}],
         "places": [{"place": "host", "os": "linux", "checkout": main}]}
    ]))
    .unwrap();
    let dialog = Dialog::new("repo".into(), worktree.clone(), vec![])
        .with_projects(projects)
        .managing(vec![Member {
            key: "k".into(),
            name: "Fix".into(),
        }]);
    let args = dialog.arguments().unwrap();
    assert_eq!(args["cwd"], worktree.as_str());
    assert!(args.get("project_id").is_none(), "{args}");
}

/// Opened from an agent's worktree: a list read again keeps the main checkout.
#[test]
fn a_list_read_again_starts_in_the_main_checkout_and_the_innermost_names_the_folder() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("repo");
    let nested = main.join(".wt/fix");
    std::fs::create_dir_all(main.join("src")).unwrap();
    std::fs::create_dir_all(nested.join("src")).unwrap();
    let (main, nested) = (main.display().to_string(), nested.display().to_string());
    let listed: Vec<ListedProject> = serde_json::from_value(serde_json::json!([
        {"id": "git:repo", "name": "repo", "default_place": "lab",
         "checkouts": [{"place": "host", "path": main},
                       {"place": "host", "path": nested, "worktree": true}],
         "places": [{"place": "host", "os": "linux", "checkout": main},
                    {"place": "lab", "os": "linux", "checkout": "/src/repo"}]}
    ]))
    .unwrap();
    // Opened before the projects were read.
    let mut dialog = Dialog::new("repo".into(), format!("{nested}/src"), vec![]);
    dialog.relist(&listed, None, Default::default());
    assert_eq!(dialog.cwd, format!("{main}/src"));
    // A manager stays by its first member's worktree, whose folder within it
    // is the one it starts in elsewhere.
    let mut manager =
        Dialog::new("repo".into(), format!("{nested}/src"), vec![]).managing(vec![Member {
            key: "k".into(),
            name: "Fix".into(),
        }]);
    manager.relist(&listed, None, Default::default());
    assert_eq!(manager.cwd, format!("{nested}/src"));
    let args = manager.arguments().unwrap();
    assert_eq!(
        (&args["place"], &args["subdir"]),
        (&"lab".into(), &"src".into())
    );
}

#[test]
fn a_manager_of_members_starts_in_a_sandbox_picked() {
    let mut dialog = Dialog::new("repo".into(), "/tmp".into(), vec![])
        .with_projects(sandboxed("host"))
        .managing(vec![Member {
            key: "k".into(),
            name: "Fix".into(),
        }]);
    dialog.seed_provider("claude");
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project_id": "git:repo", "place": "repo",
            "manager": true, "members": ["k"], "model": "opus", "effort": "medium"})
    );
    assert!(
        dialog.review("Claude", "Enter").starts_with(
            "Starts Claude in its checkout in the sandbox repo on this host as a manager of 1 agent, shown in the project's Agents window"
        )
    );
}

#[test]
fn spaces_around_a_typed_project_and_folder_are_not_sent() {
    let dialog = Dialog::new(" elsewhere ".into(), " /tmp ".into(), vec![]);
    assert_eq!(
        dialog.arguments().unwrap(),
        serde_json::json!({"provider": "claude", "project": "elsewhere", "cwd": "/tmp",
            "place": "host", "model": "opus", "effort": "medium"})
    );
}

/// A list that changed elsewhere moves no pick the owner stepped onto.
#[test]
fn an_unrelated_change_leaves_a_refused_pick() {
    let listed = placed_logins();
    let mut dialog =
        Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(listed.clone());
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    dialog.field = at(&dialog, Input::Provider);
    while dialog.provider != "claude" {
        press(&mut dialog, KeyCode::Right);
    }
    press(&mut dialog, KeyCode::Enter);
    let said = dialog.error.clone();
    assert!(said.contains("Claude stays off the Mac"), "{said}");
    let mut more = listed;
    more.extend(placed_projects());
    dialog.relist(&more, None, Default::default());
    assert_eq!((dialog.provider.as_str(), &dialog.error), ("claude", &said));
    // The next choice clears what was refused.
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.error, "");
}

/// A project gone stays gone while its Folder is typed.
#[test]
fn typing_a_folder_starts_no_project_that_went_away() {
    let mut dialog =
        Dialog::new("repo".into(), "/tm".into(), vec![]).with_projects(sandboxed("host"));
    dialog.seed_provider("claude");
    dialog.relist(&placed_projects()[..1], None, Default::default());
    dialog.field = at(&dialog, Input::Folder);
    dialog.paste("p");
    assert!(shown(&dialog).contains("repo is no longer listed"));
    assert!(dialog.arguments().is_err());

    // So does a sandbox, also when only the projects are read again.
    let mut dialog = Dialog::new("pantry".into(), "/tmp".into(), vec![])
        .with_projects(placed_projects())
        .with_sandboxes(vec![sandbox_named("pantry")]);
    dialog.relist(&placed_projects(), Some(&[]), Default::default());
    dialog.relist(&sandboxed("host"), None, Default::default());
    dialog.field = at(&dialog, Input::Folder);
    press(&mut dialog, KeyCode::Backspace);
    dialog.paste("p");
    assert!(shown(&dialog).contains("pantry is no longer listed"));
    assert!(dialog.arguments().is_err());
    dialog.field = at(&dialog, Input::Project);
    dialog.paste("-host");
    assert!(dialog.arguments().is_ok());
}

/// Only what was reviewed starts.
#[test]
fn a_review_whose_start_changed_goes_back_to_the_form() {
    let mut projects = placed_logins();
    projects[0].record.default_place = "mac".into();
    let reviewing = || {
        let mut dialog =
            Dialog::new("repo".into(), "/tmp".into(), vec![]).with_projects(projects.clone());
        dialog.seed_provider("omp");
        press(&mut dialog, KeyCode::Enter);
        assert!(dialog.confirming(), "{}", dialog.error);
        dialog
    };
    // Its default place became this host.
    let mut dialog = reviewing();
    dialog.relist(&placed_logins(), None, Default::default());
    assert!(!dialog.confirming());
    assert_eq!(dialog.error, CHANGED);
    // Then it went away, which is said instead, and came back.
    dialog.relist(&placed_projects()[..1], None, Default::default());
    assert_eq!(dialog.error, "repo is no longer listed");
    dialog.relist(&placed_logins(), None, Default::default());
    press(&mut dialog, KeyCode::Enter);
    assert!(dialog.confirming() && dialog.error.is_empty());
    // Something else changed: the review stays.
    let mut more = placed_logins();
    more.extend(placed_projects());
    dialog.relist(&more, None, Default::default());
    assert!(dialog.confirming());
    // The options read again deny its login: the form takes the one allowed.
    let mut dialog = reviewing();
    crate::launch_options::tests::placed(serde_json::json!({
        "providers": [{"provider": "omp",
             "logins": [{"provider": "codex", "source": "own", "label": "Codex · This worker"},
                        {"provider": "native", "source": "own", "label": "omp's own login"}],
             "default_login": {"provider": "codex", "source": "own"}}],
        "placement": {"mac": {"omp": {
            "logins": [{"provider": "codex", "source": "own", "reason": "kept home"}],
            "default_login": {"provider": "native", "source": "own"}}}}
    }));
    dialog.settle();
    assert!(!dialog.confirming());
    assert_eq!(dialog.error, CHANGED);
    assert_eq!(
        dialog.arguments().unwrap()["login"],
        serde_json::json!({"provider": "native", "source": "own"})
    );
}

/// `repo` here and on a Mac, with a new GitHub run between them: one that can
/// be made, or none for the `reason` given.
fn with_run(reason: Option<&str>) -> Vec<ListedProject> {
    let mut run = serde_json::json!({"place": "github", "kind": "run", "clonable": true});
    if let Some(reason) = reason {
        run["clonable"] = false.into();
        run["reason"] = reason.into();
    }
    serde_json::from_value(serde_json::json!([
        {"id": "git:repo", "name": "repo", "default_place": "host",
         "checkouts": [{"place": "host", "path": "/tmp"}],
         "places": [run,
            {"place": "host", "os": "linux", "checkout": "/tmp"},
            {"place": "github-going", "os": "linux", "checkout": "/home/runner/repo"},
            {"place": "mac", "os": "macos", "checkout": "/Users/u/repo"}]}
    ]))
    .unwrap()
}

fn github() -> Vec<RunWords> {
    vec![RunWords {
        kind: "github".into(),
        name: "GitHub run".into(),
    }]
}

/// The dialog on `projects`, its focus on Place.
fn on_place(projects: Vec<ListedProject>) -> Dialog {
    let mut dialog = Dialog::new("repo".into(), "/tmp".into(), vec![])
        .with_projects(projects)
        .with_runs(github(), vec!["github-going".into()]);
    dialog.seed_provider("claude");
    dialog.field = at(&dialog, Input::Place);
    dialog
}

fn type_name(dialog: &mut Dialog, name: &str) {
    dialog.field = at(dialog, Input::RunName);
    press(dialog, KeyCode::Char(' '));
    for _ in 0..80 {
        press(dialog, KeyCode::Backspace);
    }
    for c in name.chars() {
        press(dialog, KeyCode::Char(c));
    }
}

/// `text` on one line, as it reads unwrapped.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `dialog` once its launch is known.
fn ended(dialog: &mut Dialog) -> Result<Option<LaunchedTarget>, String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if let Some(outcome) = dialog.outcome() {
            return outcome;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the launch never ended"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn a_new_run_is_a_place_after_the_computers_and_each_going_one_a_worker() {
    let mut dialog = on_place(with_run(None));
    let mut offered = Vec::new();
    for _ in 0..4 {
        offered.push(dialog.form().place.unwrap().name);
        press(&mut dialog, KeyCode::Right);
    }
    assert_eq!(
        offered,
        ["This computer", "github-going", "mac", "New GitHub run"]
    );
    assert!(!dialog.inputs().contains(&Input::RunName));
    press(&mut dialog, KeyCode::Left);
    // The row's own field, after it, empty with what an empty name means.
    assert_eq!(at(&dialog, Input::RunName), at(&dialog, Input::Place) + 1);
    let text = shown(&dialog);
    assert!(
        text.contains("‹ New GitHub run ›")
            && text.contains("Run  Run name, or the project's")
            && text.contains("Starts a new GitHub run first"),
        "{text}"
    );
    // Focused too, until something is typed.
    dialog.field = at(&dialog, Input::RunName);
    let text = shown(&dialog);
    assert!(text.contains("Run  ▏Run name, or the project's"), "{text}");
    press(&mut dialog, KeyCode::Char('x'));
    let text = shown(&dialog);
    assert!(text.contains("Run  x▏ "), "{text}");
    press(&mut dialog, KeyCode::Backspace);
    dialog.field = at(&dialog, Input::Place);
    assert_eq!(dialog.arguments().unwrap()["place"], "github");
    // A going run starts it as any worker does.
    press(&mut dialog, KeyCode::Right);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.arguments().unwrap()["place"], "github-going");
}

#[test]
fn a_new_run_takes_a_name_and_says_what_is_wrong_with_one() {
    let mut dialog = on_place(with_run(None));
    press(&mut dialog, KeyCode::Left);
    type_name(&mut dialog, "fix-login");
    assert_eq!(dialog.arguments().unwrap()["place"], "github-fix-login");
    press(&mut dialog, KeyCode::Enter);
    let text = shown(&dialog);
    assert!(
        words(&text)
            .contains("Starts Claude in github-fix-login. Starts a new GitHub run first. Enter"),
        "{text}"
    );
    // A bad one is said at once, and refuses the review.
    let mut dialog = on_place(with_run(None));
    press(&mut dialog, KeyCode::Left);
    type_name(&mut dialog, "Fix_login");
    let said = "A run's name has only a-z, 0-9 and -.";
    for width in [60, 100] {
        let text = crate::test_support::screen(width, 40, |frame| {
            dialog.draw(frame, &Keys::default());
        });
        assert!(text.contains(said), "{text}");
    }
    press(&mut dialog, KeyCode::Enter);
    assert!(!dialog.confirming());
    assert_eq!(dialog.error, said);
    // One going is joined, by the kit's word for it.
    type_name(&mut dialog, "going");
    assert_eq!(dialog.arguments().unwrap()["place"], "github-going");
    let text = shown(&dialog);
    assert!(text.contains("The agent joins github-going"), "{text}");
    assert_eq!(
        dialog.review("Claude", "Enter"),
        "Starts Claude in github-going. The agent joins github-going. Enter confirms."
    );
    // The name stays as one steps past the place and back.
    dialog.field = at(&dialog, Input::Place);
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.arguments().unwrap()["place"], "host");
    press(&mut dialog, KeyCode::Left);
    assert_eq!(dialog.arguments().unwrap()["place"], "github-going");
}

#[test]
fn another_workers_new_run_is_asked_for_through_it() {
    let mut projects = with_run(None);
    projects[0].places[0] = serde_json::from_value(serde_json::json!(
        {"place": "desk/github", "kind": "run", "on": "desk", "clonable": true}
    ))
    .unwrap();
    let mut dialog = on_place(projects);
    press(&mut dialog, KeyCode::Left);
    type_name(&mut dialog, "fix");
    assert_eq!(dialog.arguments().unwrap()["place"], "desk/github-fix");
    // Tried again, through it too.
    let mut making = Making::default();
    making.answered(
        serde_json::json!({"place": "desk/github"}),
        &Ok(serde_json::json!({"place": "github-repo",
            "run": {"kind": "github", "name": "GitHub run", "glyph": "", "svg": "", "png": ""},
            "job": {"id": "j1", "step": "create", "steps": ["create", "enroll", "linked"]}})),
        false,
    );
    assert_eq!(making.again.unwrap()["place"], "desk/github-repo");
}

#[test]
fn a_new_run_that_cannot_start_is_off_with_its_reason() {
    let reason = "me/repo has no workflow vendetta.yml on its default branch";
    let mut dialog = on_place(with_run(Some(reason)));
    press(&mut dialog, KeyCode::Left);
    for width in [60, 100] {
        let text = crate::test_support::screen(width, 40, |frame| {
            dialog.draw(frame, &Keys::default());
        });
        // Wrapped where it is narrow.
        let words = words(&text);
        assert!(
            words.contains("‹ New GitHub run ›") && words.contains(reason),
            "{text}"
        );
    }
    press(&mut dialog, KeyCode::Enter);
    assert!(!dialog.confirming());
    assert!(dialog.error.contains(reason), "{}", dialog.error);
    // The kind goes with its worker: the place keeps its words.
    let mut dialog = on_place(with_run(None));
    press(&mut dialog, KeyCode::Left);
    let mut gone = with_run(None);
    gone[0].places.remove(0);
    dialog.relist(&gone, None, Default::default());
    let text = shown(&dialog);
    assert!(text.contains("‹ New GitHub run ›"), "{text}");
    assert!(dialog.arguments().is_err());
}

/// A worker that makes the run `github-repo`; `jobs` are its job's answers in
/// turn, the last one again and again.
fn making_worker(
    socket: &std::path::Path,
    jobs: Vec<serde_json::Value>,
) -> Arc<crate::server::fake::Worker> {
    let worker = crate::server::fake::Worker::serve(socket);
    worker.reply(
        "create_agent",
        serde_json::json!({"place": "github-repo",
            "run": {"kind": "github", "name": "GitHub run", "glyph": "\u{f09b}", "svg": "", "png": ""},
            "job": {"id": "j1", "state": "running", "step": "create",
                    "steps": ["create", "enroll", "linked"]}}),
    );
    let mut jobs = jobs.into_iter().peekable();
    worker.answer("jobs", move |_| {
        let next = jobs.next().unwrap();
        if jobs.peek().is_none() {
            jobs = vec![next.clone()].into_iter().peekable();
        }
        Ok(serde_json::json!({"jobs": [next]}))
    });
    worker
}

#[test]
fn a_runs_steps_show_and_a_failed_one_is_tried_again_by_its_name() {
    let folder = crate::test_support::tempdir().unwrap();
    let socket = folder.path().join("tmux");
    let failed = "The workflow vendetta.yml ended before its worker linked";
    let worker = making_worker(
        &socket,
        vec![
            serde_json::json!({"id": "j1", "state": "running", "step": "enroll",
                "steps": ["create", "enroll", "linked"]}),
            serde_json::json!({"id": "j1", "state": "failed", "error": failed}),
        ],
    );
    let terminals = crate::terminal::tests::terminals(socket);
    let enter = |dialog: &mut Dialog| {
        dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &Keys::default(),
            &terminals,
        )
    };
    let mut dialog = on_place(with_run(None));
    press(&mut dialog, KeyCode::Left);
    enter(&mut dialog);
    assert!(dialog.confirming(), "{}", dialog.error);
    enter(&mut dialog);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let steps = loop {
        let text = shown(&dialog);
        if text.contains("Step 2 of 3") || std::time::Instant::now() > deadline {
            break text;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(
        steps.contains("Waiting for github-repo… Step 2 of 3")
            && steps.contains("Esc closes this; keep the chooser open until the agent starts."),
        "{steps}"
    );
    assert!(ended(&mut dialog).is_err());
    let text = shown(&dialog);
    let words = words(&text);
    assert!(
        words.contains(&format!("Starting github-repo failed: {failed}"))
            && words.contains("Enter retry")
            && !words.contains("may have started"),
        "{text}"
    );
    // Tried again: the run by its name, which joins the job or takes the name
    // the failed one gave up, never a second run beside it.
    enter(&mut dialog);
    assert!(ended(&mut dialog).is_err());
    let places: Vec<_> = worker
        .calls_of("create_agent")
        .into_iter()
        .map(|asked| asked["place"].clone())
        .collect();
    assert_eq!(places, ["github", "github-repo"]);
}

/// Enter on a review asks once more only when nothing started.
#[test]
fn a_launch_that_may_have_started_offers_no_retry() {
    let folder = crate::test_support::tempdir().unwrap();
    // A manager on a run already going, waiting for its brief.
    for (error, retried) in [
        ("The coordinator's link ended", false),
        (
            "The manager started in github-going, inspect it before trying again",
            false,
        ),
        // A run its maker refused has not begun.
        (
            "project_unreachable: me/repo has no workflow vendetta.yml",
            true,
        ),
    ] {
        let socket = folder.path().join(format!("tmux{}", error.len()));
        let worker = crate::server::fake::Worker::serve(&socket);
        worker.answer("create_agent", move |_| Err(error.into()));
        let terminals = crate::terminal::tests::terminals(socket);
        let mut dialog = on_place(with_run(None));
        dialog.manager = true;
        press(&mut dialog, KeyCode::Left);
        type_name(&mut dialog, "going");
        let enter = |dialog: &mut Dialog| {
            dialog.key(
                KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
                &Keys::default(),
                &terminals,
            )
        };
        enter(&mut dialog);
        assert!(dialog.confirming(), "{}", dialog.error);
        enter(&mut dialog);
        assert!(ended(&mut dialog).is_err());
        let text = shown(&dialog);
        let text = words(&text);
        assert_eq!(text.contains("Enter retry"), retried, "{text}");
        assert_eq!(text.contains("may have started"), !retried, "{text}");
        enter(&mut dialog);
        if retried {
            assert!(ended(&mut dialog).is_err());
        }
        let asked = worker.calls_of("create_agent");
        assert_eq!(asked.len(), if retried { 2 } else { 1 }, "{error}");
        assert_eq!(asked[0]["place"], "github-going");
    }
}

#[test]
fn headless_choice_renders_follows_default_and_sends_placement_only_when_changed() {
    crate::launch_options::tests::placed(serde_json::json!({
        "headless": {
            "host": { "claude": false },
            "mac": { "claude": true }
        }
    }));
    let folder = crate::test_support::tempdir().unwrap();
    let path = folder.path().display().to_string();
    let project: ListedProject = serde_json::from_value(serde_json::json!({
        "id": "p1",
        "name": "shop",
        "default_place": "host",
        "checkouts": [{"place": "host", "path": path}],
        "places": [
            {"place": "host", "os": "linux", "checkout": path},
            {"place": "mac", "os": "macos", "checkout": "/w/shop"}
        ]
    }))
    .unwrap();
    let other: ListedProject = serde_json::from_value(serde_json::json!({
        "id": "p2",
        "name": "other",
        "default_place": "mac",
        "checkouts": [],
        "places": [
            {"place": "mac", "os": "macos", "checkout": "/w/other"}
        ]
    }))
    .unwrap();
    let mut dialog = Dialog::new("shop".into(), path, Vec::new())
        .in_terminal("kitty".into())
        .with_projects(vec![project, other]);
    dialog.provider = "claude".into();
    dialog.picked = "claude".into();

    // Default Regular on host: renders Regular + explanation, sends placement: "tmux" and keeps terminal.
    let screen = shown(&dialog);
    assert!(
        screen.contains("Terminal") && screen.contains("Regular"),
        "{screen}"
    );
    assert!(
        screen.contains("Runs in a terminal you can open."),
        "{screen}"
    );
    let args = dialog.arguments().unwrap();
    assert_eq!(args["placement"], "tmux");
    assert_eq!(args["terminal"], "kitty");

    // Focus Terminal and toggle to Headless: omits terminal, review fits headless.
    dialog.field = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Headless)
        .unwrap();
    press(&mut dialog, KeyCode::Right);
    let screen = shown(&dialog);
    assert!(screen.contains("Headless"), "{screen}");
    assert!(
        screen.contains("Runs without a terminal. Lighter, and all in the apps."),
        "{screen}"
    );
    let args = dialog.arguments().unwrap();
    assert_eq!(args["placement"], "headless");
    assert!(args.get("terminal").is_none(), "{args}");
    let review = dialog.review("Claude", "Enter");
    assert!(review.contains("headless"), "{review}");

    // Retargeting to another project resets the headless pick to that project's computer default.
    dialog.project = "other".into();
    dialog.retarget(Input::Project);
    assert_eq!(dialog.arguments().unwrap()["placement"], "headless");
    dialog.field = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Headless)
        .unwrap();
    press(&mut dialog, KeyCode::Right);
    assert_eq!(dialog.arguments().unwrap()["placement"], "tmux");
    dialog.project = "shop".into();
    dialog.retarget(Input::Project);
    assert_eq!(dialog.arguments().unwrap()["placement"], "tmux");

    // Switch place to mac (default Headless): resets pick, shows Headless, sends placement: "headless".
    dialog.field = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Place)
        .unwrap();
    press(&mut dialog, KeyCode::Right);
    let screen = shown(&dialog);
    assert!(screen.contains("Headless"), "{screen}");
    let args = dialog.arguments().unwrap();
    assert_eq!(args["placement"], "headless");
    assert!(args.get("terminal").is_none(), "{args}");

    // Toggle mac to Regular -> sends placement: "tmux" and keeps terminal.
    dialog.field = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Headless)
        .unwrap();
    press(&mut dialog, KeyCode::Right);
    let args = dialog.arguments().unwrap();
    assert_eq!(args["placement"], "tmux");
    assert_eq!(args["terminal"], "kitty");

    // Shown for managers too (with review fitting headless, and members/team untouched); hidden for Codex and window launches.
    dialog.manager = true;
    dialog.members = vec![Member {
        key: "k1".into(),
        name: "Worker".into(),
    }];
    dialog.team_model = "opus".into();
    assert!(dialog.inputs().contains(&Input::Headless));
    dialog.field = dialog
        .inputs()
        .iter()
        .position(|input| *input == Input::Headless)
        .unwrap();
    press(&mut dialog, KeyCode::Right);
    let args = dialog.arguments().unwrap();
    assert_eq!(args["manager"], true);
    assert_eq!(args["placement"], "headless");
    assert_eq!(args["members"], serde_json::json!(["k1"]));
    assert_eq!(
        args["team"],
        serde_json::json!({"claude": {"model": "opus"}})
    );
    assert!(args.get("terminal").is_none(), "{args}");
    let review = dialog.review("Claude", "Enter");
    assert!(
        review.contains("headless") && review.contains("as a manager"),
        "{review}"
    );
    dialog.manager = false;
    dialog.members.clear();
    dialog.team_model.clear();

    dialog.provider = "codex".into();
    assert!(!dialog.inputs().contains(&Input::Headless));
    dialog.provider = "claude".into();
    dialog.window = true;
    assert!(!dialog.inputs().contains(&Input::Headless));

    // A headless launch receipt (explicit or by computer default, with empty target) carries process_key.
    for receipt in [
        serde_json::json!({"placement": "headless", "target": "", "process_key": "boot:claude:42:1"}),
        serde_json::json!({"target": "", "server_key": "", "process_key": "boot:claude:43:1"}),
    ] {
        let want = receipt["process_key"].as_str().unwrap().to_owned();
        let result = launched(&receipt, |_| unreachable!()).unwrap();
        assert_eq!(result.target, Some(LaunchedTarget::Process(want)));
    }

    crate::launch_options::tests::defaults();
}
