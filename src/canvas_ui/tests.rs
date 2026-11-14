use super::*;
use serde_json::json;

/// Two projects: the Master orchestrating two agents in a second frame,
/// with the worker's frames as the contract computes them.
pub(crate) fn fixture() -> Value {
    json!({
        "as_of_ms": 0,
        "windows": [
            {"key":"m","title":"Master","provider":"claude","project":"home","state":"running","detail":"","updated_ms":3,"pane":"%1","pid":11,"process_key":"pm","conversation_key":"m","x":0,"y":0,"w":80,"h":24},
            {"key":"a","parent":"m","title":"Web app","provider":"codex","project":"shop","state":"question","detail":"","updated_ms":2,"pane":"%2","pid":12,"process_key":"pa","conversation_key":"a","x":90,"y":0,"w":80,"h":24},
            {"key":"b","parent":"m","title":"API","provider":"omp","project":"shop","state":"idle","detail":"","updated_ms":1,"pane":"","pid":13,"process_key":"pb","conversation_key":"b","x":174,"y":0,"w":80,"h":24,
             "peek":[{"owner":true,"response":false,"text":"Add the orders endpoint","ts_ms":0},{"owner":false,"response":false,"text":"Added it with tests.","ts_ms":0}]},
        ],
        "frames": [
            {"project":"home","state":"running","x":-2,"y":-3,"w":84,"h":28},
            {"project":"shop","state":"attention","color":6,"x":88,"y":-3,"w":168,"h":28},
        ],
    })
}

/// The worker's tree: the Master's frame on top, two projects under it
/// side by side, 16 columns apart, 10 rows below, and centered under it.
fn tree() -> Value {
    json!({
        "as_of_ms": 0,
        "windows": [
            {"key":"m","title":"Master","provider":"claude","project":"home","state":"running","updated_ms":3,"pane":"","pid":11,"process_key":"pm","x":0,"y":0,"w":80,"h":24},
            {"key":"a","title":"API","provider":"codex","project":"api","state":"idle","updated_ms":2,"pane":"","pid":12,"process_key":"pa","x":-50,"y":38,"w":80,"h":24},
            {"key":"w","title":"Web","provider":"omp","project":"web","state":"question","updated_ms":1,"pane":"","pid":13,"process_key":"pw","x":50,"y":38,"w":80,"h":24},
        ],
        "frames": [
            {"project":"home","state":"running","color":0,"x":-2,"y":-3,"w":84,"h":28},
            {"project":"api","state":"ready","color":6,"parent":"home","x":-52,"y":35,"w":84,"h":28},
            {"project":"web","state":"attention","color":3,"parent":"home","x":48,"y":35,"w":84,"h":28},
        ],
    })
}

pub(crate) fn canvas() -> Canvas {
    let mut canvas = Canvas::new();
    canvas.update(Board::parse(&fixture()).unwrap());
    canvas
}

fn render(
    canvas: &Canvas,
    width: u16,
    height: u16,
    shots: &HashMap<String, Result<Preview, String>>,
) -> (Buffer, Drawn) {
    render_teams(canvas, width, height, shots, &Default::default())
}

fn render_teams(
    canvas: &Canvas,
    width: u16,
    height: u16,
    shots: &HashMap<String, Result<Preview, String>>,
    teams: &muxscope_ui_common::team::Roster,
) -> (Buffer, Drawn) {
    let icons = IconSet::detect(crate::chooser_config::Icons::Text);
    let mut buffer = Buffer::empty(Rect::new(0, 0, width, height));
    let ctx = Ctx {
        icons: &icons,
        shots,
        focused: true,
        typing: false,
        hints: &HashMap::new(),
        teams,
    };
    let area = buffer.area;
    let drawn = canvas.draw(&mut buffer, area, &ctx);
    (buffer, drawn)
}

fn lines(buffer: &Buffer) -> Vec<String> {
    (0..buffer.area.height)
        .map(|row| {
            (0..buffer.area.width)
                .map(|column| buffer[(column, row)].symbol().to_owned())
                .collect()
        })
        .collect()
}

#[test]
fn windows_tag_managers_and_name_each_members_manager() {
    let mut teams = muxscope_ui_common::team::Roster::default();
    teams.add("a", true, &[], "Web app");
    teams.add("b", false, &["a".into()], "API");
    let (buffer, _) = render_teams(&canvas(), 220, 60, &HashMap::new(), &teams);
    let text = lines(&buffer);
    assert!(
        text.iter().any(|line| line.contains("[Manager] Web app")),
        "{text:#?}"
    );
    assert!(
        text.iter().any(|line| line.contains("API ↳ Web app")),
        "{text:#?}"
    );
    // Without the manager listed, no member tag.
    let mut stray = muxscope_ui_common::team::Roster::default();
    stray.add("b", false, &["a".into()], "API");
    let (buffer, _) = render_teams(&canvas(), 220, 60, &HashMap::new(), &stray);
    assert!(!lines(&buffer).iter().any(|line| line.contains('↳')));
}

