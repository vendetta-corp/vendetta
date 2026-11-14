use super::*;
#[test]
fn keep_defaults_to_capital_p_in_the_tree_and_yields_to_a_custom_p() {
    let keys = Keys::default();
    let p = KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SHIFT);
    assert_eq!(keys.action(p), Some(Action::Keep));
    assert_eq!(keys.label(Action::Keep), "P");
    let keys: Keys = toml::from_str("tasks = ['P']").unwrap();
    assert_eq!(keys.label(Action::Keep), "");
    assert_eq!(keys.action(p), Some(Action::Tasks));
    let keys: Keys = toml::from_str("keep = ['Ctrl+k']").unwrap();
    assert_eq!(keys.label(Action::Keep), "Ctrl+k");
    assert!(
        Keys::default()
            .sections()
            .iter()
            .any(|(title, rows)| *title == "Manage" && rows.iter().any(|(keys, _)| keys == "P"))
    );
}

#[test]
fn mute_defaults_to_d_acts_on_the_board_and_yields_to_a_custom_d() {
    let keys = Keys::default();
    let d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::empty());
    assert_eq!(keys.action(d), Some(Action::Mute));
    assert_eq!(keys.board_action(d), Some(Action::Mute));
    assert!(!keys.prefixes.contains('d'));
    let keys: Keys = toml::from_str("down = ['d']").unwrap();
    assert_eq!(keys.label(Action::Mute), "");
    assert_eq!(keys.action(d), Some(Action::Down));
    let keys: Keys = toml::from_str("mute = ['Ctrl+m']").unwrap();
    assert_eq!(keys.label(Action::Mute), "Ctrl+m");
    assert!(keys.prefixes.contains('d'));
    assert!(
        Keys::default()
            .sections()
            .iter()
            .any(|(title, rows)| *title == "Manage" && rows.iter().any(|(key, _)| key == "d"))
    );
}

#[test]
fn focus_master_normalizes_shift_and_remains_rebindable() {
    let keys = Keys::default();
    for (character, modifiers) in [
        ('A', KeyModifiers::ALT),
        ('A', KeyModifiers::ALT | KeyModifiers::SHIFT),
        ('a', KeyModifiers::ALT | KeyModifiers::SHIFT),
    ] {
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char(character), modifiers)),
            Some(Action::FocusMaster)
        );
    }
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT)),
        None
    );
    let keys: Keys = toml::from_str("focus_master = ['Alt+m']").unwrap();
    assert_eq!(keys.label(Action::FocusMaster), "Alt+m");
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::ALT)),
        None
    );
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT)),
        Some(Action::FocusMaster)
    );
    let legacy: Keys = toml::from_str("down = ['Alt+Shift+a']").unwrap();
    assert_eq!(legacy.label(Action::FocusMaster), "");
}

#[test]
fn new_session_is_distinct_configurable_and_reserved_from_hints() {
    let defaults = Keys::default();
    assert_eq!(
        defaults.action(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::empty())),
        Some(Action::NewSession)
    );
    assert_eq!(
        defaults.action(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::empty())),
        Some(Action::NewAgent)
    );
    let keys: Keys = toml::from_str("new_session = ['y']").unwrap();
    assert_eq!(keys.label(Action::NewSession), "y");
    assert!(
        keys.sections()
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .any(|(key, description)| key == "y"
                && description == "Create and open an ordinary tmux session")
    );
    assert!((10..1000).all(|i| !keys.hint(i, 1000).starts_with('y')));
    let legacy: Keys = toml::from_str("down = ['N']").unwrap();
    assert_eq!(legacy.label(Action::NewSession), "");
    assert_eq!(
        legacy.action(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::empty())),
        Some(Action::Down)
    );
}

#[test]
fn help_sections_list_every_action_once() {
    let keys = Keys::default();
    let listed: Vec<&str> = keys
        .sections()
        .into_iter()
        .flat_map(|(_, rows)| rows.into_iter().map(|(_, description)| description))
        .collect();
    assert_eq!(listed.len(), DEFAULTS.len());
    for (_, description, _) in DEFAULTS {
        assert_eq!(
            listed.iter().filter(|d| *d == description).count(),
            1,
            "{description}"
        );
    }
}

#[test]
fn team_keys_act_in_the_tree_only_and_yield_to_a_custom_binding() {
    let keys = Keys::default();
    let char = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty());
    assert_eq!(keys.action(char('m')), Some(Action::Absorb));
    assert_eq!(keys.action(char('M')), Some(Action::Release));
    assert_eq!(keys.board_action(char('M')), Some(Action::MoveFrame));
    assert!((10..1000).all(|i| !keys.hint(i, 1000).starts_with('m')));
    // The example config's board keys keep the tree's.
    let keys: Keys = toml::from_str("move_window = ['m']\nmove_frame = ['M']").unwrap();
    assert_eq!(keys.label(Action::Absorb), "m");
    assert_eq!(keys.label(Action::Release), "M");
    // A tree action already on m or M keeps it.
    let legacy: Keys = toml::from_str("search = ['m']\npreview = ['M']").unwrap();
    assert_eq!(legacy.label(Action::Absorb), "");
    assert_eq!(legacy.label(Action::Release), "");
    assert_eq!(legacy.action(char('m')), Some(Action::Search));
    let keys: Keys = toml::from_str("absorb = ['A']\nrelease = []").unwrap();
    assert_eq!(keys.action(char('A')), Some(Action::Absorb));
    assert_eq!(keys.action(char('M')), None);
}

