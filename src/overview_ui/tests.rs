use super::*;

fn overview() -> Value {
    json!({
        "as_of_ms": 0,
        "attention": [{"pid":3,"provider":"codex","pane":"%3","state":"question","title":"Ask","project":"a","updated_ms":0,"detail":"","process_key":"p3"}],
        "running": [{"pid":4,"provider":"claude","pane":"%4","state":"running","title":"Work","project":"a","updated_ms":0,"detail":"Editing","process_key":"p4"}],
        "ready": [],
        "ended": [{"pid":5,"provider":"omp","pane":"","state":"exited","title":"Old","project":"b","updated_ms":0,"detail":""}],
        "projects": [{"name":"a","attention":1,"running":1,"ready":0}],
        "schedules": {"available":true,"worker_running":true,"next":[{"id":"daily","provider":"codex","project":"a","prompt":"Report","next_ms":0}],"problems":[]},
        "tasks": {"available":true,"items":[{"id":"t1","title":"Pay","overdue":true}]},
    })
}

#[test]
fn the_side_panel_marks_a_muted_agent() {
    let mut overview = overview();
    overview["running"][0]["muted"] = true.into();
    let icons = IconSet::detect(crate::chooser_config::Icons::Text);
    let muted = icons.get(Icon::Muted);
    let (mut lines, mut places, mut index) = (Vec::new(), Vec::new(), 0);
    for key in ["attention", "running"] {
        agent_section(
            &overview,
            key,
            (key, "none"),
            &icons,
            &team::Roster::default(),
            60,
            Utc::now(),
            None,
            &mut index,
            &mut lines,
            &mut places,
        );
    }
    let text: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
    let marked = |title: &str| {
        text.iter()
            .find(|line| line.contains(title))
            .unwrap()
            .contains(muted)
    };
    assert!(marked("Work") && !marked("Ask"), "{text:?}");
}

#[test]
fn the_side_panel_tags_managers_and_names_each_members_manager() {
    let mut overview = overview();
    overview["running"][0]["conversation_key"] = "lead".into();
    overview["attention"][0]["conversation_key"] = "member".into();
    let mut teams = team::Roster::default();
    teams.add("lead", true, &[], "Work");
    teams.add("member", false, &["lead".into()], "Ask");
    let icons = IconSet::detect(crate::chooser_config::Icons::Text);
    let (mut lines, mut places, mut index) = (Vec::new(), Vec::new(), 0);
    for key in ["attention", "running"] {
        agent_section(
            &overview,
            key,
            (key, "none"),
            &icons,
            &teams,
            60,
            Utc::now(),
            None,
            &mut index,
            &mut lines,
            &mut places,
        );
    }
    let text: Vec<String> = lines.iter().map(|line| line.to_string()).collect();
    assert!(
        text.iter().any(|line| line.contains("[Manager] Work")),
        "{text:?}"
    );
    assert!(
        text.iter().any(|line| line.contains("Ask ↳ Work")),
        "{text:?}"
    );
}

fn board() -> Value {
    json!({
        "as_of_ms": 0,
        "windows": [
            {"key":"k3","title":"Ask","provider":"codex","project":"a","state":"question","updated_ms":0,"pane":"%3","pid":3,"process_key":"p3","conversation_key":"k3","x":0,"y":0,"w":80,"h":24},
            {"key":"k4","parent":"k3","title":"Work","provider":"claude","project":"a","state":"running","updated_ms":0,"pane":"%4","pid":4,"process_key":"p4","conversation_key":"k4","x":84,"y":0,"w":80,"h":24},
        ],
        "frames": [{"project":"a","state":"attention","x":-2,"y":-3,"w":168,"h":28}],
    })
}

type Log = Arc<Mutex<Vec<(String, Value)>>>;

/// A screen fed by hand, whose worker calls are only recorded.
fn screen() -> (Screen, mpsc::SyncSender<Read>, Log) {
    let (sender, results) = mpsc::sync_channel(4);
    let (refresh, _requests) = mpsc::sync_channel(1);
    let log = Arc::new(Mutex::new(Vec::new()));
    let agents = json!({"agents":[
        {"id":"a1","process_key":"p3","pid":3,"state":"input","question_pending":true},
        {"id":"a2","process_key":"p4","pid":4,"state":"running","question_pending":false},
    ]});
    let mut screen = Screen::with(results, refresh, Worker::Log(log.clone(), agents), true);
    sender
        .send(Read {
            canvas: Ok(board()),
            overview: Ok(overview()),
            teams: None,
        })
        .unwrap();
    screen.poll();
    (screen, sender, log)
}

