//! Unit tests for project discovery, worktrees, sandbox take-overs,
//! coordinator cache adoption, and record mutations.

use super::records::{merge_from, merge_in, records_in, set_in};
use super::store::{adopt_in, bound_elsewhere, runs_declared_in};
use super::*;
use vendetta_protocol::rpc::coordinator::{ProjectsSyncReply, WorkerPlace};

fn git(dir: &Path, args: &[&str]) {
    let output = vendetta_instance::command("git")
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// A temporary folder no test's checkouts are in.
fn no_temp() -> &'static Path {
    Path::new("/no-temp")
}

/// The saved projects, a copy to change.
fn on_disk(dir: &Path) -> Saved {
    Arc::unwrap_or_clone(read(dir).unwrap())
}

#[test]
fn a_gone_checkout_in_the_temporary_folder_goes_at_once_and_its_record_with_it() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let state = base.join("state");
    let (scratch, kept) = (base.join("scratch/site"), base.join("kept/site"));
    for repo in [&scratch, &kept] {
        std::fs::create_dir_all(repo).unwrap();
        git(repo, &["init", "-q"]);
        observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
    }
    let named = |_: &str| false;
    std::fs::remove_dir_all(&scratch).unwrap();
    std::fs::remove_dir_all(&kept).unwrap();
    // Only `scratch` is in the temporary folder: it goes; `kept`, gone
    // as an unmounted disk's would be, waits its week.
    let records = records_in(&state, 2, None, false, Some(&named), &base.join("scratch")).unwrap();
    let paths: Vec<_> = records
        .iter()
        .flat_map(|r| {
            r.checkouts
                .iter()
                .map(|c| (c.path.clone(), c.state.clone()))
        })
        .collect();
    assert_eq!(
        paths,
        [(kept.to_string_lossy().into_owned(), CheckoutState::Gone)]
    );
    assert_eq!(records.len(), 2, "Chats and kept's project: {records:?}");
}

#[test]
fn worktrees_are_checkouts_of_one_record_and_namesakes_are_two() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let state = base.join("state");
    let repo = base.join("a/api");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://git.example.dev/team/api.git",
        ],
    );
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(
        &repo,
        &["worktree", "add", "-q", "-b", "side", "../api-side"],
    );
    let (here, changed) = observe_in(&state, repo.join("src").to_str().unwrap(), 1).unwrap();
    assert!(changed);
    assert_eq!(here.id, "git:git.example.dev/team/api");
    assert_eq!(here.checkout.as_ref().unwrap().path, repo.to_str().unwrap());
    let (side, changed) = observe_in(&state, base.join("a/api-side").to_str().unwrap(), 2).unwrap();
    assert!(changed && side.id == here.id);
    // Seen again: nothing but a time changes.
    assert!(!observe_in(&state, repo.to_str().unwrap(), 3).unwrap().1);
    // The worktree is marked one, so starts take the main checkout.
    let checkouts = &on_disk(&state).projects[0].checkouts;
    let worktrees: Vec<bool> = checkouts.iter().map(|c| c.worktree).collect();
    assert_eq!(worktrees, [false, true]);
    // Another repository of the same folder name is another project, named apart.
    let other = base.join("b/api");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q"]);
    git(
        &other,
        &["remote", "add", "origin", "git@github.com:else/api.git"],
    );
    observe_in(&state, other.to_str().unwrap(), 4).unwrap();
    let records = records_in(&state, 5, None, false, None, no_temp()).unwrap();
    assert_eq!(records[0].id, CHATS_ID);
    let names: Vec<_> = records
        .iter()
        .map(|r| (r.name.as_str(), r.checkouts.len()))
        .collect();
    assert_eq!(names, [("Chats", 0), ("api", 2), ("else/api", 1)]);
    // A folder in no repository is in Chats.
    let plain = base.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert_eq!(
        observe_in(&state, plain.to_str().unwrap(), 6).unwrap().0,
        Located::chats()
    );
    // A worktree removed reads gone, and a folder in it still finds its project.
    std::fs::remove_dir_all(base.join("a/api-side")).unwrap();
    let records = records_in(&state, 7, None, false, None, no_temp()).unwrap();
    let api = records.iter().find(|r| r.name == "api").unwrap();
    assert_eq!(
        api.checkouts
            .iter()
            .filter(|c| c.state == CheckoutState::Gone)
            .count(),
        1
    );
    let (gone, _) = observe_in(&state, base.join("a/api-side/src").to_str().unwrap(), 8).unwrap();
    assert_eq!(gone.id, here.id);
    // A process's removed folder, as Linux names it, keeps its project
    // and never reaches a repository holding its parents.
    git(&base, &["init", "-q"]);
    let removed = format!("{} (deleted)", base.join("a/api-side").display());
    let (gone, changed) = observe_in(&state, &removed, 8).unwrap();
    assert_eq!(gone.id, here.id);
    assert!(!changed);
    let unknown = format!("{} (deleted)", base.join("a/elsewhere").display());
    assert_eq!(observe_in(&state, &unknown, 8).unwrap().0, Located::chats());
    let parent = base.to_string_lossy().into_owned();
    assert!(
        on_disk(&state)
            .projects
            .iter()
            .all(|record| record.checkouts.iter().all(|c| c.path != parent))
    );
    // A week later it is forgotten.
    let records = records_in(&state, 8 + GONE_FOR_MS, None, false, None, no_temp()).unwrap();
    assert_eq!(
        records
            .iter()
            .find(|r| r.name == "api")
            .unwrap()
            .checkouts
            .len(),
        1
    );
}