#[test]
fn team_choice_defaults_to_capital_e_in_the_tree_and_yields_to_a_custom_e() {
    let keys = Keys::default();
    let e = KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT);
    assert_eq!(keys.action(e), Some(Action::TeamChoice));
    assert_eq!(keys.board_action(e), None);
    assert_eq!(Action::TeamChoice.key(), "team_choice");
    // A capital never starts a hint; the lowercase e stays the exited key.
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::empty())),
        Some(Action::Exited)
    );
    let legacy: Keys = toml::from_str("down = ['E']").unwrap();
    assert_eq!(legacy.label(Action::TeamChoice), "");
    assert_eq!(legacy.action(e), Some(Action::Down));
    let keys: Keys = toml::from_str("team_choice = ['Ctrl+e']").unwrap();
    assert_eq!(keys.label(Action::TeamChoice), "Ctrl+e");
    assert!(
        Keys::default()
            .sections()
            .iter()
            .any(|(title, rows)| *title == "Manage" && rows.iter().any(|(key, _)| key == "E"))
    );
}

#[test]
fn stop_default_yields_to_an_existing_custom_s() {
    let legacy: Keys = toml::from_str("down = ['S']").unwrap();
    assert_eq!(legacy.label(Action::Stop), "");
    assert_eq!(Keys::default().label(Action::Stop), "S");
}

#[test]
fn tasks_default_yields_to_an_existing_custom_p() {
    let defaults = Keys::default();
    assert_eq!(
        defaults.action(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::empty())),
        Some(Action::Tasks)
    );
    assert!((10..1000).all(|i| !defaults.hint(i, 1000).starts_with('p')));
    let legacy: Keys = toml::from_str("down = ['p']").unwrap();
    assert_eq!(legacy.label(Action::Tasks), "");
    assert_eq!(
        legacy.action(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::empty())),
        Some(Action::Down)
    );
}

#[test]
fn board_hints_skip_the_overviews_own_keys() {
    let keys = Keys::default();
    let labels: Vec<_> = (0..400).map(|i| keys.board_hint(i, 400)).collect();
    assert_eq!(labels[0], "0");
    assert_eq!(labels[10], "baa");
    assert_eq!(
        labels.iter().collect::<HashSet<_>>().len(),
        labels.len(),
        "unique"
    );
    for label in &labels[10..] {
        let first = label.chars().next().unwrap();
        let key = KeyEvent::new(KeyCode::Char(first), KeyModifiers::empty());
        assert_eq!(keys.board_action(key), None, "{label}");
    }
    // A tree key the board leaves alone may start a board hint.
    assert!(keys.board_prefixes.contains('n') && !keys.board_prefixes.contains('m'));
    // With every letter the board's, only digits are hints.
    let keys: Keys = toml::from_str("jump_alphabet = 'ab'\nmove_window = ['b']").unwrap();
    assert_eq!(keys.board_hint(3, 20), "3");
    assert_eq!(keys.board_hint(10, 20), "");
}

#[test]
fn remapping_reserves_hints_and_rejects_collisions() {
    let keys: Keys =
        toml::from_str("down = ['n']\nnew_agent = []\njump_digits = '1234567890'").unwrap();
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::empty())),
        Some(Action::Down)
    );
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::empty())),
        None
    );
    assert_eq!(keys.hint(0, 40), "1");
    for i in 10..1000 {
        assert!(!keys.hint(i, 1000).starts_with('n'));
    }
    assert!(toml::from_str::<Keys>("down = ['k']").is_err());
    // The error names the actions as the config does.
    let Err(error) = toml::from_str::<Keys>("overview = ['c']") else {
        panic!("a shortcut bound twice was accepted");
    };
    let error = error.to_string();
    assert!(
        error.contains("keys.overview and keys.cycle_view"),
        "{error}"
    );
    assert!(toml::from_str::<Keys>("down = ['1']").is_err());
    assert!(toml::from_str::<Keys>("typo = ['n']").is_err());
    assert!(toml::from_str::<Keys>("down = ['Control+Nope']").is_err());
    assert!(toml::from_str::<Keys>("jump_alphabet = 'aa'").is_err());
    let keys: Keys = toml::from_str("cancel = ['h']\ncollapse = ['Left']").unwrap();
    assert!((0..1000).all(|i| !keys.hint(i, 1000).contains('h')));
    let keys: Keys = toml::from_str("down = []").unwrap();
    assert_eq!(keys.label(Action::Down), "");
}