fn drawn(screen: &Screen, width: u16, height: u16, compact: bool) -> Buffer {
    let icons = IconSet::detect(crate::chooser_config::Icons::Text);
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| screen.draw(frame, &Keys::default(), &icons, false, None, compact))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn draw(screen: &Screen, width: u16, height: u16, compact: bool) -> String {
    let buffer = drawn(screen, width, height, compact);
    (0..buffer.area.height)
        .map(|row| {
            (0..buffer.area.width)
                .map(|column| buffer[(column, row)].symbol().to_owned())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn press(screen: &mut Screen, code: KeyCode) -> Outcome {
    screen.key(KeyEvent::from(code), &Keys::default())
}

fn wait(log: &Log, method: &str) -> Value {
    for _ in 0..400 {
        if let Some((_, params)) = log.lock().unwrap().iter().find(|(m, _)| m == method) {
            return params.clone();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("{method} was never called");
}

#[test]
fn a_wide_overview_shows_the_board_with_the_panel_beside_it() {
    let (screen, _, _) = screen();
    let wide = draw(&screen, 200, 50, false);
    assert!(wide.contains("● a"), "{wide}");
    assert!(wide.contains("Ask") && wide.contains("Work"));
    // The panel: what needs the owner, comes up, is due, and ended.
    for text in ["Needs you", "Coming up", "Today", "Recently ended", "Pay"] {
        assert!(wide.contains(text), "{text}\n{wide}");
    }
    // Running agents are on the board, not in the panel.
    assert!(!wide.contains("Working"), "{wide}");
    // Narrower, the board has the screen to itself.
    let narrow = draw(&screen, 140, 40, false);
    assert!(
        narrow.contains("● a") && !narrow.contains("Coming up"),
        "{narrow}"
    );
}

#[test]
fn project_files_that_need_the_owner_follow_the_agents_that_do() {
    let (mut screen, sender, _) = screen();
    let mut next = overview();
    next["project_files"] = json!([
        {"folder":"/p/shop","project":"shop","state":"untrusted","trusted":false,"error":null,"pending":[]},
        {"folder":"/p/api","project":"api","state":"untrusted","trusted":false,"error":"unknown key","pending":[]},
        {"folder":"/p/web","project":"web","state":"trusted","trusted":true,"error":null,
         "pending":[{"kind":"agent","id":"x"},{"kind":"schedule","id":"y"}]},
    ]);
    sender
        .send(Read {
            canvas: Ok(board()),
            overview: Ok(next),
            teams: None,
        })
        .unwrap();
    screen.poll();
    let compact = draw(&screen, 80, 40, true);
    for text in [
        "Project files 3",
        "⚿ shop · muxscope.toml",
        "waiting for trust",
        "‼ api · muxscope.toml",
        "invalid",
        "⧗ web · muxscope.toml",
        "2 awaiting approval",
    ] {
        assert!(compact.contains(text), "{text}\n{compact}");
    }
    let entries = screen.entries();
    assert_eq!(entries[1], Entry::ProjectFile("/p/shop".into()));
    assert_eq!(entries[3], Entry::ProjectFile("/p/web".into()));
    // Its own section for Tab, between the agents that need the owner and
    // those working; Enter opens it.
    press(&mut screen, KeyCode::Tab);
    assert_eq!(screen.entries()[screen.selected], entries[1]);
    press(&mut screen, KeyCode::Tab);
    assert!(matches!(
        screen.entries()[screen.selected],
        Entry::Agent { pid: 4, .. }
    ));
    screen.selected = 1;
    assert!(
        matches!(press(&mut screen, KeyCode::Enter), Outcome::Open(entry) if entry == entries[1])
    );
}

#[test]
fn a_compact_overview_is_the_list_of_everything() {
    let (mut screen, sender, _) = screen();
    let compact = draw(&screen, 80, 30, true);
    for text in [
        "Needs you",
        "Working",
        "Ready",
        "Coming up",
        "Recently ended",
    ] {
        assert!(compact.contains(text), "{text}\n{compact}");
    }
    assert!(!compact.contains("● a"), "{compact}");
    let entries = screen.entries();
    assert_eq!(entries.len(), 5);
    assert_eq!(entries[2], Entry::Schedule("daily".into()));
    assert_eq!(entries[3], Entry::Task("t1".into()));
    assert_eq!(
        entries[4],
        Entry::Agent {
            pid: 5,
            provider: "omp".into(),
            pane: String::new(),
            exited: true
        }
    );
    // Tab goes to the next section's first entry, Shift+Tab back.
    press(&mut screen, KeyCode::Tab);
    assert_eq!(screen.entries()[screen.selected], entries[1]);
    press(&mut screen, KeyCode::BackTab);
    press(&mut screen, KeyCode::BackTab);
    assert_eq!(screen.entries()[screen.selected], entries[4]);
    // An ended conversation opens in the history, where Enter restores it.
    assert!(
        matches!(press(&mut screen, KeyCode::Enter), Outcome::Open(entry) if entry == entries[4])
    );
    // The selection keeps its entry as the lists change.
    screen.selected = 2;
    let mut next = overview();
    next["attention"].as_array_mut().unwrap().push(
            json!({"pid":6,"provider":"codex","pane":"%6","state":"approval","title":"Approve","project":"a","updated_ms":0}),
        );
    sender
        .send(Read {
            canvas: Ok(board()),
            overview: Ok(next),
            teams: None,
        })
        .unwrap();
    screen.poll();
    assert_eq!(
        screen.entries()[screen.selected],
        Entry::Schedule("daily".into())
    );
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Close));
}

#[test]
fn the_board_selects_moves_and_acts_on_its_windows() {
    let (mut screen, _, log) = screen();
    draw(&screen, 140, 40, false);
    // The question is selected first; arrows walk the board.
    assert_eq!(screen.canvas.selected().unwrap().key, "k3");
    press(&mut screen, KeyCode::Right);
    assert_eq!(screen.canvas.selected().unwrap().key, "k4");
    assert!(matches!(
        press(&mut screen, KeyCode::Char('S')),
        Outcome::Act(Action::Stop, Entry::Agent { pid: 4, .. })
    ));
    assert!(matches!(
        press(&mut screen, KeyCode::Enter),
        Outcome::Open(Entry::Agent {
            pid: 4,
            exited: false,
            ..
        })
    ));
    // Move mode: arrows move it, Enter drops it and saves the place.
    press(&mut screen, KeyCode::Char('m'));
    assert_eq!(screen.canvas.moving(), Some(false));
    let step = screen.canvas.nudge_step(false);
    press(&mut screen, KeyCode::Down);
    press(&mut screen, KeyCode::Right);
    // A tree key means nothing while moving.
    assert!(matches!(
        press(&mut screen, KeyCode::Char('S')),
        Outcome::Stay
    ));
    press(&mut screen, KeyCode::Enter);
    assert_eq!(screen.canvas.moving(), None);
    assert_eq!(
        wait(&log, "canvas_move"),
        json!({"moves":[{"key":"k4","x":84 + step.0,"y":step.1}]})
    );
    // Undo sends the old place back.
    log.lock().unwrap().clear();
    press(&mut screen, KeyCode::Char('u'));
    assert_eq!(
        wait(&log, "canvas_move"),
        json!({"moves":[{"key":"k4","x":84,"y":0}]})
    );
    // Tidy asks first.
    log.lock().unwrap().clear();
    press(&mut screen, KeyCode::Char('T'));
    assert!(draw(&screen, 140, 40, false).contains("Tidy the board"));
    press(&mut screen, KeyCode::Esc);
    assert!(!screen.tidy);
    press(&mut screen, KeyCode::Char('T'));
    press(&mut screen, KeyCode::Enter);
    wait(&log, "canvas_tidy");
    // Escape leaves the overview.
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Close));
}

#[test]
fn a_hint_selects_its_window_without_moving_the_view_and_enter_opens_it() {
    let (mut screen, sender, _) = screen();
    // Twelve windows, three to a row: ten digits, then letters.
    let windows: Vec<Value> = (0..12)
            .map(|index| {
                json!({"key":format!("w{index}"),"title":format!("Agent {index}"),"provider":"codex",
                    "project":"a","state":"idle","updated_ms":0,"pane":format!("%{index}"),
                    "pid":100 + index,"process_key":format!("p{index}"),"conversation_key":format!("w{index}"),
                    "x":index % 3 * 84,"y":index / 3 * 27,"w":80,"h":24})
            })
            .collect();
    sender
        .send(Read {
            canvas: Ok(json!({"as_of_ms":0,"windows":windows,
                    "frames":[{"project":"a","state":"ready","x":-2,"y":-3,"w":248,"h":109}]})),
            overview: Ok(overview()),
            teams: None,
        })
        .unwrap();
    screen.poll();
    let buffer = drawn(&screen, 140, 40, false);
    let hinted = |buffer: &Buffer| {
        buffer
            .content()
            .iter()
            .filter(|cell| cell.bg == YELLOW)
            .map(|cell| cell.symbol().to_owned())
            .collect::<String>()
    };
    assert_eq!(hinted(&buffer), "0123456789babb");
    let zoom = screen.canvas.zoom();
    // Where it shows, in cells: the selection's title bar changes the
    // text's length, not its places.
    let place = |text: &str| {
        text.lines().enumerate().find_map(|(row, line)| {
            line.find("Agent 7")
                .map(|at| (row, line[..at].chars().count()))
        })
    };
    let before = place(&draw(&screen, 140, 40, false));
    press(&mut screen, KeyCode::Char('4'));
    assert_eq!(screen.canvas.selected().unwrap().key, "w4");
    // Two letters: the first narrows the hints, the second selects.
    press(&mut screen, KeyCode::Char('b'));
    let text = draw(&screen, 140, 40, false);
    assert!(text.contains("Jump: b…"), "{text}");
    assert_eq!(hinted(&drawn(&screen, 140, 40, false)), "babb");
    press(&mut screen, KeyCode::Char('b'));
    assert_eq!(screen.canvas.selected().unwrap().key, "w11");
    assert_eq!(screen.canvas.zoom(), zoom);
    assert_eq!(place(&draw(&screen, 140, 40, false)), before);
    assert!(before.is_some());
    assert!(matches!(
        press(&mut screen, KeyCode::Enter),
        Outcome::Open(Entry::Agent { pid: 111, .. })
    ));
    // Esc ends a jump half typed and leaves the overview open.
    press(&mut screen, KeyCode::Char('b'));
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Stay));
    assert!(screen.jump.is_none());
    assert_eq!(screen.canvas.selected().unwrap().key, "w11");
    // Board keys are never hints: m moves the selected window.
    press(&mut screen, KeyCode::Char('m'));
    assert_eq!(screen.canvas.moving(), Some(false));
}