#[test]
fn past_the_most_checkouts_gone_ones_go_then_worktrees_and_never_the_first_clone() {
    let mut saved = Saved::default();
    let add = |saved: &mut Saved, top: &str, worktree, now| {
        file(saved, "git:h.dev/o/api", "api", top, worktree, now);
    };
    let own = |saved: &Saved| -> Vec<String> {
        (saved.projects[0].checkouts.iter())
            .filter(|checkout| checkout.own_host())
            .map(|checkout| checkout.path.clone())
            .collect()
    };
    add(&mut saved, "/h/api", false, 1);
    add(&mut saved, "/h/wt", true, 2);
    // Another worker's, seen before any here: neither counted nor dropped.
    let theirs = Checkout {
        worker: "bbbb".into(),
        place: "b".into(),
        path: "/b/api".into(),
        worktree: true,
        ..Checkout::default()
    };
    saved.projects[0].checkouts.push(theirs.clone());
    let most = MAX_CHECKOUTS as i64;
    for n in 2..most {
        add(&mut saved, &format!("/h/two-{n}"), false, 1 + n);
    }
    assert_eq!(own(&saved).len(), MAX_CHECKOUTS);
    // A clone gone goes before the worktree, though it was seen later.
    let gone = saved.projects[0].checkouts.last_mut().unwrap();
    gone.state = CheckoutState::Gone;
    let gone = gone.path.clone();
    add(&mut saved, "/h/three", false, 100);
    assert!(!own(&saved).contains(&gone));
    assert_eq!(own(&saved)[..3], ["/h/api", "/h/wt", "/h/two-2"]);
    // Then the worktree, then another clone; one just filed is always kept.
    add(&mut saved, "/h/four", false, 101);
    assert_eq!(own(&saved)[..2], ["/h/api", "/h/two-2"]);
    add(&mut saved, "/h/wt", true, 102);
    assert_eq!(own(&saved)[..2], ["/h/api", "/h/two-3"]);
    assert_eq!(own(&saved).last().unwrap(), "/h/wt");
    assert_eq!(own(&saved).len(), MAX_CHECKOUTS);
    assert!(saved.projects[0].checkouts.contains(&theirs));
}