#[test]
fn a_muted_agents_window_is_marked_beside_its_state() {
    let mut fixture = fixture();
    let windows = fixture["windows"].as_array_mut().unwrap();
    windows[0]["muted"] = true.into();
    let title = windows[0]["title"].as_str().unwrap().to_owned();
    let mut canvas = Canvas::new();
    canvas.update(Board::parse(&fixture).unwrap());
    assert!(canvas.windows[0].muted && !canvas.windows[1].muted);
    let (buffer, _) = render(&canvas, 220, 60, &HashMap::new());
    let muted = IconSet::detect(crate::chooser_config::Icons::Text).get(Icon::Muted);
    let text = lines(&buffer);
    let line = text
        .iter()
        .find(|line| line.contains(&title))
        .unwrap_or_else(|| panic!("{title}: {text:?}"));
    let at = line.find(&title).unwrap();
    assert!(line[..at].contains(muted), "{line}");
    assert_eq!(text.iter().filter(|line| line.contains(muted)).count(), 1);
}

#[test]
fn frames_are_recomputed_as_the_worker_computes_them() {
    let board = Board::parse(&fixture()).unwrap();
    for frame in &board.frames {
        let members = board.windows.iter().filter(|w| w.project == frame.project);
        assert_eq!(
            frame_around(members),
            Some(frame.cells),
            "{}",
            frame.project
        );
    }
    assert_eq!(board.windows[1].parent.as_deref(), Some("m"));
    assert_eq!(board.windows[2].peek.len(), 2);
}

#[test]
fn the_board_draws_frames_windows_edges_and_the_minimap() {
    let mut canvas = canvas();
    // A pane's live terminal fills its window at 100%.
    let mut shots = HashMap::new();
    shots.insert(
        "%2".to_owned(),
        Ok(Preview::new(
            "$ cargo test\nrunning 3 tests\n",
            100,
            30,
            0,
            1,
            true,
        )),
    );
    let (buffer, drawn) = render(&canvas, 260, 60, &shots);
    let text = lines(&buffer).join("\n");
    // Fitted: 260 columns hold both frames at 100%.
    assert_eq!(canvas.zoom(), 1.0);
    assert!(text.contains("● home"), "{text}");
    assert!(text.contains("● shop"), "{text}");
    assert!(text.contains("Web app"));
    assert!(text.contains("running 3 tests"), "{text}");
    // Outside tmux, an agent's newest messages show instead.
    assert!(text.contains("› Add the orders endpoint"));
    assert!(text.contains("Added it with tests."));
    // The Master's line to the agents it launched, beside it, ends in arrows.
    assert!(text.contains('▶'), "{text}");
    // The minimap in the bottom-right corner outlines the view.
    let rows = lines(&buffer);
    let map = canvas.map.get().unwrap();
    assert!(map.inner.x > 200 && map.inner.bottom() == 59, "{map:?}");
    assert!(
        rows[usize::from(map.inner.y)..usize::from(map.inner.bottom())]
            .iter()
            .any(|row| row.contains('┘')),
        "{text}"
    );
    // Both children's arrowheads show, though one line runs on past the
    // first, the selected one, whose border is thick.
    assert!(text.contains("┼▶┃") && text.contains("─▶│"), "{text}");
    // The header's dot shows the frame's most urgent state, the shop's
    // question; its name and border are the project's own color.
    let header = rows.iter().position(|row| row.contains("● shop")).unwrap();
    let column = rows[header]
        .find("● shop")
        .map(|at| rows[header][..at].chars().count())
        .unwrap();
    assert_eq!(buffer[(column as u16, header as u16)].fg, RED);
    let shop = project_color(6);
    assert_eq!(buffer[(column as u16 + 2, header as u16)].fg, shop);
    assert_eq!(buffer[(column as u16 - 2, header as u16)].symbol(), "│");
    assert_eq!(buffer[(column as u16 - 2, header as u16)].fg, shop);
    // Without a color from the worker, a frame takes the first.
    let home = rows.iter().position(|row| row.contains("● home")).unwrap();
    let column = rows[home]
        .find("● home")
        .map(|at| rows[home][..at].chars().count())
        .unwrap();
    assert_eq!(
        buffer[(column as u16 + 2, home as u16)].fg,
        project_color(0)
    );
    // Frames without a parent stand alone: no tee joins a line to them.
    assert!(!text.contains('┬') && !text.contains('┴'), "{text}");
    assert!(drawn.panes.contains(&("%2".to_owned(), 12)));
    // Selected first: the agent with a question, its terminal on screen.
    assert_eq!(canvas.selected().unwrap().key, "a");
    assert!(!drawn.terminal.is_empty());
    // It stands out: its top row a solid bar, its title dark on it, the
    // others' titles on their thin borders.
    let bar = |title: &str| {
        let row = rows.iter().position(|row| row.contains(title)).unwrap();
        let column = rows[row][..rows[row].find(title).unwrap()].chars().count();
        (
            buffer[(column as u16, row as u16)].clone(),
            rows[row].clone(),
        )
    };
    let (cell, row) = bar("Web app");
    assert_eq!((cell.fg, cell.bg), (BG, BLUE), "{row}");
    assert!(!row.contains('━') && !row.contains('┏'), "{row}");
    let (cell, row) = bar("API");
    assert_ne!(cell.bg, BLUE, "{row}");
    assert!(row.contains("╭ ○ pi API ─"), "{row}");
    canvas.step(1, 0);
    assert_eq!(canvas.selected().unwrap().key, "b");
}