#[test]
fn a_message_types_freely_and_goes_to_its_exact_agent() {
    let (mut screen, _, log) = screen();
    draw(&screen, 140, 40, false);
    press(&mut screen, KeyCode::Char('i'));
    for character in "Stop x".chars() {
        assert!(matches!(
            press(&mut screen, KeyCode::Char(character)),
            Outcome::Stay
        ));
    }
    assert!(draw(&screen, 140, 40, false).contains("Message Ask"));
    assert_eq!(screen.prompt.as_ref().unwrap().text, "Stop x");
    press(&mut screen, KeyCode::Enter);
    assert_eq!(
        wait(&log, "send_message"),
        json!({"id":"a1","text":"Stop x"})
    );
    for _ in 0..400 {
        screen.poll();
        if screen.prompt.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(screen.prompt.is_none());
    assert_eq!(screen.status, Some(("Sent to Ask.".into(), false)));
}

#[test]
fn the_menu_offers_interrupt_only_while_its_agent_runs() {
    let running = menu_items("running", true, true);
    assert_eq!(
        running
            .iter()
            .map(|(action, label, _)| (*action, *label))
            .collect::<Vec<_>>(),
        [
            (Action::Interrupt, "Interrupt"),
            (Action::Confirm, "Open its pane"),
            (Action::Prompt, "Message"),
            (Action::PreviewEnter, "Type into its terminal"),
            (Action::Rename, "Rename"),
            (Action::Schedule, "Schedule"),
            (Action::ProjectColor, "Project color…"),
            (Action::Mute, "Mute or unmute"),
            (Action::Stop, "Stop"),
            (Action::Close, "Close its terminal"),
        ]
    );
    assert!(running.iter().all(|(_, _, enabled)| *enabled));
    // Idle, asking, waiting for an approval, or starting: everything
    // but Interrupt.
    for state in ["idle", "question", "approval", "starting", "unknown"] {
        let items = menu_items(state, true, true);
        assert!(!items[0].2, "{state}");
        assert!(items[1..].iter().all(|(_, _, enabled)| *enabled), "{state}");
    }
    // Typing needs a pane on the board.
    assert!(!menu_items("running", false, true)[3].2);
    assert!(!menu_items("running", true, false)[3].2);
    // A separator after Interrupt and before Stop, as in the apps.
    assert_eq!(
        menu_rows(),
        [
            Some(0),
            None,
            Some(1),
            Some(2),
            Some(3),
            Some(4),
            Some(5),
            Some(6),
            Some(7),
            None,
            Some(8),
            Some(9)
        ]
    );
}

#[test]
fn the_actions_menu_does_what_each_key_does_and_sends_nothing_itself() {
    let (mut screen, _, log) = screen();
    draw(&screen, 140, 40, false);
    // The question is selected; its menu opens beside its window with
    // Open picked, each item showing its key.
    assert!(matches!(
        press(&mut screen, KeyCode::Char('a')),
        Outcome::Stay
    ));
    let text = draw(&screen, 140, 40, false);
    for row in [
        "Interrupt",
        "Open its pane",
        "Message",
        "Type into its terminal   Shift+Enter",
        "Rename",
        "Schedule",
        "Project color…",
        "Stop",
        "Close its terminal",
    ] {
        assert!(text.contains(row), "{row}\n{text}");
    }
    assert!(text.contains("▌Open its pane"), "{text}");
    assert!(
        text.contains("Enter\u{a0}choose") && text.contains("Esc\u{a0}close"),
        "{text}"
    );
    // It opens under its window's top-right corner, inside the board.
    let window = screen.canvas.selected_area().unwrap();
    let rows = screen.menu_area.get();
    assert_eq!(rows.right() + 1, window.right(), "{rows:?} {window:?}");
    assert_eq!(rows.y, window.y + 2, "{rows:?} {window:?}");
    // Esc closes the menu, not the overview.
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Stay));
    assert!(screen.menu.is_none());
    // Interrupt cannot act on a question: the arrows pass it by.
    press(&mut screen, KeyCode::Char('a'));
    press(&mut screen, KeyCode::Up);
    assert_eq!(screen.menu.as_ref().unwrap().selected, 9);
    press(&mut screen, KeyCode::Down);
    press(&mut screen, KeyCode::Down);
    assert_eq!(screen.menu.as_ref().unwrap().selected, 2);
    // Enter picks Message: the message box, as i opens it.
    press(&mut screen, KeyCode::Enter);
    assert!(screen.menu.is_none());
    assert_eq!(screen.prompt.as_ref().unwrap().title, "Ask");
    press(&mut screen, KeyCode::Esc);
    // An item's own key works in the menu: S is the tree's stop.
    press(&mut screen, KeyCode::Char('a'));
    assert!(matches!(
        press(&mut screen, KeyCode::Char('S')),
        Outcome::Act(Action::Stop, Entry::Agent { pid: 3, .. })
    ));
    assert!(screen.menu.is_none());
    press(&mut screen, KeyCode::Char('a'));
    assert!(matches!(
        press(&mut screen, KeyCode::Char('R')),
        Outcome::Act(Action::Rename, Entry::Agent { pid: 3, .. })
    ));
    // A configured interrupt key refuses the question, sending nothing.
    let keys: Keys = toml::from_str("interrupt = ['I']").unwrap();
    screen.key(KeyEvent::from(KeyCode::Char('a')), &keys);
    screen.key(KeyEvent::from(KeyCode::Char('I')), &keys);
    assert!(screen.menu.is_none());
    assert_eq!(
        screen.status,
        Some((
            "Ask isn't working on a turn; nothing was sent.".into(),
            true
        ))
    );
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    // The running agent's Interrupt goes to the worker for its exact id.
    press(&mut screen, KeyCode::Right);
    press(&mut screen, KeyCode::Char('a'));
    press(&mut screen, KeyCode::Up);
    assert_eq!(screen.menu.as_ref().unwrap().selected, 0);
    press(&mut screen, KeyCode::Enter);
    assert_eq!(wait(&log, "interrupt_agent"), json!({"id": "a2"}));
    for _ in 0..400 {
        screen.poll();
        if screen.interrupting.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(screen.status, Some(("Interrupted Work.".into(), false)));
    let methods: Vec<String> = log.lock().unwrap().iter().map(|(m, _)| m.clone()).collect();
    assert_eq!(methods, ["list_agents", "interrupt_agent"]);
}