#[test]
fn a_sandbox_files_its_checkouts_on_its_place_and_nothing_else() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap().join("state");
    let repo = temp.path().canonicalize().unwrap().join("api");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://git.example.dev/o/api.git",
        ],
    );
    let (host, _) = observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
    let on = |place: &str, path: &str| Checkout {
        worker: String::new(),
        place: place.into(),
        path: path.into(),
        seen_ms: 5,
        state: CheckoutState::Present,
        worktree: false,
    };
    let reported = |id: &str, name: &str, checkouts: Vec<Checkout>| ProjectRecord {
        id: id.into(),
        name: name.into(),
        checkouts,
        ..ProjectRecord::default()
    };
    let reports = vec![
        // The host's project, cloned in its sandbox: a sandbox project now.
        reported(
            &host.id,
            "api",
            vec![on("lab", "/s/lab/api"), on("host", "/x")],
        ),
        // One only the sandbox has: named apart from the host's api.
        reported(
            "git:https://other.dev/o/api",
            "api",
            vec![on("lab", "/s/lab/other")],
        ),
        reported(CHATS_ID, "Chats", Vec::new()),
    ];
    assert!(merge_in(&state, "lab", &reports, 6).unwrap());
    assert!(!merge_in(&state, "lab", &reports, 7).unwrap());
    let records = records_in(&state, 8, None, false, None, no_temp()).unwrap();
    let api = records.iter().find(|r| r.id == host.id).unwrap();
    let places: Vec<&str> = api.checkouts.iter().map(|c| c.place.as_str()).collect();
    assert_eq!(places, ["host", "lab"]);
    // A sandbox's clone never moves the host's project there.
    assert_eq!(api.default_place, HOST);
    // The owner's pick of a place that holds it stays, as the sandbox
    // reports again.
    set_in(
        &state,
        &host.id,
        &Change {
            name: None,
            default_place: Some("lab"),
        },
    )
    .unwrap();
    merge_in(&state, "lab", &reports, 7).unwrap();
    let records = records_in(&state, 8, None, false, None, no_temp()).unwrap();
    let api = records.iter().find(|r| r.id == host.id).unwrap();
    assert_eq!(api.default_place, "lab");
    let other = records
        .iter()
        .find(|r| r.id == "git:https://other.dev/o/api")
        .unwrap();
    assert_eq!(
        (other.name.as_str(), other.default_place.as_str()),
        ("o/api", "lab")
    );
    // What it stops reporting goes; the host's own stay.
    assert!(merge_in(&state, "lab", &reports[..1], 9).unwrap());
    let records = records_in(&state, 10, None, false, None, no_temp()).unwrap();
    let other = records
        .iter()
        .find(|r| r.id == "git:https://other.dev/o/api")
        .unwrap();
    assert!(other.checkouts.is_empty());
    // A sandbox runs only its own project: one it no longer holds runs here.
    assert_eq!(other.default_place, HOST);
    // A sandbox no longer configured keeps nothing.
    let records = records_in(&state, 12, Some(&[]), false, None, no_temp()).unwrap();
    assert!(
        records
            .iter()
            .all(|r| r.checkouts.iter().all(|c| c.place == HOST))
    );
    assert!(merge_in(&state, HOST, &reports, 11).is_err());
    // Two records of one project there, as a clone whose id moved leaves them:
    // reported again as they were, they are no change.
    let twice = [
        reported(&host.id, "api", vec![on("lab", "/s/lab/api")]),
        reported(&host.id, "api", vec![on("lab", "/s/lab/moved")]),
    ];
    assert!(merge_in(&state, "lab", &twice, 13).unwrap());
    assert!(!merge_in(&state, "lab", &twice, 14).unwrap());
}

/// Each place's report leaves the others where they stand: a project held in two
/// sandboxes, or in one and on another worker, changes only as a report does.
#[test]
fn reports_and_syncs_in_turns_change_nothing_once_filed() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap().join("state");
    let on = |place: &str, worker: &str| Checkout {
        worker: worker.into(),
        place: place.into(),
        path: format!("/s/{place}/api"),
        seen_ms: 5,
        state: CheckoutState::Present,
        worktree: false,
    };
    let record = |checkouts: Vec<Checkout>| ProjectRecord {
        id: "git:https://git.example.dev/o/api".into(),
        name: "api".into(),
        checkouts,
        ..ProjectRecord::default()
    };
    let (lab, den) = ([record(vec![on("lab", "")])], [record(vec![on("den", "")])]);
    assert!(merge_in(&state, "lab", &lab, 1).unwrap());
    assert!(merge_in(&state, "den", &den, 2).unwrap());
    for now in 3..8 {
        assert!(!merge_in(&state, "lab", &lab, now).unwrap(), "lab at {now}");
        assert!(!merge_in(&state, "den", &den, now).unwrap(), "den at {now}");
    }
    // Another worker's checkout beside them, as each sync gives it.
    let reply = ProjectsSyncReply {
        me: "alpha".into(),
        records: vec![ProjectRecord {
            default_place: "lab".into(),
            created_ms: 1,
            ..record(vec![on("beta", "bbbb")])
        }],
        places: Vec::new(),
        trust: Default::default(),
        bindings: Default::default(),
        workflows: Default::default(),
        made: Vec::new(),
        runs: Vec::new(),
    };
    assert!(adopt_in(&state, reply.clone()).unwrap());
    for now in 9..14 {
        assert!(!merge_in(&state, "lab", &lab, now).unwrap(), "lab at {now}");
        assert!(!merge_in(&state, "den", &den, now).unwrap(), "den at {now}");
        assert!(!adopt_in(&state, reply.clone()).unwrap(), "synced at {now}");
    }
    // What a report does change still counts, and stays in its place.
    let moved = [record(vec![Checkout {
        path: "/s/lab/moved".into(),
        ..on("lab", "")
    }])];
    assert!(merge_in(&state, "lab", &moved, 15).unwrap());
    let held: Vec<String> = on_disk(&state).projects[0]
        .checkouts
        .iter()
        .map(|checkout| checkout.path.clone())
        .collect();
    assert_eq!(held, ["/s/lab/moved", "/s/den/api", "/s/beta/api"]);
}