#[test]
fn project_colors_turn_around_the_hue_circle_and_read_on_the_board() {
    assert_eq!(hsl(0.0, 1.0, 0.5), Color::Rgb(255, 0, 0));
    assert_eq!(hsl(120.0, 1.0, 0.5), Color::Rgb(0, 255, 0));
    assert_eq!(hsl(240.0, 1.0, 0.5), Color::Rgb(0, 0, 255));
    // Color 0 is hue 45, an amber; 6 is half the circle on, a blue.
    let Color::Rgb(r, g, b) = project_color(0) else {
        unreachable!()
    };
    assert!(r > g && g > b, "{r} {g} {b}");
    let Color::Rgb(r, g, b) = project_color(6) else {
        unreachable!()
    };
    assert!(b > g && g > r, "{r} {g} {b}");
    assert_eq!(project_color(12), project_color(0));
    // Every one stands out from the board's background.
    let luminance = |color: Color| {
        let Color::Rgb(r, g, b) = color else {
            unreachable!()
        };
        let linear = |channel: u8| {
            let value = f64::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    };
    let colors: HashSet<_> = (0..12)
        .map(|color| {
            let shade = project_color(color);
            let contrast = (luminance(shade) + 0.05) / (luminance(BG) + 0.05);
            assert!(contrast > 6.0, "{color}: {contrast}");
            format!("{shade:?}")
        })
        .collect();
    assert_eq!(colors.len(), 12);
}

#[test]
fn tree_lines_join_each_frame_to_its_parent_and_follow_a_move() {
    let mut canvas = Canvas::new();
    canvas.update(Board::parse(&tree()).unwrap());
    let shots = HashMap::new();
    let (buffer, _) = render(&canvas, 200, 70, &shots);
    // Fitted at 100%: board column x shows at x + 60, row y at y + 5.
    let view = canvas.view.get();
    assert_eq!((view.x, view.y, view.zoom), (-60.0, -5.0, 1.0));
    let at = |buffer: &Buffer, x: u16, y: u16| buffer[(x, y)].symbol().to_owned();
    let line = tint(project_color(0), TREE_LINE);
    // Down from the middle of the Master's frame's bottom edge, halfway,
    // across to each child, and down into the middle of its top edge.
    assert_eq!(at(&buffer, 100, 29), "┬");
    assert_eq!(buffer[(100, 29)].fg, project_color(0));
    for row in 30..34 {
        assert_eq!(at(&buffer, 100, row), "│", "{row}");
        assert_eq!(buffer[(100, row)].fg, line);
    }
    assert_eq!(at(&buffer, 100, 34), "┴");
    assert_eq!(at(&buffer, 50, 34), "╭");
    assert_eq!(at(&buffer, 75, 34), "─");
    assert_eq!(at(&buffer, 150, 34), "╮");
    assert_eq!(at(&buffer, 125, 34), "─");
    assert_eq!(buffer[(125, 34)].fg, line);
    for row in 35..40 {
        assert_eq!(at(&buffer, 50, row), "│", "{row}");
        assert_eq!(at(&buffer, 150, row), "│", "{row}");
    }
    assert_eq!(at(&buffer, 50, 40), "┴");
    assert_eq!(buffer[(50, 40)].fg, project_color(6));
    assert_eq!(at(&buffer, 150, 40), "┴");
    assert_eq!(buffer[(150, 40)].fg, project_color(3));
    // Each frame in its own color, in the minimap too.
    let map = canvas.map.get().unwrap();
    let fills: HashSet<Color> = buffer
        .content()
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            let position = buffer.pos_of(*index);
            map.inner.contains(Position::new(position.0, position.1))
        })
        .map(|(_, cell)| cell.bg)
        .collect();
    for color in [0, 6, 3] {
        assert!(fills.contains(&tint(project_color(color), 0.55)), "{color}");
    }

    // Moving the API's frame 10 right and 2 down moves its line with it.
    canvas.select("a");
    assert!(canvas.start_move(true));
    canvas.nudge(10, 2);
    let (buffer, _) = render(&canvas, 200, 70, &shots);
    assert_eq!(canvas.view.get(), view);
    assert_eq!(at(&buffer, 100, 29), "┬");
    // The Web's line still turns at row 34; the API's now at 35.
    assert_eq!(at(&buffer, 100, 34), "├");
    assert_eq!(at(&buffer, 100, 35), "╯");
    assert_eq!(at(&buffer, 60, 35), "╭");
    assert_eq!(at(&buffer, 60, 42), "┴");
    assert_eq!(buffer[(60, 42)].fg, project_color(6));
    assert_eq!(ways(&at(&buffer, 50, 34)), None, "the old line is gone");
    // Put back, it is where it was.
    canvas.cancel_move();
    let (buffer, _) = render(&canvas, 200, 70, &shots);
    assert_eq!(at(&buffer, 100, 34), "┴");
    assert_eq!(at(&buffer, 50, 40), "┴");

    // A parent no longer on the board joins nothing.
    let mut board = Board::parse(&tree()).unwrap();
    board.frames[2].parent = Some("gone".into());
    canvas.update(board);
    let (buffer, _) = render(&canvas, 200, 70, &shots);
    assert_eq!(at(&buffer, 100, 34), "╯");
    assert_eq!(at(&buffer, 150, 40), "─");
}