#[test]
fn a_right_click_opens_the_menu_of_the_window_under_it() {
    let (mut screen, _, _) = screen();
    draw(&screen, 140, 40, false);
    screen.canvas.select_process("p4");
    let work = screen.canvas.selected_area().unwrap();
    screen.canvas.select_process("p3");
    let click = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    let (column, row) = (work.x + 4, work.y + 5);
    screen.mouse(click(MouseEventKind::Down(MouseButton::Right), column, row));
    assert_eq!(screen.canvas.selected().unwrap().key, "k4");
    assert_eq!(screen.menu.as_ref().unwrap().process_key, "p4");
    // At the pointer.
    let text = draw(&screen, 140, 40, false);
    let rows = screen.menu_area.get();
    assert_eq!((rows.x, rows.y), (column + 1, row + 1), "{text}");
    // Clicking an item picks it.
    let message = menu_rows().iter().position(|row| *row == Some(2)).unwrap() as u16;
    screen.mouse(click(
        MouseEventKind::Down(MouseButton::Left),
        rows.x + 3,
        rows.y + message,
    ));
    assert!(screen.menu.is_none());
    assert_eq!(screen.prompt.as_ref().unwrap().title, "Work");
    press(&mut screen, KeyCode::Esc);
    // A click beside it closes it; so does a right-click on the empty
    // board, which opens nothing.
    screen.mouse(click(MouseEventKind::Down(MouseButton::Right), column, row));
    draw(&screen, 140, 40, false);
    assert!(screen.menu.is_some());
    let board = screen.shown.get().board;
    let empty = (board.x + 1, board.bottom() - 2);
    screen.mouse(click(
        MouseEventKind::Down(MouseButton::Left),
        empty.0,
        empty.1,
    ));
    assert!(screen.menu.is_none());
    screen.mouse(click(
        MouseEventKind::Down(MouseButton::Right),
        empty.0,
        empty.1,
    ));
    assert!(screen.menu.is_none());
    assert_eq!(screen.canvas.selected().unwrap().key, "k4");
}

