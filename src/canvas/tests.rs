use super::*;

#[test]
fn a_shared_project_is_named_apart() {
    let shared = shared_project("georgi", "groceries");
    assert_ne!(shared, "groceries");
    assert_eq!(split_shared(&shared), ("groceries", Some("georgi")));
    assert_eq!(split_shared("groceries"), ("groceries", None));
}

fn member(key: &str, project: &str) -> Member {
    Member {
        key: key.into(),
        process_key: format!("process-{key}"),
        project: project.into(),
        title: key.into(),
        parent: None,
        note: false,
    }
}

fn launched(key: &str, project: &str, by: &str) -> Member {
    Member {
        parent: Some(by.into()),
        ..member(key, project)
    }
}

fn rect(places: &HashMap<String, (i32, i32)>, key: &str) -> Rect {
    let (x, y) = places[key];
    Rect::window(x, y)
}

fn frame_of(places: &HashMap<String, (i32, i32)>, members: &[Member], project: &str) -> Rect {
    frame(
        members
            .iter()
            .filter(|member| member.project == project)
            .map(|member| rect(places, &member.key)),
    )
    .unwrap()
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

fn assert_apart(places: &HashMap<String, (i32, i32)>, members: &[Member]) {
    let mut projects: Vec<&str> = members
        .iter()
        .map(|member| member.project.as_str())
        .collect();
    projects.sort_unstable();
    projects.dedup();
    let frames: Vec<Rect> = projects
        .iter()
        .map(|project| frame_of(places, members, project))
        .collect();
    for (index, first) in frames.iter().enumerate() {
        for second in &frames[index + 1..] {
            assert!(!overlaps(*first, *second), "{first:?} overlaps {second:?}");
        }
    }
    for (index, first) in members.iter().enumerate() {
        for second in &members[index + 1..] {
            assert!(
                !overlaps(rect(places, &first.key), rect(places, &second.key)),
                "{} overlaps {}",
                first.key,
                second.key
            );
        }
    }
}

#[test]
fn a_lone_window_sits_in_its_frame_at_the_origin() {
    let members = [member("a1", "alpha")];
    let tree = tree(&members, "", &Heights::new());
    assert_eq!(tree.places["a1"], (SIDE, HEADER));
    assert_eq!(
        frame_of(&tree.places, &members, "alpha"),
        Rect {
            x: 0,
            y: 0,
            w: WINDOW_W + 2 * SIDE,
            h: WINDOW_H + HEADER + FOOT
        }
    );
    assert!(tree.parents.is_empty());
}

#[test]
fn the_master_heads_the_tree_with_the_projects_side_by_side_under_it() {
    let members = vec![
        member("b1", "beta"),
        member("m", "master"),
        member("a1", "alpha"),
        member("a2", "alpha"),
    ];
    let tree = tree(&members, "master", &Heights::new());
    assert_eq!(tree.order, ["master", "alpha", "beta"]);
    assert_eq!(tree.parents["alpha"], "master");
    assert_eq!(tree.parents["beta"], "master");
    assert!(!tree.parents.contains_key("master"));
    let (master, alpha, beta) = (
        frame_of(&tree.places, &members, "master"),
        frame_of(&tree.places, &members, "alpha"),
        frame_of(&tree.places, &members, "beta"),
    );
    assert_eq!(alpha.y, master.bottom() + FRAME_GAP_Y);
    assert_eq!(beta.y, alpha.y);
    assert_eq!(beta.x, alpha.right() + FRAME_GAP_X);
    // Centered over the frames under it.
    let middle = |rect: Rect| rect.x + rect.w / 2;
    assert!((middle(master) - (alpha.x + beta.right()) / 2).abs() <= 1);
    assert_eq!(alpha.x.min(master.x), 0);
    assert_apart(&tree.places, &members);
}

#[test]
fn a_project_sits_under_the_one_whose_agent_launched_it() {
    let members = vec![
        member("m", "master"),
        launched("lead", "work", "m"),
        launched("helper", "tools", "lead"),
        member("other", "apps"),
    ];
    let tree = tree(&members, "master", &Heights::new());
    assert_eq!(tree.parents["work"], "master");
    assert_eq!(tree.parents["tools"], "work");
    assert_eq!(tree.parents["apps"], "master");
    let (work, tools) = (
        frame_of(&tree.places, &members, "work"),
        frame_of(&tree.places, &members, "tools"),
    );
    assert_eq!(tools.y, work.bottom() + FRAME_GAP_Y);
    assert_apart(&tree.places, &members);
}

#[test]
fn projects_that_launched_each_other_still_hang_from_the_master() {
    let members = vec![
        member("m", "master"),
        launched("a", "alpha", "b"),
        launched("b", "beta", "a"),
    ];
    let tree = tree(&members, "master", &Heights::new());
    assert_eq!(tree.parents["alpha"], "beta");
    assert_eq!(tree.parents["beta"], "master");
    assert_eq!(tree.places.len(), 3);
    assert_apart(&tree.places, &members);
}

#[test]
fn a_window_sits_over_those_its_agent_launched_and_rows_wrap_at_three() {
    let mut members = vec![member("lead", "work")];
    for key in ["c1", "c2"] {
        members.push(launched(key, "work", "lead"));
    }
    members.push(launched("grandchild", "work", "c1"));
    for key in ["r1", "r2", "r3"] {
        members.push(member(key, "work"));
    }
    let tree = tree(&members, "", &Heights::new());
    let places = &tree.places;
    let (lead, c1, c2, grandchild) = (
        rect(places, "lead"),
        rect(places, "c1"),
        rect(places, "c2"),
        rect(places, "grandchild"),
    );
    assert_eq!(c1.y, lead.bottom() + GAP_Y);
    assert_eq!((c2.y, c2.x), (c1.y, c1.right() + GAP_X));
    assert_eq!(grandchild.y, c1.bottom() + GAP_Y);
    assert_eq!(grandchild.x, c1.x);
    // Centered over what it launched.
    assert_eq!(lead.x + WINDOW_W / 2, (c1.x + c2.right()) / 2);
    // The lead's branch is two windows wide: one more root fits beside
    // it, and the rest wrap below.
    let (r1, r2, r3) = (rect(places, "r1"), rect(places, "r2"), rect(places, "r3"));
    assert_eq!((r1.y, r1.x), (lead.y, c2.right() + GAP_X));
    assert_eq!(r2.y, grandchild.bottom() + GAP_Y);
    assert_eq!((r3.y, r3.x), (r2.y, r2.right() + GAP_X));
    assert_apart(places, &members);
}

#[test]
fn a_loop_of_launches_loses_no_window() {
    let members = vec![
        launched("a", "work", "b"),
        launched("b", "work", "a"),
        launched("c", "work", "c"),
    ];
    let tree = tree(&members, "", &Heights::new());
    assert_eq!(tree.places.len(), 3);
    assert_apart(&tree.places, &members);
}

#[test]
fn projects_keep_distinct_colors_and_reuse_the_least_used() {
    let mut saved = Saved::default();
    let names: Vec<String> = (0..14).map(|index| format!("p{index:02}")).collect();
    assert!(color(&mut saved, &names[..3], 1));
    let colors = |saved: &Saved, names: &[String]| -> Vec<u32> {
        names
            .iter()
            .map(|name| saved.projects[name].color)
            .collect()
    };
    assert_eq!(colors(&saved, &names[..3]), [0, 6, 3]);
    assert!(!color(&mut saved, &names[..3], 2), "colors stay");
    // A project that comes back keeps its color; a new one takes the next free.
    assert!(color(&mut saved, &[names[1].clone(), names[3].clone()], 3));
    assert_eq!(saved.projects[&names[1]].color, 6);
    assert_eq!(saved.projects[&names[3]].color, 0);
    let mut saved = Saved::default();
    color(&mut saved, &names, 4);
    let all = colors(&saved, &names);
    assert_eq!(&all[..12], COLORS);
    assert_eq!(&all[12..], [0, 6]);
}

#[test]
fn a_frame_moved_whole_takes_its_later_windows_along_and_tidy_clears_it() {
    let mut members = vec![
        member("m", "master"),
        member("a1", "alpha"),
        member("a2", "alpha"),
    ];
    let mut saved = Saved::default();
    let tree0 = tree(&members, "master", &Heights::new());
    let before = shown(&saved, &members, &tree0).places;
    let moves: Vec<Move> = ["a1", "a2"]
        .iter()
        .map(|key| Move {
            key: (*key).into(),
            x: before[*key].0 + 30,
            y: before[*key].1 - 5,
        })
        .collect();
    assert!(apply(&mut saved, &moves, &members, &tree0, 7));
    assert!(saved.windows.is_empty());
    assert_eq!(
        (
            saved.projects["alpha"].offset.dx,
            saved.projects["alpha"].offset.dy
        ),
        (30, -5)
    );
    let after = shown(&saved, &members, &tree0).places;
    assert_eq!(after["a1"], (before["a1"].0 + 30, before["a1"].1 - 5));
    assert_eq!(after["m"], before["m"]);
    // A window that joins later shares the frame's offset.
    members.push(member("a3", "alpha"));
    let tree1 = tree(&members, "master", &Heights::new());
    let joined = shown(&saved, &members, &tree1).places;
    assert_eq!(
        joined["a3"],
        (tree1.places["a3"].0 + 30, tree1.places["a3"].1 - 5)
    );
    clear(&mut saved, &members, 8);
    assert_eq!(
        shown(&saved, &members, &tree1).places["a3"],
        tree1.places["a3"]
    );
}

#[test]
fn a_window_moved_alone_lands_where_it_was_dropped() {
    let members = vec![member("a1", "alpha"), member("a2", "alpha")];
    let mut saved = Saved::default();
    let tree = tree(&members, "", &Heights::new());
    let drop = Move {
        key: "a2".into(),
        x: 500,
        y: 90,
    };
    assert!(apply(
        &mut saved,
        &[
            drop,
            Move {
                key: "gone".into(),
                x: 1,
                y: 1
            }
        ],
        &members,
        &tree,
        3
    ));
    let places = shown(&saved, &members, &tree).places;
    assert_eq!(places["a2"], (500, 90));
    assert_eq!(places["a1"], tree.places["a1"]);
    assert!(!saved.windows.contains_key("gone"));
    assert!(!saved.windows.contains_key("a1"));
    // Dropping it where it already is changes nothing.
    let still = Move {
        key: "a2".into(),
        x: 500,
        y: 90,
    };
    let colored = saved.clone();
    assert!(!apply(&mut saved, &[still], &members, &tree, 4));
    assert_eq!(saved, colored);
}

#[test]
fn a_window_keeps_its_offset_once_its_conversation_is_named() {
    let mut saved = Saved::default();
    saved.windows.insert(
        "process-a1".into(),
        Offset {
            dx: 40,
            dy: 9,
            at_ms: 1,
        },
    );
    let members = vec![member("a1", "alpha")];
    assert!(rename(&mut saved, &members));
    assert_eq!(
        saved.windows["a1"],
        Offset {
            dx: 40,
            dy: 9,
            at_ms: 1
        }
    );
    assert!(!saved.windows.contains_key("process-a1"));
}

#[test]
fn the_saved_state_keeps_the_newest_entries_and_those_on_the_canvas() {
    let mut saved = Saved::default();
    for index in 0..LIMIT + 3 {
        let at_ms = index as i64;
        saved.windows.insert(
            format!("k{index}"),
            Offset {
                dx: 0,
                dy: 0,
                at_ms,
            },
        );
        saved.projects.insert(
            format!("p{index}"),
            Project {
                color: 0,
                offset: Offset {
                    at_ms,
                    ..Offset::default()
                },
            },
        );
    }
    let members = vec![member("k0", "p0")];
    assert!(prune(&mut saved, &members));
    assert_eq!((saved.windows.len(), saved.projects.len()), (LIMIT, LIMIT));
    assert!(saved.windows.contains_key("k0") && saved.projects.contains_key("p0"));
    assert!(!saved.windows.contains_key("k1") && !saved.windows.contains_key("k3"));
    assert!(!saved.projects.contains_key("p3") && saved.projects.contains_key("p4"));
}

#[test]
fn the_saved_state_is_private_and_survives_a_reread() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    update_in(&state, |saved| {
        saved.windows.insert(
            "a".into(),
            Offset {
                dx: 1,
                dy: 2,
                at_ms: 3,
            },
        );
        saved.projects.insert(
            "p".into(),
            Project {
                color: 9,
                offset: Offset {
                    dx: 4,
                    dy: 5,
                    at_ms: 6,
                },
            },
        );
        true
    })
    .unwrap();
    let saved = update_in(&state, |_| false).unwrap();
    assert_eq!(
        saved.windows["a"],
        Offset {
            dx: 1,
            dy: 2,
            at_ms: 3
        }
    );
    assert_eq!(
        saved.projects["p"],
        Project {
            color: 9,
            offset: Offset {
                dx: 4,
                dy: 5,
                at_ms: 6
            }
        }
    );
    let raw: Value = serde_json::from_slice(&fs::read(state.join(FILE)).unwrap()).unwrap();
    assert_eq!(
        raw["projects"]["p"],
        json!({"color": 9, "dx": 4, "dy": 5, "at_ms": 6})
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(state.join(FILE)).unwrap().permissions().mode();
    assert_eq!(mode & 0o077, 0);
}

fn sized(key: &str, h: i32) -> Heights {
    Heights::from([(key.to_owned(), h)])
}

#[test]
fn heights_are_kept_to_their_bounds() {
    let sizes = [
        Size {
            key: "a".into(),
            h: 2,
        },
        Size {
            key: "b".into(),
            h: 9000,
        },
        Size {
            key: "c".into(),
            h: 30,
        },
    ];
    let heights = heights(&sizes).unwrap();
    assert_eq!(
        (heights["a"], heights["b"], heights["c"]),
        (MIN_H, MAX_H, 30)
    );
    let many: Vec<Size> = (0..=LIMIT)
        .map(|index| Size {
            key: format!("k{index}"),
            h: 24,
        })
        .collect();
    assert!(super::heights(&many).is_err());
}

#[test]
fn a_taller_window_makes_room_below_it() {
    let members = vec![
        member("m", "master"),
        launched("lead", "work", "m"),
        launched("child", "work", "lead"),
        member("other", "apps"),
    ];
    let tree = tree(&members, "master", &sized("lead", 60));
    let (lead, child) = (
        tree.rect("lead", tree.places["lead"]),
        tree.rect("child", tree.places["child"]),
    );
    assert_eq!(lead.h, 60);
    assert_eq!(child.y, lead.bottom() + GAP_Y);
    let shown = shown(&Saved::default(), &members, &tree);
    assert!(
        shown.windows.is_empty() && shown.frames.is_empty(),
        "the layout alone needs no clearing"
    );
    assert_clear(&shown.places, &members, &tree);
}

fn assert_clear(places: &HashMap<String, (i32, i32)>, members: &[Member], tree: &Tree) {
    let rect = |member: &Member| tree.rect(&member.key, places[&member.key]);
    let near = |a: Rect, b: Rect, (gx, gy): (i32, i32)| {
        a.x < b.right() + gx
            && b.x < a.right() + gx
            && a.y < b.bottom() + gy
            && b.y < a.bottom() + gy
    };
    for (index, first) in members.iter().enumerate() {
        for second in &members[index + 1..] {
            if first.project == second.project {
                assert!(
                    !near(rect(first), rect(second), (GAP_X, GAP_Y)),
                    "{} and {} are too close",
                    first.key,
                    second.key
                );
            }
        }
    }
    let frames: Vec<Rect> = tree
        .order
        .iter()
        .map(|project| {
            frame(
                members
                    .iter()
                    .filter(|member| &member.project == project)
                    .map(rect),
            )
            .unwrap()
        })
        .collect();
    for (index, first) in frames.iter().enumerate() {
        for second in &frames[index + 1..] {
            assert!(
                !near(*first, *second, FRAMES_APART),
                "{first:?} is too close to {second:?}"
            );
        }
    }
}

#[test]
fn a_window_dropped_on_another_moves_the_least_it_can_and_the_next_drop_lands() {
    let members = vec![member("a1", "alpha"), member("a2", "alpha")];
    let tree = tree(&members, "", &Heights::new());
    let mut saved = Saved::default();
    let a1 = tree.places["a1"];
    let onto = Move {
        key: "a2".into(),
        x: a1.0 + 10,
        y: a1.1,
    };
    assert!(apply(&mut saved, &[onto], &members, &tree, 5));
    let shown = shown(&saved, &members, &tree);
    assert_eq!(shown.places["a1"], a1, "the window it was dropped on stays");
    assert_eq!(shown.places["a2"], (a1.0 + 10, a1.1 + WINDOW_H + GAP_Y));
    assert_clear(&shown.places, &members, &tree);
    // Dropped again somewhere free, it lands exactly there.
    let free = Move {
        key: "a2".into(),
        x: 600,
        y: 90,
    };
    assert!(apply(&mut saved, &[free], &members, &tree, 6));
    let shown = super::shown(&saved, &members, &tree);
    assert_eq!(shown.places["a2"], (600, 90));
    assert!(shown.windows.is_empty());
}

#[test]
fn a_frame_dropped_on_another_moves_whole_to_clear_it() {
    let members = vec![
        member("m", "master"),
        member("a1", "alpha"),
        member("a2", "alpha"),
        member("b1", "beta"),
    ];
    let tree = tree(&members, "master", &Heights::new());
    let mut saved = Saved::default();
    let (a1, b1) = (tree.places["a1"], tree.places["b1"]);
    let onto = Move {
        key: "b1".into(),
        x: a1.0 + 30,
        y: a1.1 + 5,
    };
    assert!(apply(&mut saved, &[onto], &members, &tree, 5));
    assert_ne!(
        saved.projects["beta"].offset,
        Offset::default(),
        "a whole frame moved"
    );
    let shown = shown(&saved, &members, &tree);
    assert_eq!(shown.places["a1"], a1, "the frame it was dropped on stays");
    assert_ne!(shown.places["b1"], b1);
    assert!(shown.frames.contains_key("beta"));
    assert_clear(&shown.places, &members, &tree);
}

#[test]
fn many_drops_never_leave_windows_or_frames_overlapping() {
    let mut members = vec![member("m", "master")];
    for project in ["alpha", "beta", "gamma"] {
        for index in 0..4 {
            members.push(member(&format!("{project}{index}"), project));
        }
    }
    let tree = tree(&members, "master", &sized("alpha1", 70));
    let mut saved = Saved::default();
    // Every window dropped near the origin, one after another.
    for (index, member) in members.iter().enumerate() {
        let drop = Move {
            key: member.key.clone(),
            x: (index as i32 % 3) * 7,
            y: (index as i32 % 2) * 5,
        };
        apply(&mut saved, &[drop], &members, &tree, index as i64 + 1);
        assert_clear(&shown(&saved, &members, &tree).places, &members, &tree);
    }
}

#[test]
fn a_project_takes_the_color_it_is_given() {
    let mut saved = Saved::default();
    color(&mut saved, &["alpha".to_owned()], 1);
    assert_eq!(saved.projects["alpha"].color, 0);
    assert!(set_color(&mut saved, "alpha", 7, 2));
    assert!(!set_color(&mut saved, "alpha", 7, 3));
    assert_eq!(saved.projects["alpha"].color, 7);
    assert!(
        !color(&mut saved, &["alpha".to_owned()], 4),
        "a chosen color stays"
    );
}

#[test]
fn a_project_off_the_canvas_keeps_the_color_it_is_given() {
    let mut saved = Saved::default();
    let members = vec![member("k0", "live")];
    assert!(set_color(&mut saved, "ended", 5, 1));
    assert!(set_color(
        &mut saved,
        &shared_project("ana", "theirs"),
        3,
        1
    ));
    assert!(!prune(&mut saved, &members));
    color(&mut saved, &["live".to_owned(), "ended".to_owned()], 2);
    assert_eq!(saved.projects["ended"].color, 5, "it keeps it once live");
    assert_eq!(saved.projects[&shared_project("ana", "theirs")].color, 3);
}

#[test]
fn recolor_refuses_a_color_or_name_it_cannot_keep() {
    for (project, color) in [
        ("p", 12),
        ("", 1),
        ("a\nb", 1),
        (&"p".repeat(MAX_PROJECT + 1) as &str, 1),
    ] {
        assert!(
            recolor(project, color, &[], 0).is_err(),
            "{project:?} {color}"
        );
    }
}

#[test]
fn a_schedule_note_sits_above_the_windows_it_started() {
    let note = Member {
        note: true,
        ..member("schedule:daily:work", "work")
    };
    let members = vec![
        member("m", "master"),
        note,
        launched("seo", "work", "schedule:daily:work"),
        launched("audit", "work", "schedule:daily:work"),
        launched("helper", "work", "seo"),
    ];
    let tree = tree(&members, "master", &Heights::new());
    let place = |key: &str| tree.rect(key, tree.places[key]);
    let (note, seo, audit, helper) = (
        place("schedule:daily:work"),
        place("seo"),
        place("audit"),
        place("helper"),
    );
    assert_eq!(note.h, NOTE_H);
    assert_eq!(seo.y, note.bottom() + GAP_Y);
    assert_eq!(audit.y, seo.y);
    assert_eq!(helper.y, seo.bottom() + GAP_Y);
    assert_eq!(
        note.x + WINDOW_W / 2,
        (audit.x.min(seo.x) + audit.right().max(seo.right())) / 2
    );
    assert_clear(
        &shown(&Saved::default(), &members, &tree).places,
        &members,
        &tree,
    );
}

#[test]
fn frames_have_room_for_their_header() {
    let rect = frame([Rect::window(10, 10), Rect::window(100, 40)]).unwrap();
    assert_eq!(
        rect,
        Rect {
            x: 8,
            y: 7,
            w: 90 + WINDOW_W + 4,
            h: 30 + WINDOW_H + 4
        }
    );
}