/// A schedule's note above the agent it started, and an ended agent
/// that started a live one, as the worker sends them.
fn origins() -> Value {
    json!({
        "as_of_ms": 0,
        "windows": [
            {"key":"w","parent":"schedule:daily:work","title":"Report","provider":"codex","project":"work","state":"running","updated_ms":2,"pane":"%5","pid":15,"process_key":"pw","x":0,"y":9,"w":80,"h":24},
            {"key":"old","title":"Planner","provider":"claude","project":"work","state":"exited","updated_ms":5,"pane":"","conversation_key":"old","exited":true,"x":84,"y":0,"w":80,"h":24,
             "peek":[{"owner":true,"response":false,"text":"Plan the release","ts_ms":0}]},
            {"key":"h","parent":"old","title":"Helper","provider":"omp","project":"work","state":"idle","updated_ms":1,"pane":"%6","pid":16,"process_key":"ph","x":84,"y":27,"w":80,"h":24},
        ],
        "notes": [
            {"key":"schedule:daily:work","kind":"schedule","id":"daily","title":"daily","detail":"Write the daily report","project":"work","x":0,"y":0,"w":80,"h":6},
        ],
        "frames": [{"project":"work","state":"running","color":3,"x":-2,"y":-3,"w":168,"h":55}],
    })
}

#[test]
fn a_shared_project_is_its_own_frame_named_with_its_sharer() {
    let shared = muxscope_protocol::peer_key(
        "georgi",
        &muxscope_protocol::machine_key(
            "groceries",
            &muxscope_protocol::process_key("boot", "claude", 170, "1"),
        )
        .unwrap(),
    )
    .unwrap();
    let board = Board::parse(&json!({
            "windows": [
                {"key":"mine","title":"Mine","provider":"claude","project":"groceries","state":"idle",
                 "pane":"%1","pid":11,"process_key":"pm","x":0,"y":3,"w":80,"h":24},
                {"key":"theirs","title":"Theirs","provider":"claude","project":"groceries","state":"running",
                 "pane":"","pid":0,"process_key":shared,"machine":{"name":"groceries","state":"running"},
                 "shared":{"by":"Georgi","person":"georgi","key":"k","state":"linked"},
                 "peek":[{"owner":true,"response":false,"text":"Muxscope: from \"Ana\". Buy milk","ts_ms":0}],
                 "x":90,"y":3,"w":80,"h":24},
            ],
            "frames": [
                {"project":"groceries","state":"ready","color":1,"x":-2,"y":0,"w":84,"h":28},
                {"project":"groceries","person":"georgi","shared_by":"Georgi","state":"running",
                 "color":4,"x":88,"y":0,"w":84,"h":28},
            ],
        }))
        .unwrap();
    assert_eq!(board.windows[0].project, "groceries");
    assert_eq!(board.windows[1].project, "groceries ⇄ Georgi");
    assert!(crate::machines_ui::is_handle(board.windows[1].pid));
    let mut canvas = Canvas::new();
    canvas.update(board);
    assert_eq!(canvas.frames.len(), 2);
    assert_eq!(canvas.color("groceries ⇄ Georgi"), Some(4));
    assert_eq!(canvas.shared("groceries"), None);
    assert_eq!(
        canvas.shared("groceries ⇄ Georgi"),
        Some(&("georgi".to_owned(), "groceries".to_owned()))
    );
}

#[test]
fn notes_and_ended_agents_show_what_started_each_window() {
    let board = Board::parse(&origins()).unwrap();
    let note = board
        .windows
        .iter()
        .find(|w| w.key == "schedule:daily:work")
        .unwrap();
    assert_eq!(
        note.note,
        Some(Note {
            kind: "schedule".into(),
            id: "daily".into(),
            detail: "Write the daily report".into()
        })
    );
    assert_eq!(
        (note.schedule(), note.live(), note.cells().h),
        (Some("daily"), false, 6)
    );
    let old = board.windows.iter().find(|w| w.key == "old").unwrap();
    assert!(old.exited && !old.live() && old.schedule().is_none());
    assert_eq!(frame_around(&board.windows), Some(board.frames[0].cells));
    let mut canvas = Canvas::new();
    canvas.update(board);
    // A live agent is selected first, though an ended one is newer.
    assert_eq!(canvas.selected().unwrap().key, "w");
    let mut shots = HashMap::new();
    for pane in ["%5", "%6"] {
        shots.insert(
            pane.to_owned(),
            Ok(Preview::new("live terminal\n", 80, 24, 0, 1, true)),
        );
    }
    let (buffer, drawn) = render(&canvas, 200, 70, &shots);
    let text = lines(&buffer).join("\n");
    assert_eq!(canvas.zoom(), 1.0);
    // The note: a clock, its schedule, and its prompt's first line, in
    // the frame's color.
    let (area, view) = (canvas.area.get(), canvas.view.get());
    let span = |key: &str| {
        view.screen(
            area,
            canvas
                .windows
                .iter()
                .find(|w| w.key == key)
                .unwrap()
                .cells(),
        )
    };
    let at = |x: i32, y: i32| &buffer[(x as u16, y as u16)];
    let note = span("schedule:daily:work");
    assert!(text.contains("╭ ◷ daily ─"), "{text}");
    assert!(text.contains("│Write the daily report"), "{text}");
    assert_eq!(at(note.x0, note.y0).symbol(), "╭");
    assert_eq!(at(note.x0, note.y0).fg, project_color(3));
    assert_eq!(
        at(note.x0 + 1, note.y0 + 1).bg,
        tint(project_color(3), 0.12)
    );
    // A line runs from it down to the agent it started.
    let report = span("w");
    assert_eq!(at(note.x0 + 40, note.y1).symbol(), "│");
    assert_eq!(at(note.x0 + 40, report.y0 - 1).symbol(), "▼");
    // The ended agent: dimmed and marked, its last prompt and no
    // terminal, with a line to the agent it started.
    let planner = span("old");
    assert!(text.contains("╭ · Claude Planner · ended ─"), "{text}");
    assert_eq!(at(planner.x0 + 13, planner.y0).fg, MUTED);
    assert!(text.contains("› Plan the release"), "{text}");
    assert_eq!(at(planner.x0 + 1, planner.y0 + 1).fg, MUTED);
    let helper = span("h");
    assert_eq!(at(helper.x0 + 40, helper.y0 - 1).symbol(), "▼");
    assert_eq!(
        drawn.panes,
        vec![("%6".to_owned(), 16), ("%5".to_owned(), 15)]
    );
    // Arrows select the note and the ended agent like any window.
    canvas.step(0, -1);
    assert_eq!(canvas.selected().unwrap().schedule(), Some("daily"));
    canvas.step(1, 0);
    assert_eq!(canvas.selected().unwrap().key, "old");
    // A note moves like a window.
    canvas.select("schedule:daily:work");
    assert!(canvas.start_move(false));
    canvas.nudge(-4, 0);
    assert_eq!(
        canvas.drop_move(),
        Some(vec![Move {
            key: "schedule:daily:work".into(),
            x: -4,
            y: 0
        }])
    );
}