/// `sandbox project add --existing` on a project's checkout moves the project into a
/// sandbox of its own (#161): the sandbox's own project takes the name
/// and colour of the record it emptied, which goes, whether the sandbox
/// reports first or the folder is seen here first. A record that keeps
/// another checkout stays, and so does its name.
#[test]
fn a_project_run_in_a_sandbox_keeps_its_name() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().join("state");
    let api = |checkouts: &[&str]| ProjectRecord {
        id: "git:h.dev/o/api".into(),
        name: "api".into(),
        color: 5,
        checkouts: checkouts
            .iter()
            .map(|path| Checkout {
                place: HOST.into(),
                path: (*path).into(),
                seen_ms: 1,
                state: CheckoutState::Present,
                ..Checkout::default()
            })
            .collect(),
        ..ProjectRecord::default()
    };
    let own = ProjectRecord {
        id: "local:api:00ff".into(),
        name: "api".into(),
        checkouts: vec![Checkout {
            place: "api".into(),
            path: "/s/api/api".into(),
            seen_ms: 2,
            state: CheckoutState::Present,
            ..Checkout::default()
        }],
        ..ProjectRecord::default()
    };
    let named = |state: &Path| -> Vec<(String, String, u32)> {
        records_in(state, 3, None, false, None, no_temp())
            .unwrap()
            .into_iter()
            .filter(|record| !record.chats)
            .map(|record| (record.id, record.name, record.color))
            .collect()
    };
    // The sandbox reports first.
    update_in(&state, |saved| {
        saved.projects = vec![api(&["/h/api"])];
        true
    })
    .unwrap();
    assert!(merge_from(&state, "api", std::slice::from_ref(&own), Some("/h/api"), 2).unwrap());
    assert_eq!(named(&state), [("local:api:00ff".into(), "api".into(), 5)]);
    let records = records_in(&state, 3, None, false, None, no_temp()).unwrap();
    let moved = records.iter().find(|r| r.id == "local:api:00ff").unwrap();
    assert_eq!(moved.default_place, "api");
    // The folder is seen here first.
    let state = temp.path().join("seen");
    update_in(&state, |saved| {
        saved.projects = vec![api(&["/h/api"])];
        true
    })
    .unwrap();
    update_in(&state, |saved| {
        file(saved, "local:api:00ff", "api", "/h/api", false, 2).0
    })
    .unwrap();
    merge_from(&state, "api", std::slice::from_ref(&own), Some("/h/api"), 2).unwrap();
    assert_eq!(named(&state), [("local:api:00ff".into(), "api".into(), 5)]);
    // A record with another checkout here keeps it and its name.
    let state = temp.path().join("kept");
    update_in(&state, |saved| {
        saved.projects = vec![api(&["/h/api", "/h/api-2"])];
        true
    })
    .unwrap();
    merge_from(&state, "api", &[own], Some("/h/api"), 2).unwrap();
    let names: Vec<(String, String)> = named(&state)
        .into_iter()
        .map(|(id, name, _)| (id, name))
        .collect();
    assert_eq!(
        names,
        [
            ("git:h.dev/o/api".into(), "api".into()),
            ("local:api:00ff".into(), "api-2".into())
        ]
    );
}