/// Each recorded `canvas_color` call's parameters.
fn colorings(log: &Log) -> Vec<Value> {
    log.lock()
        .unwrap()
        .iter()
        .filter(|(method, _)| method == "canvas_color")
        .map(|(_, params)| params.clone())
        .collect()
}

#[test]
fn the_picker_moves_between_colors_and_applies_one_through_the_worker() {
    let (mut screen, _, log) = screen();
    draw(&screen, 140, 40, false);
    // c opens the picker for the selected window's project, whose frame
    // has the first color.
    press(&mut screen, KeyCode::Char('c'));
    let picker = screen.picker.as_ref().unwrap();
    assert_eq!(
        (picker.project.as_str(), picker.current, picker.selected),
        ("a", 0, 0)
    );
    let buffer = drawn(&screen, 140, 40, false);
    let text = draw(&screen, 140, 40, false);
    assert!(text.contains("Color of a"), "{text}");
    assert!(
        text.contains("Enter\u{a0}apply") && text.contains("Esc\u{a0}cancel"),
        "{text}"
    );
    assert!(text.contains("←→↑↓\u{a0}choose"), "{text}");
    // Two rows of six swatches in hue order; the current one marked and
    // boxed, as chosen.
    let swatches = screen.swatches.borrow().clone();
    assert_eq!(
        swatches.iter().map(|(_, color)| *color).collect::<Vec<_>>(),
        (0..12).collect::<Vec<u8>>()
    );
    let (first, _) = swatches[0];
    assert_eq!(swatches[6].0.y, first.y + 3);
    assert_eq!(swatches[1].0.x, first.x + first.width);
    let row = |y: u16| {
        (first.x..first.x + 6 * first.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect::<String>()
    };
    assert_eq!(row(first.y), format!("╭─────╮{}", " ".repeat(35)));
    assert_eq!(row(first.y + 1), format!("│██●██│{}", " █████ ".repeat(5)));
    assert_eq!(row(first.y + 4), " █████ ".repeat(6));
    assert_eq!(
        buffer[(first.x + 1, first.y + 1)].fg,
        canvas_ui::project_color(0)
    );
    assert_eq!(
        buffer[(first.x + 3, first.y + 1)].bg,
        canvas_ui::project_color(0)
    );
    assert_eq!(
        buffer[(first.x + 8, first.y + 1)].fg,
        canvas_ui::project_color(1)
    );
    // Arrows move between colors, the frame and the picker's border
    // showing each; Up and Down go a row, and they wrap around.
    for (key, color) in [
        (KeyCode::Right, 1),
        (KeyCode::Down, 7),
        (KeyCode::Up, 1),
        (KeyCode::Left, 0),
        (KeyCode::Left, 11),
        (KeyCode::Right, 0),
        (KeyCode::End, 11),
        (KeyCode::Home, 0),
        (KeyCode::Char('l'), 1),
    ] {
        press(&mut screen, key);
        assert_eq!(screen.picker.as_ref().unwrap().selected, color, "{key:?}");
        assert_eq!(screen.canvas.color("a"), Some(color), "{key:?}");
    }
    let buffer = drawn(&screen, 140, 40, false);
    let picker = screen.picker_area.get();
    assert_eq!(buffer[(picker.x, picker.y)].symbol(), "╭");
    assert_eq!(buffer[(picker.x, picker.y)].fg, canvas_ui::project_color(1));
    let text = draw(&screen, 140, 40, false);
    assert!(
        text.contains("│█████│"),
        "the chosen swatch is boxed\n{text}"
    );
    // Esc puts the frame's color back and sends nothing.
    assert!(matches!(press(&mut screen, KeyCode::Esc), Outcome::Stay));
    assert!(screen.picker.is_none());
    assert_eq!(screen.canvas.color("a"), Some(0));
    assert!(!draw(&screen, 140, 40, false).contains("Color of a"));
    // So does the picker's own key.
    press(&mut screen, KeyCode::Char('c'));
    press(&mut screen, KeyCode::Right);
    press(&mut screen, KeyCode::Char('c'));
    assert!(screen.picker.is_none());
    assert_eq!(screen.canvas.color("a"), Some(0));
    // Enter on the color it has closes it, sending nothing.
    press(&mut screen, KeyCode::Char('c'));
    press(&mut screen, KeyCode::Enter);
    assert!(screen.picker.is_none());
    std::thread::sleep(Duration::from_millis(50));
    assert!(colorings(&log).is_empty(), "{:?}", log.lock().unwrap());
    // Enter on another applies it through the worker, the frame
    // showing it meanwhile; the board is read again once it is saved.
    press(&mut screen, KeyCode::Char('c'));
    press(&mut screen, KeyCode::Right);
    press(&mut screen, KeyCode::Right);
    press(&mut screen, KeyCode::Enter);
    assert!(screen.picker.is_none());
    assert_eq!(screen.canvas.color("a"), Some(2));
    assert_eq!(
        wait(&log, "canvas_color"),
        json!({"project": "a", "color": 2})
    );
    for _ in 0..400 {
        screen.poll();
        if screen.saving.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(screen.saving.is_empty());
    assert_eq!(screen.status, None);
    assert_eq!(screen.canvas.color("a"), Some(2));
    assert_eq!(colorings(&log).len(), 1);
}

#[test]
fn the_menu_and_a_right_click_on_a_header_open_the_picker() {
    let (mut screen, _, log) = screen();
    draw(&screen, 140, 40, false);
    // The menu's item opens it for the window's project, as c does.
    press(&mut screen, KeyCode::Char('a'));
    let text = draw(&screen, 140, 40, false);
    let line = text
        .lines()
        .find(|line| line.contains("Project color…"))
        .unwrap();
    let after = &line[line.find("Project color…").unwrap() + "Project color…".len()..];
    assert!(after.trim_start().starts_with("c "), "{text}");
    press(&mut screen, KeyCode::Char('c'));
    assert!(screen.menu.is_none());
    assert_eq!(screen.picker.as_ref().unwrap().project, "a");
    press(&mut screen, KeyCode::Esc);
    press(&mut screen, KeyCode::Char('a'));
    let item = MENU
        .iter()
        .position(|(action, _)| *action == Action::ProjectColor)
        .unwrap();
    while screen.menu.as_ref().unwrap().selected != item {
        press(&mut screen, KeyCode::Down);
    }
    press(&mut screen, KeyCode::Enter);
    assert_eq!(screen.picker.as_ref().unwrap().project, "a");
    press(&mut screen, KeyCode::Esc);
    // A right-click on the frame's header opens it there, keeping the
    // selection.
    let click = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    let text = draw(&screen, 140, 40, false);
    let (row, line) = text
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains("● a "))
        .unwrap();
    let column = line[..line.find("● a ").unwrap()].chars().count() as u16;
    let selected = screen.canvas.selected().unwrap().key.clone();
    screen.mouse(click(
        MouseEventKind::Down(MouseButton::Right),
        column + 2,
        row as u16,
    ));
    assert_eq!(screen.picker.as_ref().unwrap().project, "a");
    assert_eq!(screen.canvas.selected().unwrap().key, selected);
    // The pointer over a swatch chooses it; a click elsewhere in the
    // picker keeps it open, and outside it puts the color back.
    draw(&screen, 140, 40, false);
    let swatches = screen.swatches.borrow().clone();
    let (area, color) = swatches[9];
    screen.mouse(click(MouseEventKind::Moved, area.x + 2, area.y + 1));
    assert_eq!(screen.picker.as_ref().unwrap().selected, color);
    assert_eq!(screen.canvas.color("a"), Some(9));
    let picker = screen.picker_area.get();
    screen.mouse(click(
        MouseEventKind::Down(MouseButton::Left),
        picker.x + 1,
        picker.bottom() - 2,
    ));
    assert!(screen.picker.is_some());
    screen.mouse(click(
        MouseEventKind::Down(MouseButton::Left),
        picker.x.saturating_sub(2),
        picker.y,
    ));
    assert!(screen.picker.is_none());
    assert_eq!(screen.canvas.color("a"), Some(0));
    assert!(colorings(&log).is_empty());
    // A click on a swatch applies its color.
    screen.mouse(click(
        MouseEventKind::Down(MouseButton::Right),
        column + 2,
        row as u16,
    ));
    draw(&screen, 140, 40, false);
    let (area, color) = screen.swatches.borrow()[4];
    screen.mouse(click(
        MouseEventKind::Down(MouseButton::Left),
        area.x + 3,
        area.y + 1,
    ));
    assert!(screen.picker.is_none());
    assert_eq!(
        wait(&log, "canvas_color"),
        json!({"project": "a", "color": color})
    );
    assert_eq!(screen.canvas.color("a"), Some(4));
}

#[test]
fn a_refused_color_shows_the_error_and_the_workers_color() {
    let (mut screen, sender, _) = screen();
    draw(&screen, 140, 40, false);
    screen.canvas.hold_color("a", 5);
    let (result, receiver) = mpsc::channel();
    result
        .send((
            Change::Color("a".into()),
            Err("unknown method canvas_color".into()),
        ))
        .unwrap();
    screen.saving.push(receiver);
    screen.poll();
    assert_eq!(screen.canvas.color("a"), Some(0));
    assert_eq!(
        screen.status,
        Some((
            "Not saved, and not tried again: unknown method canvas_color".into(),
            true
        ))
    );
    // A picker whose project leaves the board closes.
    press(&mut screen, KeyCode::Char('c'));
    assert!(screen.picker.is_some());
    let mut empty = board();
    empty["windows"] = json!([]);
    empty["frames"] = json!([]);
    sender
        .send(Read {
            canvas: Ok(empty),
            overview: Ok(overview()),
            teams: None,
        })
        .unwrap();
    screen.poll();
    assert!(screen.picker.is_none());
    assert_eq!(
        screen.status,
        Some(("a left the board; its color picker closed.".into(), true))
    );
}

/// The board with a schedule's note above its windows and an ended
/// agent beside them.
fn origins() -> Value {
    let mut board = board();
    board["windows"].as_array_mut().unwrap().push(json!(
            {"key":"k9","title":"Planner","provider":"claude","project":"a","state":"exited","updated_ms":9,"pane":"","conversation_key":"k9","exited":true,"x":168,"y":0,"w":80,"h":24}
        ));
    board["notes"] = json!([
        {"key":"schedule:daily:a","kind":"schedule","id":"daily","title":"daily","detail":"Report","project":"a","x":0,"y":-30,"w":80,"h":6}
    ]);
    board
}

#[test]
fn a_note_opens_its_schedule_and_nothing_else() {
    let (mut screen, sender, log) = screen();
    sender
        .send(Read {
            canvas: Ok(origins()),
            overview: Ok(overview()),
            teams: None,
        })
        .unwrap();
    screen.poll();
    draw(&screen, 200, 50, false);
    assert_eq!(screen.canvas.selected().unwrap().key, "k3");
    press(&mut screen, KeyCode::Up);
    assert_eq!(screen.canvas.selected().unwrap().schedule(), Some("daily"));
    assert!(matches!(
        press(&mut screen, KeyCode::Enter),
        Outcome::Open(Entry::Schedule(id)) if id == "daily"
    ));
    // An agent's keys say what the note is, and send nothing.
    for key in ['S', 'x', 'i', 'a', 'R'] {
        assert!(
            matches!(press(&mut screen, KeyCode::Char(key)), Outcome::Stay),
            "{key}"
        );
        assert!(
            screen
                .status
                .as_ref()
                .is_some_and(|(text, _)| text.contains("A schedule started")),
            "{key}: {:?}",
            screen.status
        );
        assert!(screen.prompt.is_none() && screen.menu.is_none(), "{key}");
    }
    assert!(screen.typing_target().is_none());
    // Its project's color is chosen from it too.
    press(&mut screen, KeyCode::Char('c'));
    assert_eq!(screen.picker.as_ref().unwrap().project, "a");
    press(&mut screen, KeyCode::Esc);
    // A click on its body opens it.
    screen.canvas.full_size();
    draw(&screen, 200, 50, false);
    let note = screen.canvas.selected_area().unwrap();
    assert_eq!(note.height, 6);
    assert!(matches!(
        screen.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: note.x + 5,
            row: note.y + 3,
            modifiers: KeyModifiers::empty(),
        }),
        Outcome::Open(Entry::Schedule(id)) if id == "daily"
    ));
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
}