#[test]
fn a_click_on_a_notes_body_opens_it_and_its_title_drags_it() {
    let mut canvas = Canvas::new();
    canvas.update(Board::parse(&origins()).unwrap());
    render(&canvas, 200, 70, &HashMap::new());
    let (area, view) = (canvas.area.get(), canvas.view.get());
    let note = view.screen(
        area,
        canvas
            .windows
            .iter()
            .find(|w| w.note.is_some())
            .unwrap()
            .cells(),
    );
    let click = |kind, column: i32, row: i32| MouseEvent {
        kind,
        column: column as u16,
        row: row as u16,
        modifiers: KeyModifiers::empty(),
    };
    let down = MouseEventKind::Down(MouseButton::Left);
    let up = MouseEventKind::Up(MouseButton::Left);
    assert_eq!(
        canvas.mouse(click(down, note.x0 + 5, note.y0 + 2)),
        Some(Gesture::Open)
    );
    assert_eq!(canvas.selected().unwrap().schedule(), Some("daily"));
    assert_eq!(canvas.mouse(click(up, note.x0 + 5, note.y0 + 2)), None);
    // Its title drags it; a click there alone moves nothing.
    canvas.select("w");
    assert_eq!(canvas.mouse(click(down, note.x0 + 5, note.y0)), None);
    assert_eq!(canvas.selected().unwrap().schedule(), Some("daily"));
    assert_eq!(canvas.mouse(click(up, note.x0 + 5, note.y0)), None);
    assert_eq!(canvas.mouse(click(down, note.x0 + 5, note.y0)), None);
    canvas.mouse(click(
        MouseEventKind::Drag(MouseButton::Left),
        note.x0 + 8,
        note.y0,
    ));
    assert_eq!(
        canvas.mouse(click(up, note.x0 + 8, note.y0)),
        Some(Gesture::Drop(vec![Move {
            key: "schedule:daily:work".into(),
            x: 3,
            y: 0
        }]))
    );
    // A click on a window's body only selects it.
    let report = view.screen(
        area,
        canvas
            .windows
            .iter()
            .find(|w| w.key == "w")
            .unwrap()
            .cells(),
    );
    assert_eq!(
        canvas.mouse(click(down, report.x0 + 5, report.y0 + 5)),
        None
    );
    assert_eq!(canvas.selected().unwrap().key, "w");
}

#[test]
fn small_zooms_show_newest_messages_or_lines_then_title_tiles() {
    let mut board = Board::parse(&fixture()).unwrap();
    board.windows[0].peek = vec![
        Message {
            owner: true,
            response: false,
            text: "Ship it".into(),
        },
        Message {
            owner: false,
            response: true,
            text: "Shipped the release.".into(),
        },
    ];
    let mut canvas = Canvas::new();
    canvas.update(board);
    let lines_of = |count: usize| {
        (1..=count)
            .map(|line| format!("\x1b[31mline {line:02}\x1b[0m\n"))
            .collect::<String>()
    };
    let mut shots = HashMap::new();
    for pane in ["%1", "%2"] {
        shots.insert(
            pane.to_owned(),
            Ok(Preview::new(&lines_of(20), 80, 24, 0, 20, true)),
        );
    }
    // At 100% each window shows its terminal.
    let (_, drawn) = render(&canvas, 300, 70, &shots);
    assert_eq!(canvas.zoom(), 1.0);
    assert_eq!(drawn.panes.len(), 2);
    canvas.zoom_step(false);
    assert_eq!(canvas.zoom(), 0.5);
    let (buffer, drawn) = render(&canvas, 300, 70, &shots);
    let text = lines(&buffer).join("\n");
    // Smaller, a window with messages shows the newest, and needs no
    // capture; a terminal shows its newest lines, in their colors.
    assert!(text.contains("› Ship it"), "{text}");
    assert!(text.contains("Shipped the"), "{text}");
    assert_eq!(drawn.panes, vec![("%2".to_owned(), 12)]);
    assert!(
        text.contains("line 20") && !text.contains("line 01"),
        "{text}"
    );
    let red = buffer
        .content()
        .iter()
        .any(|cell| cell.symbol() == "l" && cell.fg == Color::Indexed(1));
    assert!(red, "{text}");
    assert!(!text.contains('▀'), "{text}");
    // Far out, windows are tiles with their titles.
    canvas.zoom_step(false);
    canvas.zoom_step(false);
    assert_eq!(canvas.zoom(), MIN_ZOOM);
    canvas.zoom_step(false);
    assert_eq!(canvas.zoom(), MIN_ZOOM);
    let (buffer, drawn) = render(&canvas, 300, 70, &shots);
    assert!(drawn.panes.is_empty());
    let text = lines(&buffer).join("\n");
    assert!(text.contains("? Web app"), "{text}");
    canvas.zoom_step(true);
    assert_eq!(canvas.zoom(), 0.25);
}