#[test]
fn a_sandbox_of_a_repository_checked_out_here_is_its_own_project() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap().join("state");
    let repo = temp.path().canonicalize().unwrap().join("company");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://git.example.dev/o/company.git",
        ],
    );
    let (host, _) = observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
    let on_lab = |path: &str| Checkout {
        place: "lab".into(),
        path: path.into(),
        seen_ms: 5,
        state: CheckoutState::Present,
        ..Checkout::default()
    };
    // As before: the sandbox's clone filed under the repository's record.
    let before = ProjectRecord {
        id: host.id.clone(),
        name: "company".into(),
        checkouts: vec![on_lab("/s/lab/lab")],
        ..ProjectRecord::default()
    };
    merge_in(&state, "lab", &[before], 2).unwrap();
    let records = records_in(&state, 3, None, false, None, no_temp()).unwrap();
    let company = records.iter().find(|r| r.id == host.id).unwrap();
    assert_eq!(company.default_place, HOST);
    // A default left on the sandbox from before (owner, 2026-12-13)
    // goes back to the host once the sandbox reports
    // its own project, though no checkout of it there went just then.
    set_in(
        &state,
        &host.id,
        &Change {
            name: None,
            default_place: Some("lab"),
        },
    )
    .unwrap();
    // Now it reports its own project: the two list apart.
    let own = ProjectRecord {
        id: "local:lab:00ff".into(),
        name: "lab".into(),
        checkouts: vec![on_lab("/s/lab/lab")],
        origin: Some("https://git.example.dev/o/company".into()),
        ..ProjectRecord::default()
    };
    assert!(merge_in(&state, "lab", std::slice::from_ref(&own), 4).unwrap());
    let records = records_in(&state, 5, None, false, None, no_temp()).unwrap();
    let company = records.iter().find(|r| r.id == host.id).unwrap();
    let places: Vec<&str> = company.checkouts.iter().map(|c| c.place.as_str()).collect();
    assert_eq!(places, [HOST]);
    assert_eq!(company.default_place, HOST);
    // One set there with no checkout of it goes back at the next report.
    set_in(
        &state,
        &host.id,
        &Change {
            name: None,
            default_place: Some("lab"),
        },
    )
    .unwrap();
    assert!(merge_in(&state, "lab", std::slice::from_ref(&own), 5).unwrap());
    let records = records_in(&state, 5, None, false, None, no_temp()).unwrap();
    let company = records.iter().find(|r| r.id == host.id).unwrap();
    assert_eq!(company.default_place, HOST);
    let lab = records.iter().find(|r| r.id == "local:lab:00ff").unwrap();
    assert_eq!(
        (lab.name.as_str(), lab.default_place.as_str()),
        ("lab", "lab")
    );
    let places: Vec<&str> = lab.checkouts.iter().map(|c| c.place.as_str()).collect();
    assert_eq!(places, ["lab"]);
    // Its sandbox gone, it stays by its origin, which can make it again.
    let records = records_in(&state, 6, Some(&[]), false, None, no_temp()).unwrap();
    let lab = records.iter().find(|r| r.id == "local:lab:00ff").unwrap();
    assert!(lab.checkouts.is_empty());
    assert_eq!(
        lab.origin.as_deref(),
        Some("https://git.example.dev/o/company")
    );
}