#[test]
fn an_ended_agent_is_restored_or_deleted_and_takes_no_input() {
    let (mut screen, sender, log) = screen();
    sender
        .send(Read {
            canvas: Ok(origins()),
            overview: Ok(overview()),
            teams: None,
        })
        .unwrap();
    screen.poll();
    draw(&screen, 200, 50, false);
    press(&mut screen, KeyCode::Right);
    press(&mut screen, KeyCode::Right);
    assert_eq!(screen.canvas.selected().unwrap().key, "k9");
    let text = draw(&screen, 200, 50, false);
    assert!(text.contains("Planner · ended"), "{text}");
    assert!(
        text.contains("Enter\u{a0}restore") && text.contains("x\u{a0}delete"),
        "{text}"
    );
    assert!(screen.typing_target().is_none());
    assert!(matches!(
        press(&mut screen, KeyCode::Enter),
        Outcome::Open(Entry::Ended(key)) if key == "k9"
    ));
    assert!(matches!(
        press(&mut screen, KeyCode::Char('x')),
        Outcome::Act(Action::Close, Entry::Ended(key)) if key == "k9"
    ));
    // Messages, typing, interrupts, and the tree's other actions are
    // refused before anything is sent.
    let keys: Keys = toml::from_str("interrupt = ['I']").unwrap();
    for key in [
        KeyCode::Char('i'),
        KeyCode::Char('S'),
        KeyCode::Char('R'),
        KeyCode::Char('s'),
        KeyCode::Char('I'),
        KeyCode::Enter,
    ] {
        let event = KeyEvent::new(
            key,
            if key == KeyCode::Enter {
                KeyModifiers::SHIFT
            } else {
                KeyModifiers::empty()
            },
        );
        assert!(matches!(screen.key(event, &keys), Outcome::Stay), "{key:?}");
        assert_eq!(
            screen.status,
            Some(("Planner has ended; open it to restore it.".into(), true)),
            "{key:?}"
        );
    }
    assert!(screen.prompt.is_none());
    // Its menu restores it, colors its project, or deletes it.
    press(&mut screen, KeyCode::Char('a'));
    let text = draw(&screen, 200, 50, false);
    for row in ["Restore its conversation", "Delete it from the history"] {
        assert!(text.contains(row), "{row}\n{text}");
    }
    let items = menu_items("exited", false, true);
    let enabled: Vec<Action> = items
        .iter()
        .filter(|(_, _, enabled)| *enabled)
        .map(|(action, _, _)| *action)
        .collect();
    assert_eq!(
        enabled,
        [Action::Confirm, Action::ProjectColor, Action::Close]
    );
    press(&mut screen, KeyCode::Down);
    press(&mut screen, KeyCode::Down);
    assert!(matches!(
        press(&mut screen, KeyCode::Enter),
        Outcome::Act(Action::Close, Entry::Ended(key)) if key == "k9"
    ));
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
}