#[test]
fn the_first_drawing_fits_every_window_however_far_out() {
    let mut board = Board::parse(&tree()).unwrap();
    // Two more projects far to the sides: no step fits the board.
    for (key, x) in [("far-left", -1500), ("far-right", 1500)] {
        let mut window = board.windows[1].clone();
        (window.key, window.process_key, window.project, window.x) =
            (key.into(), key.into(), key.into(), x);
        board.windows.push(window);
    }
    let mut canvas = Canvas::new();
    canvas.update(board);
    let (buffer, _) = render(&canvas, 120, 40, &HashMap::new());
    let fit = canvas.zoom();
    assert!(fit < MIN_ZOOM, "{fit}");
    let shown = canvas.view.get().visible(buffer.area);
    let bounds = canvas.bounds().unwrap();
    assert!(
        shown.x <= bounds.x
            && shown.right() >= bounds.right()
            && shown.y <= bounds.y
            && shown.bottom() >= bounds.bottom(),
        "{shown:?} {bounds:?}"
    );
    // Every window is on screen.
    assert_eq!(canvas.in_view().len(), canvas.windows().len());
    // Out is as far as fitting goes; in, the steps, and out again, fit.
    canvas.zoom_step(false);
    assert_eq!(canvas.zoom(), fit);
    canvas.zoom_step(true);
    assert_eq!(canvas.zoom(), MIN_ZOOM);
    canvas.zoom_step(false);
    assert_eq!(canvas.zoom(), fit);
}

#[test]
fn zooming_in_centers_the_selected_window() {
    let mut canvas = canvas();
    let area = Rect::new(0, 0, 200, 60);
    canvas.area.set(area);
    canvas.fit();
    canvas.select("b");
    canvas.zoom_step(false);
    // Looking elsewhere, zooming in still goes to the selected window.
    canvas.pan(-200, -50);
    canvas.zoom_step(true);
    let view = canvas.view.get();
    assert_eq!(view.zoom, 1.0);
    let window = canvas.selected().unwrap().cells();
    let (x, y) = window.center();
    let middle = view.point(area, area.width / 2, area.height / 2);
    assert!(
        (middle.0 - x).abs() <= 1.0 && (middle.1 - y).abs() <= 1.0,
        "{middle:?} {window:?}"
    );
}

#[test]
fn hints_go_on_the_windows_in_view_in_reading_order() {
    let mut board = Board::parse(&fixture()).unwrap();
    let mut low = board.windows[1].clone();
    (low.key, low.process_key, low.x, low.y) = ("c".into(), "pc".into(), 90, 30);
    board.windows.push(low);
    let mut canvas = Canvas::new();
    canvas.update(board);
    let icons = IconSet::detect(crate::chooser_config::Icons::Text);
    let mut buffer = Buffer::empty(Rect::new(0, 0, 300, 80));
    let area = buffer.area;
    canvas.settle(area);
    assert_eq!(canvas.in_view(), ["m", "a", "b", "c"]);
    let hints = HashMap::from([
        ("a".to_owned(), "1".to_owned()),
        ("c".to_owned(), "ab".to_owned()),
    ]);
    let ctx = Ctx {
        icons: &icons,
        shots: &HashMap::new(),
        focused: true,
        typing: false,
        hints: &hints,
        teams: &Default::default(),
    };
    canvas.draw(&mut buffer, area, &ctx);
    let view = canvas.view.get();
    for (key, hint) in [("a", "1"), ("c", "ab")] {
        let window = canvas.windows().iter().find(|w| w.key == key).unwrap();
        let span = view.screen(area, window.cells());
        for (index, letter) in hint.chars().enumerate() {
            let cell = &buffer[((span.x0 as u16) + index as u16, span.y0 as u16)];
            assert_eq!(cell.symbol(), letter.to_string(), "{key}");
            assert_eq!(cell.bg, YELLOW, "{key}");
        }
    }
    // Panned past, a window has no hint.
    canvas.pan(150, 0);
    assert_eq!(canvas.in_view(), ["a", "b", "c"]);
}