#[test]
fn a_coordinated_cache_keeps_its_own_checkouts_and_takes_the_others() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let state = base.join("state");
    let repo = base.join("api");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://git.example.dev/o/api.git",
        ],
    );
    let (here, _) = observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
    let theirs = Checkout {
        worker: "bbbb".into(),
        place: "beta".into(),
        path: "/b/api".into(),
        seen_ms: 2,
        state: CheckoutState::Present,
        worktree: false,
    };
    let reply = ProjectsSyncReply {
        me: "alpha".into(),
        records: vec![ProjectRecord {
            id: here.id.clone(),
            name: "web".into(),
            default_place: "beta".into(),
            checkouts: vec![theirs.clone()],
            ..ProjectRecord::default()
        }],
        places: vec![WorkerPlace {
            place: "beta".into(),
            worker: "bbbb".into(),
            os: "linux".into(),
            tags: Vec::new(),
        }],
        trust: Default::default(),
        bindings: Default::default(),
        workflows: Default::default(),
        made: Vec::new(),
        runs: Vec::new(),
    };
    assert!(adopt_in(&state, reply.clone()).unwrap());
    assert!(!adopt_in(&state, reply).unwrap());
    let records = records_in(&state, 3, Some(&[]), true, None, no_temp()).unwrap();
    let api = records.iter().find(|r| r.id == here.id).unwrap();
    assert_eq!(
        (api.name.as_str(), api.default_place.as_str()),
        ("web", "beta")
    );
    assert_eq!(api.checkouts.len(), 2);
    assert!(api.checkouts.contains(&theirs));
    // One worker runs its declared agents: the Master's when it has a
    // checkout, else the first by name.
    let saved = on_disk(&state);
    assert!(runs_declared_in(&saved, &here.id, None));
    assert!(!runs_declared_in(&saved, &here.id, Some("beta")));
    assert!(runs_declared_in(&saved, &here.id, Some("gamma")));
    let mut renamed = saved.clone();
    renamed.me = "zeta".into();
    assert!(!runs_declared_in(&renamed, &here.id, None));
    assert!(runs_declared_in(&renamed, &here.id, Some("zeta")));
    // Never one on a made host, though it is first by name: the next one does.
    renamed.made = vec!["beta".into()];
    assert!(runs_declared_in(&renamed, &here.id, None));
    // Its bindings are another worker's while that one runs its file, and
    // nobody's once no worker has a checkout.
    let bound = |saved: &Saved, master: Option<&str>| bound_elsewhere(saved, master).len();
    let binding = serde_json::json!([{"folder": "", "id": "writer", "provider": "claude", "cwd": "", "spec": {}}]);
    renamed.bindings.insert(here.id.clone(), binding);
    assert_eq!(bound(&renamed, None), 0);
    renamed.made.clear();
    assert_eq!(bound(&renamed, None), 1);
    assert_eq!(bound(&renamed, Some("zeta")), 0);
    let mut left = renamed.clone();
    for record in &mut left.projects {
        record.checkouts.clear();
    }
    assert_eq!(bound(&left, None), 0);
    renamed.made = vec!["zeta".into()];
    assert!(!runs_declared_in(&renamed, &here.id, None));
    assert!(!runs_declared_in(&renamed, &here.id, Some("zeta")));
    // Alone again: the others' checkouts and places go.
    let records = records_in(&state, 4, Some(&[]), false, None, no_temp()).unwrap();
    let api = records.iter().find(|r| r.id == here.id).unwrap();
    assert!(api.checkouts.iter().all(|c| c.worker.is_empty()));
    assert!(on_disk(&state).places.is_empty());
}

#[test]
fn a_local_record_with_no_checkout_left_goes_unless_something_names_it() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap().join("state");
    let on = |path: &str| Checkout {
        place: "lab".into(),
        path: path.into(),
        seen_ms: 5,
        state: CheckoutState::Present,
        worker: String::new(),
        worktree: false,
    };
    let reported = |id: &str, checkouts: Vec<Checkout>| ProjectRecord {
        id: id.into(),
        name: id.rsplit(':').next().unwrap().into(),
        checkouts,
        ..ProjectRecord::default()
    };
    let reports = vec![
        reported("local:host:aaaa", vec![on("/s/lab/a")]),
        reported("local:host:bbbb", vec![on("/s/lab/b")]),
        reported("git:git.example.dev/o/c", vec![on("/s/lab/c")]),
    ];
    assert!(merge_in(&state, "lab", &reports, 6).unwrap());
    // The sandbox goes: none of them has a checkout left.
    let named = |id: &str| id == "local:host:bbbb";
    let records = records_in(&state, 8, Some(&[]), false, Some(&named), no_temp()).unwrap();
    let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
    // The unnamed local one goes; a named one stays, and a git one,
    // which a launch can clone, stays too.
    assert!(!ids.contains(&"local:host:aaaa"), "{ids:?}");
    assert!(ids.contains(&"local:host:bbbb"), "{ids:?}");
    assert!(ids.contains(&"git:git.example.dev/o/c"), "{ids:?}");
    assert!(ids.contains(&CHATS_ID), "{ids:?}");
}