#[test]
fn the_exited_key_shows_every_ended_agent_on_the_board() {
    let (mut screen, _, log) = screen();
    draw(&screen, 140, 40, false);
    assert!(draw(&screen, 140, 40, false).contains("e\u{a0}ended"));
    press(&mut screen, KeyCode::Char('e'));
    assert!(screen.ended.load(Ordering::Acquire));
    assert_eq!(
        screen.status,
        Some(("The board shows every recently ended agent.".into(), false))
    );
    // Moves and tidies go with the board they were made on.
    press(&mut screen, KeyCode::Char('m'));
    press(&mut screen, KeyCode::Down);
    press(&mut screen, KeyCode::Enter);
    let step = screen.canvas.nudge_step(false);
    assert_eq!(
        wait(&log, "canvas_move"),
        json!({"exited": true, "moves":[{"key":"k3","x":0,"y":step.1}]})
    );
    press(&mut screen, KeyCode::Char('T'));
    press(&mut screen, KeyCode::Enter);
    assert_eq!(wait(&log, "canvas_tidy"), json!({"exited": true}));
    // Again, only the ended agents that started live ones.
    log.lock().unwrap().clear();
    press(&mut screen, KeyCode::Char('e'));
    assert!(!screen.ended.load(Ordering::Acquire));
    press(&mut screen, KeyCode::Char('m'));
    press(&mut screen, KeyCode::Down);
    press(&mut screen, KeyCode::Enter);
    assert!(
        !wait(&log, "canvas_move")
            .as_object()
            .unwrap()
            .contains_key("exited")
    );
}