#[test]
fn board_keys_share_tree_keys_without_reserving_hints() {
    let keys = Keys::default();
    let char = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty());
    // + expands every branch in the tree and zooms in on the board.
    assert_eq!(keys.action(char('+')), Some(Action::ExpandAll));
    assert_eq!(keys.board_action(char('+')), Some(Action::ZoomIn));
    // m makes a manager in the tree and moves a window on the board.
    assert_eq!(keys.action(char('m')), Some(Action::Absorb));
    assert_eq!(keys.board_action(char('m')), Some(Action::MoveWindow));
    // The board takes the tree's shared keys as they are.
    assert_eq!(keys.board_action(char('j')), Some(Action::Down));
    assert_eq!(keys.board_action(char('x')), Some(Action::Close));
    assert_eq!(
        keys.board_action(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT)),
        Some(Action::PanLeft)
    );
    // Tree-only keys mean nothing on the board.
    assert_eq!(keys.board_action(char('/')), None);
    // Board letters the tree leaves alone stay hint prefixes there.
    for letter in ['u', 'z', 'o', 'i', 'a'] {
        assert!(keys.prefixes.contains(letter), "{letter}");
    }
    // A board key may reuse a tree-only key, never one the board shares.
    let keys: Keys = toml::from_str("move_window = ['/']").unwrap();
    assert_eq!(keys.board_action(char('/')), Some(Action::MoveWindow));
    assert_eq!(keys.action(char('/')), Some(Action::Search));
    let Err(error) = toml::from_str::<Keys>("move_window = ['x']") else {
        panic!("a board key took the board's close");
    };
    assert!(
        error
            .to_string()
            .contains("keys.close and keys.move_window"),
        "{error}"
    );
    assert!(toml::from_str::<Keys>("undo = ['z']").is_err());
}

#[test]
fn the_actions_menu_key_opens_on_the_board_only_and_is_configurable() {
    let keys = Keys::default();
    let plain = |code| KeyEvent::new(code, KeyModifiers::empty());
    for event in [
        plain(KeyCode::Char('a')),
        plain(KeyCode::Menu),
        KeyEvent::new(KeyCode::F(10), KeyModifiers::SHIFT),
    ] {
        assert_eq!(keys.board_action(event), Some(Action::Actions), "{event:?}");
        assert_eq!(keys.action(event), None, "{event:?}");
    }
    assert_eq!(keys.label(Action::Actions), "a/Menu/Shift+F10");
    assert_eq!(keys.board_action(plain(KeyCode::F(10))), None);
    // `a` still starts tree hints; the board takes the tree's rename.
    assert!(keys.prefixes.contains('a'));
    assert_eq!(
        keys.board_action(plain(KeyCode::Char('R'))),
        Some(Action::Rename)
    );
    // Interrupt has no key until one is configured.
    assert_eq!(keys.label(Action::Interrupt), "");
    let keys: Keys = toml::from_str("actions = ['F2']\ninterrupt = ['I']").unwrap();
    assert_eq!(
        keys.board_action(plain(KeyCode::F(2))),
        Some(Action::Actions)
    );
    assert_eq!(keys.board_action(plain(KeyCode::Char('a'))), None);
    assert_eq!(
        keys.board_action(plain(KeyCode::Char('I'))),
        Some(Action::Interrupt)
    );
    // It never takes a key the overview already acts on.
    for taken in ["x", "R", "i"] {
        assert!(
            toml::from_str::<Keys>(&format!("actions = ['{taken}']")).is_err(),
            "{taken}"
        );
    }
}

#[test]
fn the_project_color_key_reuses_the_trees_view_key_on_the_board_only() {
    let keys = Keys::default();
    let c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::empty());
    // c cycles the tree's view and colors the board's project.
    assert_eq!(keys.action(c), Some(Action::CycleView));
    assert_eq!(keys.board_action(c), Some(Action::ProjectColor));
    assert_eq!(keys.label(Action::ProjectColor), "c");
    assert!(
        keys.sections()
            .into_iter()
            .any(|(title, rows)| title == "Overview" && rows.iter().any(|(key, _)| key == "c"))
    );
    let keys: Keys = toml::from_str("project_color = ['F3']").unwrap();
    assert_eq!(
        keys.board_action(KeyEvent::new(KeyCode::F(3), KeyModifiers::empty())),
        Some(Action::ProjectColor)
    );
    assert_eq!(keys.board_action(c), None);
    // It never takes a key the overview already acts on.
    for taken in ["a", "m", "x", "Enter"] {
        assert!(
            toml::from_str::<Keys>(&format!("project_color = ['{taken}']")).is_err(),
            "{taken}"
        );
    }
}

#[test]
fn terminal_shift_encodings_match_without_ignoring_other_modifiers() {
    let keys = Keys::default();
    for event in [
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT),
    ] {
        assert_eq!(keys.action(event), Some(Action::PreviousProject));
    }
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT)),
        Some(Action::Help)
    );
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL)),
        Some(Action::ClearTags)
    );
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT)),
        Some(Action::PreviewExit)
    );
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
        Some(Action::PreviewEnter)
    );
    assert_eq!(
        keys.action(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)),
        None
    );
}