#[test]
fn a_gone_checkout_present_again_goes_at_once_and_its_emptied_record_with_it() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let state = base.join("state");
    let repo = base.join("home");
    std::fs::create_dir_all(&repo).unwrap();
    let path = repo.to_str().unwrap();
    let at = |state: CheckoutState, worktree: bool| Checkout {
        worker: String::new(),
        place: HOST.into(),
        path: path.into(),
        seen_ms: 5,
        state,
        worktree,
    };
    let record = |id: &str, name: &str, checkouts: Vec<Checkout>| ProjectRecord {
        id: id.into(),
        name: name.into(),
        checkouts,
        ..ProjectRecord::default()
    };
    // The folder's id moved (`local:host:old`, gone there), and it was a
    // worktree once (gone, under its record now).
    let saved = Saved {
        projects: vec![
            record(
                "local:host:old",
                "home",
                vec![at(CheckoutState::Gone, false)],
            ),
            record(
                "local:host:new",
                "home-2",
                vec![
                    at(CheckoutState::Present, false),
                    at(CheckoutState::Gone, true),
                ],
            ),
        ],
        ..Saved::default()
    };
    update_in(&state, |stored| {
        *stored = saved;
        true
    })
    .unwrap();
    let named = |_: &str| false;
    let records = records_in(&state, 6, None, false, Some(&named), no_temp()).unwrap();
    let ids: Vec<&str> = records.iter().map(|r| r.id.as_str()).collect();
    assert!(!ids.contains(&"local:host:old"), "{ids:?}");
    let new = records.iter().find(|r| r.id == "local:host:new").unwrap();
    assert_eq!(new.checkouts, [at(CheckoutState::Present, false)]);

    // A sandbox's report keeping one gone, though present again, files
    // only the present one.
    let on_lab = |state: CheckoutState, worktree: bool| Checkout {
        place: "lab".into(),
        ..at(state, worktree)
    };
    let reports = vec![record(
        "local:host:lab",
        "lab",
        vec![
            on_lab(CheckoutState::Present, false),
            on_lab(CheckoutState::Gone, true),
        ],
    )];
    assert!(merge_in(&state, "lab", &reports, 7).unwrap());
    let saved = on_disk(&state);
    let lab = saved
        .projects
        .iter()
        .find(|r| r.id == "local:host:lab")
        .unwrap();
    assert_eq!(lab.checkouts, [on_lab(CheckoutState::Present, false)]);
}

#[test]
fn a_coordinated_cache_drops_a_record_the_coordinator_no_longer_holds() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap().join("state");
    let own = Checkout {
        worker: String::new(),
        place: HOST.into(),
        path: "/h/mine".into(),
        seen_ms: 5,
        state: CheckoutState::Present,
        worktree: false,
    };
    let theirs = Checkout {
        worker: "bbbb".into(),
        place: "beta".into(),
        path: "/b/gone".into(),
        ..own.clone()
    };
    let record = |id: &str, checkouts: Vec<Checkout>| ProjectRecord {
        id: id.into(),
        name: id.into(),
        checkouts,
        ..ProjectRecord::default()
    };
    update_in(&state, |saved| {
        saved.projects = vec![
            record("local:host:mine", vec![own.clone()]),
            record("local:beta:dropped", vec![theirs.clone()]),
            record("local:beta:empty", Vec::new()),
        ];
        true
    })
    .unwrap();
    let reply = ProjectsSyncReply {
        me: "alpha".into(),
        records: Vec::new(),
        places: Vec::new(),
        trust: Default::default(),
        bindings: Default::default(),
        workflows: Default::default(),
        made: Vec::new(),
        runs: Vec::new(),
    };
    assert!(adopt_in(&state, reply).unwrap());
    // Its own, not yet filed, stays for the next sync to file.
    let ids: Vec<String> = on_disk(&state).projects.into_iter().map(|r| r.id).collect();
    assert_eq!(ids, ["local:host:mine"]);
}

#[test]
fn a_record_its_own_sandbox_took_over_goes_unless_something_names_it() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap().join("state");
    let record = |id: &str, name: &str, color: u32, place: Option<&str>| ProjectRecord {
        id: id.into(),
        name: name.into(),
        color,
        checkouts: place
            .map(|place| Checkout {
                worker: String::new(),
                place: place.into(),
                path: format!("/s/{place}/{name}"),
                seen_ms: 5,
                state: CheckoutState::Present,
                worktree: false,
            })
            .into_iter()
            .collect(),
        ..ProjectRecord::default()
    };
    let projects = vec![
        // Its folder moved into sandbox `home` before the take-over could
        // see it: no checkout left anywhere.
        record("git:git.example.dev/o/home", "Home", 3, None),
        record("local:home:aaaa", "home-2", 0, Some("home")),
        // Another sandbox's, and one whose name no sandbox has.
        record("git:git.example.dev/o/api", "api", 4, None),
        record("local:api:bbbb", "api-2", 0, Some("api")),
        record("git:git.example.dev/o/web", "web", 5, None),
    ];
    update_in(&state, |saved| {
        saved.projects = projects;
        true
    })
    .unwrap();
    let named = |id: &str| id == "git:git.example.dev/o/api";
    let records = records_in(&state, 6, None, false, Some(&named), no_temp()).unwrap();
    let by_id = |id: &str| records.iter().find(|r| r.id == id);
    assert!(by_id("git:git.example.dev/o/home").is_none(), "{records:?}");
    let home = by_id("local:home:aaaa").unwrap();
    assert_eq!((home.name.as_str(), home.color), ("Home", 3));
    // Trusted or scheduled: it stays, and so do the names.
    assert_eq!(by_id("local:api:bbbb").unwrap().name, "api-2");
    assert!(by_id("git:git.example.dev/o/api").is_some());
    assert!(by_id("git:git.example.dev/o/web").is_some());
}