#[test]
fn the_panel_toggles_and_takes_the_keyboard() {
    let (mut screen, _, _) = screen();
    draw(&screen, 200, 50, false);
    // g moves to the panel, whose selection the board follows.
    press(&mut screen, KeyCode::Char('g'));
    assert!(screen.listing());
    assert!(matches!(
        press(&mut screen, KeyCode::Enter),
        Outcome::Open(Entry::Agent { pid: 3, .. })
    ));
    press(&mut screen, KeyCode::Char('o'));
    assert!(!draw(&screen, 200, 50, false).contains("Coming up"));
    assert!(!screen.listing());
    press(&mut screen, KeyCode::Char('o'));
    assert!(draw(&screen, 200, 50, false).contains("Coming up"));
    // The keys come from the configuration.
    press(&mut screen, KeyCode::Char('?'));
    let help = draw(&screen, 200, 50, false);
    assert!(
        help.contains("Overview keys") && help.contains("Lay every window out again"),
        "{help}"
    );
    press(&mut screen, KeyCode::Esc);
    assert!(!screen.help);
}

#[test]
fn unavailable_tasks_say_why() {
    let (mut screen, sender, _) = screen();
    let mut overview = overview();
    overview["tasks"] = serde_json::json!({"available": false, "timezone": "UTC", "items": [],
        "pending": 0, "message": "hub timed out"});
    sender
        .send(Read {
            canvas: Ok(board()),
            overview: Ok(overview),
            teams: None,
        })
        .unwrap();
    screen.poll();
    let text = draw(&screen, 200, 50, false);
    assert!(
        text.contains("Personal tasks are unavailable: hub timed out"),
        "{text}"
    );
}

#[test]
fn times_read_briefly() {
    let now = DateTime::from_timestamp_millis(1_000_000_000_000).unwrap();
    assert_eq!(ago(1_000_000_000_000 - 30_000, now), "now");
    assert_eq!(ago(0, now), "");
    assert_eq!(ago(1_000_000_000_000 - 5 * 60_000, now), "5m");
    assert_eq!(ago(1_000_000_000_000 - 3 * 3_600_000, now), "3h");
    assert!(when(1_000_000_000_000 + 12 * 60_000, now).ends_with("(in 12m)"));
    // Beyond a week a weekday alone is ambiguous: the date shows.
    let far = DateTime::parse_from_rfc3339("2099-01-04T09:00:00Z").unwrap();
    assert!(when(far.timestamp_millis(), now).contains("2099"));
}