#[test]
fn zoom_and_fit_keep_the_board_in_view() {
    let canvas = canvas();
    let area = Rect::new(0, 0, 100, 30);
    canvas.area.set(area);
    canvas.fit();
    let view = canvas.view.get();
    // The board is 258 columns wide with its frames: a quarter fits it.
    assert!((view.zoom - 100.0 / 260.0).abs() < 1e-9, "{view:?}");
    let shown = view.visible(area);
    let bounds = canvas.bounds().unwrap();
    assert!(
        shown.x <= bounds.x && shown.right() >= bounds.right(),
        "{shown:?} {bounds:?}"
    );
    // Fit again: the selected window at 100%, whole.
    canvas.toggle_fit();
    let view = canvas.view.get();
    assert_eq!(view.zoom, 1.0);
    let shown = view.visible(area);
    let window = canvas.selected().unwrap().cells();
    assert!(
        shown.x <= window.x && shown.right() >= window.right(),
        "{shown:?}"
    );
    // A zoom step keeps the selected window's middle where it was.
    let before = view.point(area, 50, 15);
    canvas.zoom_step(false);
    let after = canvas.view.get();
    assert_eq!(after.zoom, 0.5);
    let moved = after.point(area, 50, 15);
    assert!(
        (before.0 - moved.0).abs() <= 2.0 && (before.1 - moved.1).abs() <= 2.0,
        "{before:?} {moved:?}"
    );
    // Panning moves by screen cells, in board cells at this zoom.
    canvas.pan(10, 0);
    assert_eq!(canvas.view.get().x, after.x + 20.0);
}

#[test]
fn arrows_select_the_nearest_window_that_way() {
    let mut board = Board::parse(&fixture()).unwrap();
    // A fourth window under the first two of the shop.
    let mut low = board.windows[1].clone();
    (low.key, low.process_key, low.x, low.y, low.state) =
        ("c".into(), "pc".into(), 130, 30, "running".into());
    board.windows.push(low);
    let mut canvas = Canvas::new();
    canvas.update(board);
    canvas.select("m");
    canvas.step(-1, 0);
    assert_eq!(canvas.selected().unwrap().key, "m");
    canvas.step(1, 0);
    assert_eq!(canvas.selected().unwrap().key, "a");
    canvas.step(0, 1);
    assert_eq!(canvas.selected().unwrap().key, "c");
    canvas.step(0, -1);
    assert_eq!(canvas.selected().unwrap().key, "a");
    canvas.step(1, 0);
    assert_eq!(canvas.selected().unwrap().key, "b");
    // With nothing below, down goes right, and with nothing above, up
    // goes left.
    canvas.step(0, 1);
    assert_eq!(canvas.selected().unwrap().key, "c");
    canvas.step(0, 1);
    assert_eq!(canvas.selected().unwrap().key, "b");
    canvas.select("a");
    canvas.step(0, -1);
    assert_eq!(canvas.selected().unwrap().key, "m");
    // Tab goes frame to frame.
    canvas.next_frame(false);
    assert_eq!(canvas.selected().unwrap().key, "a");
    canvas.next_frame(true);
    assert_eq!(canvas.selected().unwrap().key, "m");
}

#[test]
fn moves_save_their_places_follow_the_frame_and_undo() {
    let mut canvas = canvas();
    canvas.area.set(Rect::new(0, 0, 200, 60));
    canvas.select("a");
    assert!(canvas.start_move(false));
    let (dx, dy) = canvas.nudge_step(false);
    assert_eq!((dx, dy), (2, 1));
    canvas.nudge(dx, dy);
    canvas.nudge(dx * 5, 0);
    // The frame grows around the window as it moves.
    let shop = canvas.frames.iter().find(|f| f.project == "shop").unwrap();
    assert_eq!(
        shop.cells,
        Cells {
            x: 100,
            y: -3,
            w: 156,
            h: 29
        }
    );
    let moves = canvas.drop_move().unwrap();
    assert_eq!(
        moves,
        vec![Move {
            key: "a".into(),
            x: 102,
            y: 1
        }]
    );
    // Until the worker shows it, the window stays where it was dropped.
    canvas.update(Board::parse(&fixture()).unwrap());
    assert_eq!(
        (canvas.selected().unwrap().x, canvas.selected().unwrap().y),
        (102, 1)
    );
    // A frame moves as one.
    assert!(canvas.start_move(true));
    canvas.nudge(0, -4);
    let frame_moves = canvas.drop_move().unwrap();
    assert_eq!(
        frame_moves,
        vec![
            Move {
                key: "a".into(),
                x: 102,
                y: -3
            },
            Move {
                key: "b".into(),
                x: 174,
                y: -4
            },
        ]
    );
    // Escape puts a move back; nothing to save.
    assert!(canvas.start_move(false));
    canvas.nudge(9, 9);
    canvas.cancel_move();
    assert_eq!(canvas.selected().unwrap().y, -3);
    assert_eq!(canvas.drop_move(), None);
    // Undo returns the frame, then the window; redo replays them.
    assert_eq!(
        canvas.undo().unwrap(),
        vec![
            Move {
                key: "a".into(),
                x: 102,
                y: 1
            },
            Move {
                key: "b".into(),
                x: 174,
                y: 0
            },
        ]
    );
    assert_eq!(
        canvas.undo().unwrap(),
        vec![Move {
            key: "a".into(),
            x: 90,
            y: 0
        }]
    );
    assert_eq!(canvas.undo(), None);
    assert_eq!(
        canvas.redo().unwrap(),
        vec![Move {
            key: "a".into(),
            x: 102,
            y: 1
        }]
    );
    // A refused move shows the worker's place again.
    canvas.failed(&[Move {
        key: "a".into(),
        x: 102,
        y: 1,
    }]);
    assert_eq!(canvas.selected().unwrap().x, 90);
}