#[test]
fn a_sandbox_project_keeps_its_name_when_the_record_it_took_over_was_unused() {
    let temp = tempfile::tempdir().unwrap();
    let state = temp.path().canonicalize().unwrap().join("state");
    let record = |id: &str, name: &str, color: u32, place: Option<&str>| ProjectRecord {
        id: id.into(),
        name: name.into(),
        color,
        checkouts: place
            .map(|place| Checkout {
                worker: String::new(),
                place: place.into(),
                path: format!("/s/{place}"),
                seen_ms: 5,
                state: CheckoutState::Present,
                worktree: false,
            })
            .into_iter()
            .collect(),
        ..ProjectRecord::default()
    };
    update_in(&state, |saved| {
        saved.projects = vec![
            // The host's record of the folder the sandbox was made from,
            // a local one with no checkout left: unused.
            record("local:host:2e60", "sandbox-a", 7, None),
            record("local:sandbox-a:b99f", "sandbox-a-2", 0, Some("sandbox-a")),
            // Its old record already gone: the number goes all the same.
            record("local:sandbox-b:c0de", "sandbox-b-2", 0, Some("sandbox-b")),
            // A record holding the name keeps it; one the owner named stays.
            record("git:git.example.dev/o/api", "api", 4, Some("host")),
            record("local:api:d00d", "api-2", 0, Some("api")),
            record("local:web:e00e", "Storefront", 0, Some("web")),
        ];
        true
    })
    .unwrap();
    let named = |_: &str| false;
    let records = records_in(&state, 6, None, false, Some(&named), no_temp()).unwrap();
    let by_id = |id: &str| records.iter().find(|r| r.id == id);
    assert!(by_id("local:host:2e60").is_none(), "{records:?}");
    let own = by_id("local:sandbox-a:b99f").unwrap();
    assert_eq!((own.name.as_str(), own.color), ("sandbox-a", 7));
    assert_eq!(by_id("local:sandbox-b:c0de").unwrap().name, "sandbox-b");
    assert_eq!(by_id("local:api:d00d").unwrap().name, "api-2");
    assert_eq!(by_id("local:web:e00e").unwrap().name, "Storefront");
}

#[test]
fn names_and_places_are_set_one_by_one() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let state = base.join("state");
    for name in ["one", "two"] {
        let repo = base.join(name);
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        observe_in(&state, repo.to_str().unwrap(), 1).unwrap();
    }
    let records = records_in(&state, 2, None, false, None, no_temp()).unwrap();
    let one = records.iter().find(|r| r.name == "one").unwrap().id.clone();
    let rename = |name| Change {
        name: Some(name),
        default_place: None,
    };
    assert!(set_in(&state, &one, &rename("two")).is_err());
    assert!(set_in(&state, &one, &rename("chats")).is_err());
    assert!(set_in(&state, &one, &rename("bad\nname")).is_err());
    assert!(set_in(&state, &one, &rename("recipes · Ana")).is_err());
    assert_eq!(
        set_in(&state, &one, &rename("first")).unwrap().name,
        "first"
    );
    assert!(set_in(&state, CHATS_ID, &rename("x")).is_err());
    let placed = Change {
        name: None,
        default_place: Some("host"),
    };
    assert_eq!(
        set_in(&state, CHATS_ID, &placed).unwrap().default_place,
        HOST
    );
    assert!(
        set_in(&state, "git:nowhere/x", &placed)
            .unwrap_err()
            .to_string()
            .starts_with("project_unknown")
    );
}