#[test]
fn dragging_a_title_moves_its_window_and_empty_space_pans() {
    let mut canvas = canvas();
    let shots = HashMap::new();
    render(&canvas, 260, 60, &shots);
    let area = canvas.area.get();
    let view = canvas.view.get();
    let span = view.screen(area, canvas.windows[0].cells());
    let event = |kind, column, row| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::empty(),
    };
    let (column, row) = (span.x0 as u16 + 5, span.y0 as u16);
    assert_eq!(
        canvas.mouse(event(MouseEventKind::Down(MouseButton::Left), column, row)),
        None
    );
    assert_eq!(canvas.selected().unwrap().key, "m");
    canvas.mouse(event(
        MouseEventKind::Drag(MouseButton::Left),
        column + 4,
        row + 2,
    ));
    let moves = canvas.mouse(event(
        MouseEventKind::Up(MouseButton::Left),
        column + 4,
        row + 2,
    ));
    assert_eq!(
        moves,
        Some(Gesture::Drop(vec![Move {
            key: "m".into(),
            x: 4,
            y: 2
        }]))
    );
    // A click below every frame drags the board.
    let before = canvas.view.get();
    canvas.mouse(event(MouseEventKind::Down(MouseButton::Left), 10, 50));
    canvas.mouse(event(MouseEventKind::Drag(MouseButton::Left), 20, 52));
    assert_eq!(
        canvas.mouse(event(MouseEventKind::Up(MouseButton::Left), 20, 52)),
        None
    );
    let after = canvas.view.get();
    assert_eq!((after.x, after.y), (before.x - 10.0, before.y - 2.0));
}

#[test]
fn a_right_click_selects_the_window_under_it_and_nothing_else() {
    let mut canvas = canvas();
    let shots = HashMap::new();
    render(&canvas, 260, 60, &shots);
    let (area, view) = (canvas.area.get(), canvas.view.get());
    let span = |canvas: &Canvas, key: &str| {
        let window = canvas.windows.iter().find(|w| w.key == key).unwrap();
        view.screen(area, window.cells())
    };
    let (api, master, shop) = (span(&canvas, "b"), span(&canvas, "m"), span(&canvas, "a"));
    assert_eq!(canvas.selected().unwrap().key, "a");
    // Inside the API window's body, well below its title.
    let (column, row) = (api.x0 as u16 + 10, api.y0 as u16 + 6);
    assert_eq!(canvas.context(column, row), Some(Spot::Window));
    assert_eq!(canvas.selected().unwrap().key, "b");
    assert_eq!(
        canvas.selected_area(),
        Some(Rect::new(
            api.x0 as u16,
            api.y0 as u16,
            api.width() as u16,
            api.height() as u16
        ))
    );
    // The Master's title row counts too.
    assert_eq!(
        canvas.context(master.x0 as u16 + 3, master.y0 as u16),
        Some(Spot::Window)
    );
    assert_eq!(canvas.selected().unwrap().key, "m");
    // A frame's header names its project, for its color, and keeps the
    // selection.
    assert_eq!(
        canvas.context(shop.x0 as u16 + 2, shop.y0 as u16 - 2),
        Some(Spot::Header("shop".into()))
    );
    assert_eq!(canvas.selected().unwrap().key, "m");
    // The empty board below every frame, a frame's side, and the
    // minimap take nothing and keep the selection.
    assert_eq!(canvas.context(10, 50), None);
    assert_eq!(canvas.context(api.x1 as u16 + 1, api.y0 as u16 + 6), None);
    let map = canvas.map.get().unwrap().inner;
    assert_eq!(canvas.context(map.x + 1, map.y + 1), None);
    assert_eq!(canvas.selected().unwrap().key, "m");
    // Nor does a window while a move is under way.
    assert!(canvas.start_move(false));
    assert_eq!(canvas.context(column, row), None);
    assert_eq!(canvas.selected().unwrap().key, "m");
}

#[test]
fn a_projects_color_previews_and_holds_until_the_worker_shows_it() {
    let mut canvas = canvas();
    let shop = |canvas: &Canvas| {
        canvas
            .frames
            .iter()
            .find(|f| f.project == "shop")
            .unwrap()
            .color
    };
    assert_eq!(canvas.color("shop"), Some(6));
    assert_eq!(canvas.color("gone"), None);
    // The picker's choice shows on the frame, and goes with it.
    canvas.preview_color(Some(("shop".into(), 9)));
    assert_eq!(shop(&canvas), 9);
    assert_eq!(canvas.color("home"), Some(0));
    canvas.update(Board::parse(&fixture()).unwrap());
    assert_eq!(shop(&canvas), 9, "a reread keeps the preview");
    canvas.preview_color(None);
    assert_eq!(shop(&canvas), 6);
    // Applied, it holds until the worker's board has it.
    canvas.hold_color("shop", 2);
    assert_eq!(canvas.color("shop"), Some(2));
    canvas.update(Board::parse(&fixture()).unwrap());
    assert_eq!(canvas.color("shop"), Some(2));
    let mut recolored = fixture();
    recolored["frames"][1]["color"] = json!(2);
    canvas.update(Board::parse(&recolored).unwrap());
    assert!(canvas.held.is_empty());
    assert_eq!(canvas.color("shop"), Some(2));
    // Refused, the frame shows the worker's again.
    canvas.update(Board::parse(&fixture()).unwrap());
    canvas.hold_color("shop", 4);
    canvas.color_failed("shop");
    assert_eq!(canvas.color("shop"), Some(6));
    // And it lets go after a while even when the worker never shows it.
    canvas.hold_color("shop", 4);
    canvas.held.get_mut("shop").unwrap().1 = Instant::now() - PENDING;
    canvas.update(Board::parse(&fixture()).unwrap());
    assert_eq!(canvas.color("shop"), Some(6));
}
