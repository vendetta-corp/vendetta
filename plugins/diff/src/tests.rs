//! The plugin in process against a stand-in worker: its commands, the pages
//! it publishes, and how it follows a fixture repo and an agent's turns.
use super::*;
use std::{
    collections::BTreeSet,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    process::{Child, Command},
    sync::{Arc, Mutex},
    thread,
};

#[test]
fn settings_schema_is_current() {
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("diff");
}

/// What the stand-in worker serves and what the plugin sent it.
#[derive(Default)]
struct Worker {
    agents: Vec<Value>,
    history: Vec<Value>,
    histories_read: usize,
    /// Pages as last set, by id.
    pages: BTreeMap<String, Value>,
    /// Every `ui_set_page` refused.
    refused: Vec<String>,
    contributions: Option<Value>,
    annotations: Vec<Value>,
    /// The journal of deletions; none: it cannot be read.
    deletions: Option<Vec<Value>>,
    /// What `ui_take` answers, and the last `ui_reply`.
    taken: Value,
    replied: Value,
    /// It gave up on the call before this method came, which it refuses.
    gave_up: &'static str,
}

/// A worker stand-in on one end of a socket pair: answers each call as the
/// worker would, refusing a page with a node over 16 KiB.
fn serve(stream: UnixStream, worker: Arc<Mutex<Worker>>) {
    thread::spawn(move || {
        let mut writer = stream.try_clone().unwrap();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            let frame: Value = serde_json::from_str(&line).unwrap();
            let method = frame["method"].as_str().unwrap_or_default();
            let params = &frame["params"];
            let mut state = worker.lock().unwrap();
            let reply: Result<Value, String> = match method {
                "hello" => {
                    Ok(json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "/x"}))
                }
                "list_agents" => Ok(json!({"agents": state.agents})),
                "list_history" => {
                    state.histories_read += 1;
                    Ok(json!({"entries": state.history}))
                }
                "teams" => Ok(json!({"managers": {}})),
                "deletions_list" => match &state.deletions {
                    Some(requests) if params["since"] == requests.len() => {
                        Ok(json!({"generation": requests.len(), "unchanged": true}))
                    }
                    Some(requests) => {
                        Ok(json!({"requests": requests, "generation": requests.len()}))
                    }
                    None => Err("The journal cannot be read".into()),
                },
                late if late == state.gave_up => {
                    Err("ui_call_unknown: no such call for this plugin".into())
                }
                "ui_take" => Ok(state.taken.clone()),
                "ui_reply" => {
                    state.replied = params.clone();
                    Ok(json!({}))
                }
                "read_agent_history" => Ok(json!({"messages": []})),
                "ui_set_page" => {
                    let too_big = params["nodes"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .find(|(_, node)| serde_json::to_string(node).unwrap().len() > 16 * 1024);
                    match too_big {
                        Some((key, _)) => {
                            let error = format!("Node {key} is over 16 KiB");
                            state.refused.push(error.clone());
                            Err(error)
                        }
                        None => {
                            let page = params["page"].as_str().unwrap().to_owned();
                            state.pages.insert(page, params.clone());
                            Ok(json!({}))
                        }
                    }
                }
                "ui_remove_page" => {
                    state
                        .pages
                        .remove(params["page"].as_str().unwrap_or_default());
                    Ok(json!({}))
                }
                "ui_set_contributions" => {
                    state.contributions = Some(params.clone());
                    Ok(json!({}))
                }
                "annotate_agents" => {
                    state
                        .annotations
                        .extend(params["set"].as_array().into_iter().flatten().cloned());
                    Ok(json!({}))
                }
                _ => Ok(json!({})),
            };
            drop(state);
            let response = match reply {
                Ok(result) => json!({"type": "response", "id": frame["id"], "result": result}),
                Err(error) => json!({"type": "response", "id": frame["id"], "error": error}),
            };
            if writeln!(writer, "{response}").is_err() {
                break;
            }
        }
    });
}

mod deleted;

struct Rig {
    plugin: Plugin,
    worker: Arc<Mutex<Worker>>,
    _temp: tempfile::TempDir,
    root: PathBuf,
}

/// The plugin over a stand-in worker, its state in `root/state`, loading
/// whatever changes.json is there.
fn rig(temp: tempfile::TempDir) -> Rig {
    let root = temp.path().to_owned();
    let worker = Arc::new(Mutex::new(Worker::default()));
    let (ours, theirs) = UnixStream::pair().unwrap();
    serve(theirs, worker.clone());
    let client = Client::over(ours, PLUGIN).unwrap();
    let state = root.join("state");
    let store = Store::load(&state.join("changes.json")).unwrap();
    Rig {
        plugin: Plugin::new(client, state, store),
        worker,
        _temp: temp,
        root,
    }
}

impl Rig {
    fn page(&self, id: &str) -> Value {
        self.worker
            .lock()
            .unwrap()
            .pages
            .get(id)
            .cloned()
            .unwrap_or_else(|| panic!("no page {id}"))
    }

    /// A page built on request, as a device opening it makes the worker ask.
    fn open(&mut self, id: &str) -> Value {
        self.plugin.publish_wanted(id).unwrap();
        self.page(id)
    }

    fn set_agent(&self, agent: Value) {
        self.worker.lock().unwrap().agents = vec![agent];
    }
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(repo: &Path, name: &str, text: &str, message: &str) {
    std::fs::write(repo.join(name), text).unwrap();
    git(repo, &["add", name]);
    git(repo, &["commit", "-q", "-m", message]);
}

fn nodes(page: &Value) -> &serde_json::Map<String, Value> {
    page["nodes"].as_object().unwrap()
}

fn kind<'a>(page: &'a Value, kind: &str) -> Vec<(&'a String, &'a Value)> {
    nodes(page)
        .iter()
        .filter(|(_, n)| n["kind"] == kind)
        .collect()
}

fn line(sign: &str, text: &str) -> Value {
    json!([sign, text])
}

/// A process standing for the agent, in its work tree, killed when dropped.
struct AgentProcess(Child);

impl Drop for AgentProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

const KEY: &str = "vendetta:conversation:v1/6:claude/36:00000001-aaaa-bbbb-cccc-dddddddddddd";

fn agent(pid: u32, state: &str) -> Value {
    json!({"id": "agent-1", "conversation_key": KEY, "pid": pid, "state": state,
        "process_key": "p1", "title": "", "project": "diff-project", "updated_ms": now_ms()})
}

/// The fixture repo: a branch of two commits off main, and a hook and
/// monitor that leave a witness if anything runs them.
fn project(root: &Path) -> (PathBuf, PathBuf) {
    let project = root.join("diff-project");
    std::fs::create_dir(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    commit(&project, "app.rs", "fn main() {\n    run();\n}\n", "Start");
    git(&project, &["checkout", "-q", "-b", "retry"]);
    commit(
        &project,
        "app.rs",
        "fn main() {\n    let tries = 3;\n    run(tries);\n}\n",
        "Retry three times",
    );
    commit(&project, "Cargo.lock", &"version = 4\n".repeat(30), "Lock");
    let witness = root.join("hook-ran");
    let script = root.join("hook.sh");
    std::fs::write(&script, format!("#!/bin/sh\ntouch {}\n", witness.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(
        &project,
        &["config", "core.fsmonitor", script.to_str().unwrap()],
    );
    for hook in ["reference-transaction", "post-checkout", "post-merge"] {
        let path = project.join(".git/hooks").join(hook);
        std::fs::copy(&script, &path).unwrap();
    }
    (project, witness)
}

fn caller(project: &Path) -> Caller {
    Caller {
        conversation_key: Some(KEY.into()),
        cwd: Some(project.to_string_lossy().into_owned()),
        ..Caller::default()
    }
}

fn owner() -> Caller {
    Caller {
        owner: true,
        ..Caller::default()
    }
}

#[test]
fn an_agent_s_change_opens_follows_its_branch_and_shows_every_view() {
    let mut rig = rig(tempfile::tempdir().unwrap());
    let (project, witness) = project(&rig.root);
    let common = project.join(".git");
    let process = AgentProcess(
        Command::new("sleep")
            .arg("60")
            .current_dir(&project)
            .spawn()
            .unwrap(),
    );
    rig.set_agent(agent(process.0.id(), "idle"));
    rig.plugin.read_context().unwrap();
    // Checking out the fixture ran its hooks; from here nothing may.
    let _ = std::fs::remove_file(&witness);

    // An agent opens a change with `vendetta diff open`, owned by the agent the worker found.
    let me = caller(&project);
    let change = rig
        .plugin
        .command("open", &json!({"title": "Retry the run"}), &me)
        .unwrap();
    assert_eq!(change["owner"], KEY);
    assert_eq!(
        (change["branch"].as_str(), change["base"].as_str()),
        (Some("retry"), Some("main"))
    );
    assert_eq!(
        (change["commits"].as_u64(), change["revision"].as_u64()),
        (Some(2), Some(1))
    );
    let id = change["id"].as_str().unwrap().to_owned();
    assert_eq!(change["link"], format!("vendetta://page/diff/change-{id}"));
    let again = rig
        .plugin
        .command("open", &json!({"title": "Twice"}), &me)
        .unwrap_err();
    assert!(
        format!("{again:#}").contains("already has your open change"),
        "{again:#}"
    );
    let listed = rig
        .plugin
        .command("list", &json!({"all": true}), &owner())
        .unwrap();
    assert_eq!(listed["changes"].as_array().unwrap().len(), 1);
    let refused = rig
        .plugin
        .command("open", &json!({"title": "x"}), &owner())
        .unwrap_err();
    assert!(format!("{refused:#}").contains("agent"), "{refused:#}");
    let mine = rig.plugin.command("list", &json!({}), &me).unwrap();
    assert_eq!(mine["changes"][0]["id"], id.as_str());

    // The Changes nav entry and page.
    rig.plugin.publish().unwrap();
    let contributions = rig.worker.lock().unwrap().contributions.clone().unwrap();
    assert!(
        contributions["contributions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "changes" && c["slot"] == "nav")
    );
    let listing = rig.page("changes");
    let row = &listing["nodes"][format!("c:{id}")];
    assert_eq!(row["title"], "Retry the run");
    assert_eq!(row["facets"]["agent"], json!([KEY]));

    // The change, built on request, with its files, hunks, and marks.
    let page_id = format!("change-{id}");
    let page = rig.open(&page_id);
    let files: BTreeMap<&str, &String> = kind(&page, "diff_file")
        .into_iter()
        .map(|(k, n)| (n["path"].as_str().unwrap(), k))
        .collect();
    assert_eq!(
        files.keys().copied().collect::<Vec<_>>(),
        ["Cargo.lock", "app.rs"]
    );
    let lock = &page["nodes"][files["Cargo.lock"]];
    assert_eq!(
        (lock["collapsed"].as_bool(), lock["reason"].as_str()),
        (Some(true), Some("lockfile"))
    );
    let hunk_key = page["nodes"][files["app.rs"]]["children"][0]
        .as_str()
        .unwrap();
    let hunk = &page["nodes"][hunk_key];
    assert_eq!(hunk["kind"], "diff_hunk");
    assert!(
        hunk["lines"]
            .as_array()
            .unwrap()
            .contains(&line("+", "    let tries = 3;"))
    );
    assert!(
        hunk["mark"]["labels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l.as_str().unwrap().contains("new 2"))
    );
    let tree = kind(&page, "file_tree")[0].1;
    let mut paths: Vec<&str> = tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    paths.sort();
    assert_eq!(paths, ["Cargo.lock", "app.rs"]);
    // The page names the agent's chat, which marks reach; a mark names a node
    // and the words its `mark` gives it, so a node the page lacks takes none.
    assert_eq!(
        page["nodes"][page["root"].as_str().unwrap()]["chat_key"],
        KEY
    );
    assert!(page["nodes"].get("h:9:9:9:9").is_none());
    assert!(
        hunk["mark"]["item"].as_str().unwrap().ends_with("· app.rs"),
        "{}",
        hunk["mark"]
    );
    assert!(
        hunk["mark"]["labels"][1]
            .as_str()
            .unwrap()
            .starts_with("old 2"),
        "{}",
        hunk["mark"]
    );
    assert!(page["nodes"][files["app.rs"]]["mark"]["item"].is_string());

    // A new commit is revision 2, picked in the revision picker; revision 1 still opens.
    commit(
        &project,
        "app.rs",
        "fn main() {\n    let tries = 5;\n    run(tries);\n}\n",
        "Five tries",
    );
    assert!(rig.plugin.refresh_repo(&common).unwrap());
    rig.plugin.publish().unwrap();
    let page = rig.page(&page_id);
    let options = page["nodes"]["revisions"]["options"].as_array().unwrap();
    let labels: Vec<&str> = options
        .iter()
        .map(|o| o["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["Revision 2 · latest", "Revision 1"]);
    assert_eq!(options[0]["selected"], true);
    assert_eq!(options[1]["on"], json!({"page": format!("{page_id}-r1")}));
    let first = rig.open(&format!("{page_id}-r1"));
    let all: Vec<&Value> = nodes(&first).values().collect();
    assert!(all.iter().any(|n| {
        n["lines"]
            .as_array()
            .is_some_and(|l| l.contains(&line("+", "    let tries = 3;")))
    }));
    assert!(all.iter().any(
        |n| n["kind"] == "notice" && n["kicker"].as_str().unwrap_or_default().contains("newer")
    ));
    let old = rig.open(&format!("commits-{id}-r1"));
    assert_eq!(old["nodes"]["newer"]["kicker"], "r2 is newer");
    assert_eq!(
        old["nodes"]["newer"]["on"],
        json!({"page": format!("commits-{id}-r2")})
    );

    // Branch vs base has the views' control.
    let views = kind(&page, "segmented")[0].1;
    let labels: Vec<&str> = views["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["label"].as_str().unwrap())
        .collect();
    assert_eq!(
        labels,
        ["This turn", "Uncommitted", "Branch vs main", "Commits"]
    );
    assert_eq!(views["options"][2]["short"], "Branch");
    assert_eq!(views["options"][2]["selected"], true);
    assert_eq!(
        views["options"][3]["on"],
        json!({"page": format!("commits-{id}")})
    );
    assert_eq!(views["options"][3]["count"], 3);

    // Commits, newest first; one opens its own diff, marks on it name that commit.
    let commits = rig.open(&format!("commits-{id}"));
    let list = kind(&commits, "list")[0].1;
    let rows: Vec<&Value> = list["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| &commits["nodes"][k.as_str().unwrap()])
        .collect();
    let titles: Vec<&str> = rows.iter().map(|r| r["title"].as_str().unwrap()).collect();
    assert_eq!(titles, ["Five tries", "Lock", "Retry three times"]);
    assert_eq!(rows[0]["spans"][0]["mono"], true);
    assert_eq!(rows[0]["spans"][0]["text"].as_str().unwrap().len(), 8);
    let one_id = rows[0]["on"]["page"].as_str().unwrap().to_owned();
    assert!(one_id.starts_with(&format!("commit-{id}-")), "{one_id}");
    let one = rig.open(&one_id);
    let hunks = kind(&one, "diff_hunk");
    assert_eq!(hunks.len(), 1);
    assert!(
        hunks[0].1["lines"]
            .as_array()
            .unwrap()
            .contains(&line("+", "    let tries = 5;"))
    );
    assert!(
        hunks[0].1["mark"]["item"]
            .as_str()
            .unwrap()
            .contains(" commit ")
    );
    assert!(kind(&one, "segmented").is_empty());
    assert_eq!(one["nodes"]["back"]["back"], true);
    assert_eq!(
        one["nodes"]["back"]["on"],
        json!({"page": format!("commits-{id}")})
    );

    // A lockfile starts collapsed with its hunks off the page; loading it adds only its hunks.
    let lock_key = files["Cargo.lock"].clone();
    let lock = &page["nodes"][&lock_key];
    assert_eq!(lock["lazy"], true);
    assert_eq!(lock["children"], json!([]));
    let load = lock["actions"][0]["on"].clone();
    rig.plugin
        .action(
            load["action"].as_str().unwrap(),
            &json!({"page": page_id, "node": lock_key, "args": load["args"]}),
        )
        .unwrap();
    let loaded = rig.page(&page_id);
    let added: BTreeSet<&String> = nodes(&loaded)
        .keys()
        .filter(|k| !nodes(&page).contains_key(*k))
        .collect();
    assert!(
        !added.is_empty() && added.iter().all(|k| k.starts_with("h:")),
        "{added:?}"
    );
    let children: BTreeSet<&String> = loaded["nodes"][&lock_key]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| nodes(&loaded).get_key_value(k.as_str().unwrap()).unwrap().0)
        .collect();
    assert_eq!(children, added);

    // Uncommitted: unstaged and untracked work, read when opened, marked like any page.
    std::fs::write(
        project.join("app.rs"),
        "fn main() {\n    let tries = 5;\n    run(tries); // not yet\n}\n",
    )
    .unwrap();
    std::fs::write(project.join("notes.txt"), "an untracked note\n").unwrap();
    let work_id = format!("work-{id}");
    let work = rig.open(&work_id);
    assert_eq!(kind(&work, "notice")[0].1["kicker"], "Not committed yet");
    let tree = kind(&work, "file_tree")[0].1;
    let entries: BTreeSet<(&str, &str)> = tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["path"].as_str().unwrap(), e["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        entries,
        BTreeSet::from([("app.rs", "unstaged"), ("notes.txt", "untracked")])
    );
    let work_hunk = kind(&work, "diff_hunk")
        .into_iter()
        .find(|(_, n)| {
            n["lines"]
                .as_array()
                .unwrap()
                .contains(&line("+", "    run(tries); // not yet"))
        })
        .unwrap()
        .1;
    assert!(
        work_hunk["mark"]["item"]
            .as_str()
            .unwrap()
            .contains(" uncommitted ")
    );
    // Opened again, it reads the work tree again.
    std::fs::remove_file(project.join("notes.txt")).unwrap();
    let again = rig.open(&work_id);
    let tree = kind(&again, "file_tree")[0].1;
    assert_eq!(tree["entries"].as_array().unwrap().len(), 1);
    assert_eq!(tree["entries"][0]["path"], "app.rs");
    git(&project, &["checkout", "--", "app.rs"]);

    // This turn: the work tree against how it was when the agent's turn began.
    let owner_key = rig.plugin.store.changes[&id].owner.clone();
    let state_root = rig.plugin.root.clone();
    std::fs::write(project.join("before.txt"), "there at the start\n").unwrap();
    rig.plugin
        .turns
        .begin(&state_root, &owner_key, project.clone(), now_ms());
    for _ in 0..400 {
        if matches!(rig.plugin.turns.get(&owner_key), Some(turn::Slot::Ready(_))) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let empty = rig.open(&format!("turn-{id}"));
    assert_eq!(
        kind(&empty, "empty")[0].1["title"],
        "Nothing changed this turn"
    );
    std::fs::write(
        project.join("app.rs"),
        "fn main() {\n    let tries = 5;\n    run(tries); // in the turn\n}\n",
    )
    .unwrap();
    std::fs::write(project.join("turn-note.txt"), "made in the turn\n").unwrap();
    std::fs::write(
        project.join("before.txt"),
        "there at the start\nand edited\n",
    )
    .unwrap();
    let this_turn = rig.open(&format!("turn-{id}"));
    let tree = kind(&this_turn, "file_tree")[0].1;
    let entries: BTreeSet<(&str, &str)> = tree["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["path"].as_str().unwrap(), e["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        entries,
        BTreeSet::from([
            ("app.rs", "modified"),
            ("before.txt", "modified"),
            ("turn-note.txt", "added")
        ])
    );
    let views = kind(&this_turn, "segmented")[0].1;
    assert!(
        views["options"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["label"] == "This turn" && o["selected"] == true)
    );
    // The edit made before the turn is not in its diff.
    let before_hunk = kind(&this_turn, "diff_hunk").into_iter().any(|(_, n)| {
        n["lines"]
            .as_array()
            .unwrap()
            .contains(&line("+", "there at the start"))
    });
    assert!(!before_hunk);
    assert!(
        kind(&this_turn, "diff_hunk")
            .into_iter()
            .any(|(_, n)| n["mark"]["item"].as_str().unwrap().contains(" this turn "))
    );
    for name in ["before.txt", "turn-note.txt"] {
        std::fs::remove_file(project.join(name)).unwrap();
    }
    git(&project, &["checkout", "--", "app.rs"]);

    // A fast-forward shows the change merged; a deleted branch keeps its revisions.
    git(&project, &["checkout", "-q", "main"]);
    git(&project, &["merge", "-q", "--ff-only", "retry"]);
    rig.plugin.refresh_repo(&common).unwrap();
    rig.plugin.publish().unwrap();
    assert_eq!(rig.page(&page_id)["nodes"]["merged"]["kicker"], "Merged");
    git(&project, &["branch", "-q", "-D", "retry"]);
    rig.plugin.refresh_repo(&common).unwrap();
    let kept = rig.open(&format!("{page_id}-r1"));
    assert!(!kind(&kept, "diff_hunk").is_empty());

    // Reading the repo ran none of its hooks or monitors.
    let _ = std::fs::remove_file(&witness);
    commit(&project, "other.rs", "x\n", "Later work");
    let _ = std::fs::remove_file(&witness);
    rig.plugin
        .command("update", &json!({"id": id}), &owner())
        .unwrap();
    rig.plugin.publish().unwrap();
    assert!(!witness.exists(), "a hook or fsmonitor of the repo ran");
}

#[test]
fn a_turn_ending_with_commits_on_a_branch_in_no_change_opens_one() {
    let mut rig = rig(tempfile::tempdir().unwrap());
    let (project, _) = project(&rig.root);
    git(&project, &["checkout", "-q", "main"]);
    git(&project, &["checkout", "-q", "-b", "solo"]);
    let process = AgentProcess(
        Command::new("sleep")
            .arg("60")
            .current_dir(&project)
            .spawn()
            .unwrap(),
    );
    let pid = process.0.id();
    let turn = |rig: &mut Rig, work: &dyn Fn()| {
        for state in ["running", "idle"] {
            rig.set_agent(agent(pid, state));
            rig.plugin.read_context().unwrap();
            if state == "running" {
                work();
            }
        }
        rig.plugin.publish().unwrap();
    };
    rig.set_agent(agent(pid, "idle"));
    rig.plugin.read_context().unwrap();
    turn(&mut rig, &|| {
        commit(&project, "solo.rs", "solo\n", "Solo work")
    });
    // It opens itself, titled by the commit as the agent has no title, and
    // is the agent's annotated current change.
    let me = caller(&project);
    let listed = rig.plugin.command("list", &json!({}), &me).unwrap();
    let solo = listed["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["branch"] == "solo")
        .unwrap()
        .clone();
    assert_eq!(solo["title"], "Solo work");
    assert_eq!(solo["commits"], 1);
    assert_eq!(solo["owner"], KEY);
    let annotations = rig.worker.lock().unwrap().annotations.clone();
    assert!(
        annotations.iter().any(|a| a["conversation_key"] == KEY
            && a["key"] == "change"
            && a["value"] == solo["link"]),
        "{annotations:?}"
    );
    let mine = rig.open(&format!("agent-{}", pages::short(KEY)));
    assert!(mine["nodes"].get("uncovered").is_none());
    assert!(mine["nodes"].to_string().contains("Solo work"));

    // A commit on that branch next turn updates it; none opens.
    turn(&mut rig, &|| {
        commit(&project, "solo.rs", "solo 2\n", "More solo work")
    });
    let listed = rig.plugin.command("list", &json!({}), &me).unwrap();
    let solos: Vec<&Value> = listed["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["branch"] == "solo")
        .collect();
    assert_eq!(solos.len(), 1);
    assert_eq!(solos[0]["revision"], 2);
}

#[test]
fn a_pass_over_the_changes_stops_once_the_worker_asks_the_plugin_to_end() {
    let mut rig = rig(tempfile::tempdir().unwrap());
    let (project, _) = project(&rig.root);
    let common = project.join(".git");
    git(&project, &["checkout", "-q", "main"]);
    git(&project, &["checkout", "-q", "-b", "stop"]);
    let process = AgentProcess(
        Command::new("sleep")
            .arg("60")
            .current_dir(&project)
            .spawn()
            .unwrap(),
    );
    let pid = process.0.id();
    for state in ["idle", "running"] {
        rig.set_agent(agent(pid, state));
        rig.plugin.read_context().unwrap();
    }
    commit(&project, "stop.rs", "one\n", "First");
    rig.set_agent(agent(pid, "idle"));
    rig.plugin.read_context().unwrap();
    let me = caller(&project);
    let revision = |rig: &mut Rig| {
        let listed = rig.plugin.command("list", &json!({}), &me).unwrap();
        listed["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["branch"] == "stop")
            .unwrap()["revision"]
            .clone()
    };
    assert_eq!(revision(&mut rig), 1);
    commit(&project, "stop.rs", "two\n", "Second");
    // Asked to end, a pass reads no change: the worker's 20 s would end it mid-pass.
    rig.plugin.stopping = || true;
    assert!(!rig.plugin.refresh_repo(&common).unwrap());
    assert!(!rig.plugin.recheck());
    assert_eq!(revision(&mut rig), 1);
    rig.plugin.stopping = || false;
    assert!(rig.plugin.refresh_repo(&common).unwrap());
    assert_eq!(revision(&mut rig), 2);
}

#[test]
fn a_long_branch_keeps_its_newest_commits_and_still_counts_and_opens_the_rest() {
    let mut rig = rig(tempfile::tempdir().unwrap());
    let (project, _) = project(&rig.root);
    git(&project, &["checkout", "-q", "main"]);
    git(&project, &["checkout", "-q", "-b", "long"]);
    let process = AgentProcess(
        Command::new("sleep")
            .arg("60")
            .current_dir(&project)
            .spawn()
            .unwrap(),
    );
    let pid = process.0.id();
    rig.set_agent(agent(pid, "idle"));
    rig.plugin.read_context().unwrap();
    rig.set_agent(agent(pid, "running"));
    rig.plugin.read_context().unwrap();
    let total = store::KEPT + 2;
    for i in 0..total {
        commit(&project, "long.rs", &format!("{i}\n"), &format!("Step {i}"));
    }
    rig.set_agent(agent(pid, "idle"));
    rig.plugin.read_context().unwrap();
    rig.plugin.publish().unwrap();
    // A later turn on it moves it on, and reads the branch against it.
    rig.set_agent(agent(pid, "running"));
    rig.plugin.read_context().unwrap();
    commit(&project, "long.rs", "last\n", "Step last");
    rig.set_agent(agent(pid, "idle"));
    rig.plugin.read_context().unwrap();
    rig.plugin.publish().unwrap();
    let total = total + 1;

    let me = caller(&project);
    let listed = rig.plugin.command("list", &json!({}), &me).unwrap();
    let long = listed["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["branch"] == "long")
        .unwrap()
        .clone();
    assert_eq!(long["commits"], total);
    let id = long["id"].as_str().unwrap().to_owned();
    let kept = rig.plugin.store.changes[&id].latest().unwrap();
    assert_eq!(kept.n, 2);
    assert_eq!(kept.commits.len(), store::KEPT);
    assert_eq!(kept.commits[0].subject, "Step 3", "the newest are kept");
    // The commits it no longer records are its own: no work is left uncovered.
    let mine = rig.open(&format!("agent-{}", pages::short(KEY)));
    assert!(mine["nodes"].get("uncovered").is_none(), "{mine}");
    // The list shows all, and the oldest opens.
    let commits = rig.open(&format!("commits-{id}"));
    let list = kind(&commits, "list")[0].1;
    let keys = list["children"].as_array().unwrap();
    assert_eq!(keys.len(), total);
    let oldest = &commits["nodes"][keys[total - 1].as_str().unwrap()];
    assert_eq!(oldest["title"], "Step 0");
    let page = rig.open(oldest["on"]["page"].as_str().unwrap());
    assert!(page.to_string().contains("long.rs"), "{page}");
}

#[test]
fn the_commits_page_counts_lines_only_for_the_commits_it_shows() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    commit(&project, "a.txt", "start\n", "Start");
    git(&project, &["checkout", "-q", "-b", "long"]);
    for step in 0..build::COMMITS + 2 {
        let text: String = (0..=step).map(|line| format!("{line}\n")).collect();
        commit(&project, "a.txt", &text, &format!("Step {step}"));
    }
    let mut rig = rig(temp);
    let opened = rig
        .plugin
        .command("open", &json!({"title": "Long"}), &caller(&project))
        .unwrap();
    let change = opened["id"].as_str().unwrap().to_owned();
    let reads = |rig: &Rig| rig.plugin.cache.numstat_reads;
    let rows = |page: &Value| -> Vec<Value> {
        let keys = kind(page, "list")[0].1["children"].as_array().unwrap();
        keys.iter()
            .map(|key| page["nodes"][key.as_str().unwrap()].clone())
            .collect()
    };

    // The oldest commit's page counts it alone.
    let sha = git(
        &project,
        &["rev-parse", &format!("long~{}", build::COMMITS + 1)],
    );
    let one = rig.open(&format!("commit-{change}-{}", &sha[..12]));
    let header = kind(&one, "header")[0].1;
    assert_eq!(header["title"], "Step 0");
    assert!(
        header["subtitle"].as_str().unwrap().ends_with("+1 −1"),
        "{header}"
    );
    assert_eq!(reads(&rig), 1);

    let id = format!("commits-{change}");
    let page = rig.open(&id);
    let first = rows(&page);
    assert_eq!(first.len(), build::COMMITS);
    assert_eq!(reads(&rig), 1 + build::COMMITS);
    assert_eq!(page["nodes"]["more"]["label"], "Show 2 more");
    assert_eq!(first[0]["spans"][1]["text"], "+1 −0");

    rig.plugin.load(&id, &json!({}), true).unwrap();
    let page = rig.page(&id);
    let all = rows(&page);
    assert_eq!(all[..build::COMMITS], first[..]);
    assert_eq!(all[build::COMMITS + 1]["spans"][1]["text"], "+1 −1");
    assert_eq!(reads(&rig), build::COMMITS + 2);
    assert!(page["nodes"].get("more").is_none(), "{page}");
}

#[test]
fn a_commit_a_later_revision_replaced_opens_as_its_own_revision_s() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    let forge = "https://forge.example/team/work";
    git(&project, &["remote", "add", "origin", forge]);
    commit(&project, "a.txt", "one\n", "Start");
    git(&project, &["checkout", "-q", "-b", "work"]);
    commit(&project, "a.txt", "two\nthree\n", "First try");
    let mut rig = rig(temp);
    let opened = rig
        .plugin
        .command("open", &json!({"title": "Work"}), &caller(&project))
        .unwrap();
    let id = opened["id"].as_str().unwrap().to_owned();
    let replaced = git(&project, &["rev-parse", "work"]);
    std::fs::write(project.join("a.txt"), "four\n").unwrap();
    git(
        &project,
        &["commit", "-q", "-a", "--amend", "-m", "Second try"],
    );
    assert!(rig.plugin.refresh_repo(&project.join(".git")).unwrap());

    let mut pages = Vec::new();
    let first = (1, "First try", "+2 −1", format!("commits-{id}-r1"));
    let second = (2, "Second try", "+1 −1", format!("commits-{id}"));
    for (revision, title, counts, list) in [first, second] {
        let commits = rig.open(&format!("commits-{id}-r{revision}"));
        let key = kind(&commits, "list")[0].1["children"][0].as_str().unwrap();
        let row = &commits["nodes"][key];
        assert_eq!(row["title"], title);
        assert_eq!(row["spans"][1]["text"], counts);
        let one = row["on"]["page"].as_str().unwrap().to_owned();
        let page = rig.open(&one);
        assert_eq!(page["nodes"]["back"]["on"], json!({"page": list}));
        let marked = rig.plugin.index[&one].rev;
        assert_eq!(marked, revision, "a mark on it is on its own revision");
        pages.push(one);
        let header = kind(&page, "header")[0].1;
        assert_eq!(header["title"], title);
        assert!(page["nodes"].get("forge").is_none(), "not pushed: {page}");
        let subtitle = header["subtitle"].as_str().unwrap();
        let words: Vec<&str> = subtitle.split(" · ").collect();
        assert_eq!(words.len(), 3, "{subtitle}");
        assert!(!words[1].is_empty(), "its author: {subtitle}");
        assert_eq!(words[2], counts);
    }

    // Pushed before it was replaced: the forge has the first, not the second.
    git(
        &project,
        &["update-ref", "refs/remotes/origin/work", &replaced],
    );
    rig.plugin.refresh_repo(&project.join(".git")).unwrap();
    let page = rig.open(&pages[0]);
    assert_eq!(
        page["nodes"]["forge"]["on"]["url"],
        format!("{forge}/commit/{replaced}")
    );
    let page = rig.open(&pages[1]);
    assert!(page["nodes"].get("forge").is_none(), "{page}");
}

/// A change as the plugin keeps it: merged by agent `n`, its branch and base gone.
fn merged_change(n: usize, project: &Path, tip: &str) -> Value {
    json!({
        "id": format!("{n:08x}"), "title": format!("Change {n}"),
        "repo": {"common": project.join(".git"), "top": project},
        "branch": format!("gone-{n}"), "base": "gone-base",
        "owner": format!("vendetta:conversation:v1/6:claude/36:{n:08}-aaaa-bbbb-cccc-dddddddddddd"),
        "owner_title": format!("Agent number {n} on a long-named feature"), "project": format!("project-{}", n % 50),
        "created_ms": 1_700_000_000_000_i64 + n as i64, "state": "merged",
        "merged": {"how": "ancestor", "at_ms": 1_700_000_000_000_i64 + n as i64, "landed": 1},
        "revisions": [{"n": 1, "tip": tip, "merge_base": tip, "base_tip": tip, "commits": [],
            "seen_ms": 1_700_000_000_000_i64 + n as i64}],
        "active_ms": 1_700_000_000_000_i64 + n as i64,
    })
}

#[test]
fn many_merged_changes_publish_quietly_and_a_refused_page_never_stops_the_plugin() {
    // The page's bounds at 400 and more: pages::tests. Here, enough to read and
    // publish many gone branches quietly.
    const MANY: usize = 150;
    let temp = tempfile::tempdir().unwrap();
    // The repo: main, and an open change's branch; every merged change's branch and base are gone.
    let project = temp.path().join("project");
    std::fs::create_dir(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    commit(&project, "a.txt", "one\n", "Start");
    let tip = git(&project, &["rev-parse", "HEAD"]);
    git(&project, &["checkout", "-q", "-b", "live"]);
    commit(&project, "a.txt", "one\ntwo\n", "Two");
    let mut changes = serde_json::Map::new();
    for n in 0..MANY {
        changes.insert(format!("{n:08x}"), merged_change(n, &project, &tip));
    }
    let mut open = merged_change(MANY, &project, &tip);
    open["id"] = json!("open0001");
    open["branch"] = json!("live");
    open["base"] = json!("main");
    open["state"] = json!("open");
    open["merged"] = Value::Null;
    open["revisions"] = json!([]);
    changes.insert("open0001".into(), open);
    let write = |changes: &serde_json::Map<String, Value>| {
        let state = temp.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(
            state.join("changes.json"),
            json!({"changes": changes}).to_string(),
        )
        .unwrap();
    };
    write(&changes);
    let path = temp.path().to_owned();
    let mut rig = rig(temp);

    rig.plugin.read_context().unwrap();
    rig.plugin.recheck();
    rig.plugin.publish().unwrap();
    let page = rig.page("changes");
    let filters = serde_json::to_vec(&page["nodes"]["filters"]).unwrap().len();
    assert!(filters <= 16 * 1024, "{filters}");
    let listed: usize = nodes(&page)
        .iter()
        .filter(|(key, node)| key.starts_with("list") && node["kind"] == "list")
        .map(|(_, node)| node["children"].as_array().unwrap().len())
        .sum();
    assert_eq!(listed, MANY + 1);
    // The merged changes said nothing of their gone branches.
    let said: Vec<&String> = rig
        .plugin
        .said
        .keys()
        .filter(|what| what.starts_with("change ") && !what.contains("open0001"))
        .collect();
    assert!(said.is_empty(), "{said:?}");
    assert!(rig.worker.lock().unwrap().refused.is_empty());

    // A change whose row the worker refuses: said once, and the plugin keeps going.
    let mut huge = merged_change(MANY + 1, &path, &tip);
    huge["id"] = json!("huge0001");
    huge["title"] = json!("x".repeat(20_000));
    let huge: Change = serde_json::from_value(huge).unwrap();
    rig.plugin.store.changes.insert("huge0001".into(), huge);
    rig.plugin.publish().unwrap();
    let first = rig
        .plugin
        .said
        .get("page changes")
        .cloned()
        .expect("the refusal said");
    assert!(first.contains("16 KiB"), "{first}");
    rig.plugin.publish().unwrap();
    assert_eq!(rig.plugin.said.get("page changes"), Some(&first));
    assert_eq!(rig.worker.lock().unwrap().refused.len(), 2);
    let answered = rig
        .plugin
        .command("list", &json!({"all": true}), &owner())
        .unwrap();
    assert_eq!(answered["changes"].as_array().unwrap().len(), MANY + 2);
}

#[test]
fn a_pass_over_many_changes_yields_to_the_main_loop_and_keeps_what_it_checked() {
    let mut rig = rig(tempfile::tempdir().unwrap());
    let (project, _) = project(&rig.root);
    let common = project.join(".git");
    let process = AgentProcess(
        Command::new("sleep")
            .arg("60")
            .current_dir(&project)
            .spawn()
            .unwrap(),
    );
    rig.set_agent(agent(process.0.id(), "idle"));
    rig.plugin.read_context().unwrap();
    let opened = rig
        .plugin
        .command("open", &json!({"title": "One"}), &caller(&project))
        .unwrap();
    let id = opened["id"].as_str().unwrap().to_owned();
    // Three open changes on the branch, as a busy repo has hundreds.
    for n in 2..=3 {
        let mut copy = rig.plugin.store.changes[&id].clone();
        copy.id = format!("{id}{n}");
        rig.plugin.store.changes.insert(copy.id.clone(), copy);
    }
    let checked = |plugin: &Plugin| {
        let main = git::Mirror::open(&plugin.root.join("mirrors"), &common)
            .unwrap()
            .resolve("refs/heads/main")
            .unwrap();
        plugin
            .store
            .changes
            .values()
            .filter(|c| c.checked.as_ref().is_some_and(|(_, base)| *base == main))
            .count()
    };
    assert_eq!(checked(&rig.plugin), 3);
    // The base moves: every change is checked against it again.
    git(&project, &["checkout", "-q", "main"]);
    commit(&project, "other.rs", "x\n", "Elsewhere");
    git(&project, &["checkout", "-q", "retry"]);
    // Past its time, a pass yields after one change; the repo waits for the next turn.
    rig.plugin.pass = Duration::ZERO;
    rig.plugin.refresh_repo(&common).unwrap();
    assert_eq!(checked(&rig.plugin), 1);
    assert!(rig.plugin.unfinished.contains_key(&common));
    // What it checked is saved though nothing else changed: a restart goes on from there.
    let saved = Store::load(&rig.plugin.store_path()).unwrap();
    let main = rig
        .plugin
        .mirror(&common)
        .unwrap()
        .resolve("refs/heads/main")
        .unwrap();
    assert_eq!(
        saved
            .changes
            .values()
            .filter(|c| c.checked.as_ref().is_some_and(|(_, base)| *base == main))
            .count(),
        1
    );
    // The next turns go on from where it stopped, one change each, to the end.
    rig.plugin.resume_repo(&common).unwrap();
    assert_eq!(checked(&rig.plugin), 2);
    rig.plugin.resume_repo(&common).unwrap();
    assert_eq!(checked(&rig.plugin), 3);
    assert!(rig.plugin.unfinished.is_empty());
}

#[test]
fn maintenance_runs_only_when_fetch_moves_refs_and_pack_threshold_is_passed() {
    let mut rig = rig(tempfile::tempdir().unwrap());
    let (project, _) = project(&rig.root);
    let common = project.join(".git");
    let process = AgentProcess(
        Command::new("sleep")
            .arg("60")
            .current_dir(&project)
            .spawn()
            .unwrap(),
    );
    rig.set_agent(agent(process.0.id(), "idle"));
    rig.plugin.read_context().unwrap();
    rig.plugin
        .command("open", &json!({"title": "One"}), &caller(&project))
        .unwrap();

    // Create enough separate pack files to exceed MAINTAIN_PACKS without
    // changing any refs yet.
    for i in 0..git::MAINTAIN_PACKS {
        let mut child = Command::new("git")
            .current_dir(rig.plugin.mirror(&common).unwrap().dir.clone())
            .args(["pack-objects", "--quiet", "objects/pack/pack"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let (_, sha) = git::run(
            Some(&rig.plugin.mirror(&common).unwrap().dir),
            &["hash-object", "-w", "--stdin"],
            Some(format!("pack-item-{i}\n").as_bytes()),
        )
        .unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(&sha).unwrap();
        assert!(child.wait().unwrap().success());
    }
    let before_packs = rig
        .plugin
        .mirror(&common)
        .unwrap()
        .count_objects()
        .unwrap()
        .packs;
    assert!(before_packs >= git::MAINTAIN_PACKS);

    // Fetch sees no moved refs: maintain() must not run even though packs >= threshold.
    rig.plugin.refresh_repo(&common).unwrap();
    assert!(
        rig.plugin.mirror(&common).unwrap().maintaining.is_none(),
        "no ref updates => no maintenance"
    );

    // Move a branch in the source repo: fetch updates refs => maintain() runs
    // and repacks the packs down.
    git(&project, &["checkout", "-q", "retry"]);
    commit(&project, "next.rs", "y\n", "Next");
    rig.plugin.refresh_repo(&common).unwrap();
    let thread = rig
        .plugin
        .mirror(&common)
        .unwrap()
        .maintaining
        .take()
        .expect("ref update + packs >= threshold triggers maintenance");
    thread.join().unwrap();
    let after_packs = rig
        .plugin
        .mirror(&common)
        .unwrap()
        .count_objects()
        .unwrap()
        .packs;
    assert!(
        after_packs < before_packs,
        "repack reduced packs from {before_packs} to {after_packs}"
    );
}

#[test]
fn a_chats_git_is_its_open_change_else_its_newest() {
    let change = |owner, state, active_ms, added, pr| ChatChange {
        owner,
        state,
        active_ms,
        added,
        removed: 1,
        pr,
    };
    let got = chats_git(&[
        change("a", State::Merged, 9, 5, Some((7, "merged"))),
        change("a", State::Open, 3, 40, Some((8, "open"))),
        change("b", State::Merged, 1, 2, Some((3, "merged"))),
        change("b", State::Merged, 4, 6, None),
        change("c", State::Open, 1, 0, None),
    ]);
    assert_eq!(
        got,
        json!({"chats": [
            {"owner": "a", "added": 40, "removed": 1, "state": "open", "pr": {"number": 8, "state": "open"}},
            {"owner": "b", "added": 6, "removed": 1, "state": "merged"},
            {"owner": "c", "added": 0, "removed": 1, "state": "open"}]})
    );
}

/// A repo whose branch `work` is 100+ commits past `main`: steps, a binary file, a
/// multi-file commit, a rename, an empty commit, a path with a newline and a merge.
fn counted_range(temp: &Path) -> (PathBuf, git::Mirror, String, String) {
    let repo = temp.join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "core.quotePath", "false"]);
    commit(&repo, "a.rs", "base\n", "Base");
    git(&repo, &["checkout", "-q", "-b", "side"]);
    commit(&repo, "side.rs", "one\ntwo\n", "Side");
    git(&repo, &["checkout", "-q", "main"]);
    git(&repo, &["checkout", "-q", "-b", "work"]);
    for i in 0..100 {
        commit(
            &repo,
            "a.rs",
            &format!("base\n{i}\nmore\n"),
            &format!("Step {i}"),
        );
    }
    std::fs::write(repo.join("blob.bin"), [0u8, 159, 146, 150, 0, 1, 2]).unwrap();
    git(&repo, &["add", "blob.bin"]);
    git(&repo, &["commit", "-q", "-m", "Binary"]);
    std::fs::write(repo.join("b.rs"), "b1\nb2\nb3\n").unwrap();
    std::fs::write(repo.join("c.rs"), "c1\n").unwrap();
    std::fs::write(repo.join("a.rs"), "changed\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Three files"]);
    git(&repo, &["mv", "b.rs", "renamed.rs"]);
    git(&repo, &["commit", "-q", "-m", "Rename"]);
    commit(&repo, "odd\nname.rs", "x\ny\n", "Newline in a path");
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "Nothing"]);
    git(&repo, &["merge", "-q", "--no-ff", "-m", "Merge", "side"]);
    let common = repo.join(".git");
    let mut mirror = git::Mirror::open(&temp.join("mirrors"), &common).unwrap();
    mirror.fetch(&common).unwrap();
    let base = git(&repo, &["rev-parse", "main"]);
    let tip = git(&repo, &["rev-parse", "work"]);
    (repo, mirror, base, tip)
}

/// What `git log --numstat` reports for the range, by commit: the counts to match.
fn logged_counts(repo: &Path, range: &str) -> std::collections::HashMap<String, (u32, u32)> {
    let out = git(
        repo,
        &[
            "log",
            "--format=%x01%H",
            "--numstat",
            "--no-renames",
            "-z",
            range,
        ],
    );
    let mut counts = std::collections::HashMap::new();
    for chunk in out.split('\u{1}').filter(|c| !c.is_empty()) {
        let mut records = chunk.split('\0');
        let sha = records.next().unwrap().trim().to_owned();
        let total = records.filter(|r| r.contains('\t')).fold((0, 0), |t, r| {
            let mut parts = r.split('\t');
            let mut n = || {
                parts
                    .next()
                    .and_then(|n| n.trim().parse::<u32>().ok())
                    .unwrap_or(0)
            };
            (t.0 + n(), t.1 + n())
        });
        counts.insert(sha, total);
    }
    counts
}

#[test]
fn a_range_s_commit_counts_match_git_log_and_a_second_load_reads_only_new_commits() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, mut mirror, base, tip) = counted_range(temp.path());
    let range = format!("{base}..{tip}");
    let oracle = logged_counts(&repo, &range);
    let mut cache = cache::Cache::default();
    let first = cache.commits(&mirror, &base, &tip).unwrap();
    assert!(first.len() > 100, "four jobs run past 100 commits");
    assert_eq!(cache.numstat_reads, 0, "a range's list reads no counts");
    let counts = cache.line_counts(&mirror, &first).unwrap();
    assert_eq!(cache.numstat_reads, first.len());
    for (commit, counted) in first.iter().zip(&counts) {
        let expected = oracle.get(&commit.sha).copied().unwrap_or((0, 0));
        assert_eq!(*counted, expected, "{}", commit.subject);
    }
    let by = |subject: &str| counts[first.iter().position(|c| c.subject == subject).unwrap()];
    assert_eq!(by("Three files"), (5, 3));
    assert_eq!(by("Rename"), (3, 3), "a rename is a delete and an add");
    assert_eq!(by("Binary"), (0, 0));
    assert_eq!(by("Newline in a path"), (2, 0));
    assert_eq!(by("Nothing"), (0, 0));

    // A new commit moves the tip: only it is read.
    git(&repo, &["checkout", "-q", "work"]);
    commit(&repo, "a.rs", "new\n", "Newest");
    mirror.fetch(&repo.join(".git")).unwrap();
    let tip = git(&repo, &["rev-parse", "work"]);
    let second = cache.commits(&mirror, &base, &tip).unwrap();
    let recounted = cache.line_counts(&mirror, &second).unwrap();
    assert_eq!(cache.numstat_reads, first.len() + 1);
    assert_eq!(second[1..], first[..]);
    assert_eq!(recounted[1..], counts[..]);
}

#[test]
fn the_commit_counts_cache_keeps_its_bound_and_the_hits_of_a_range_bigger_than_it() {
    let temp = tempfile::tempdir().unwrap();
    let (repo, mirror, base, tip) = counted_range(temp.path());
    let range = format!("{base}..{tip}");
    let oracle = logged_counts(&repo, &range);
    let mut cache = cache::Cache::default();
    cache.numstat_cap = 40;
    let all = cache.commits(&mirror, &base, &tip).unwrap();
    assert!(all.len() > 100);
    let counts = cache.line_counts(&mirror, &all).unwrap();
    for (commit, counted) in all.iter().zip(&counts) {
        assert_eq!(*counted, oracle.get(&commit.sha).copied().unwrap_or((0, 0)));
    }
    assert_eq!(cache.numstat_len(), 40, "never past its bound");
    // The 40 kept are hits when counted again; the rest are read again.
    let before = cache.numstat_reads;
    assert_eq!(cache.line_counts(&mirror, &all).unwrap(), counts);
    assert_eq!(cache.numstat_reads - before, all.len() - 40);
    assert_eq!(cache.numstat_len(), 40);
}

/// Agents at work change by the second, the history when one starts, ends or is named.
#[test]
fn the_history_is_read_again_only_after_its_own_event() {
    let mut rig = rig(tempfile::tempdir().unwrap());
    let ended = |title: &str| vec![json!({"conversation_key": KEY, "id": title, "title": title})];
    for title in ["Before", "After"] {
        rig.worker.lock().unwrap().history = ended(title);
        rig.plugin.history_stale = true;
        for _ in 0..3 {
            rig.plugin.read_context().unwrap();
            assert_eq!(rig.plugin.context.people[KEY].title, title);
            assert_eq!(rig.plugin.archived[KEY], title);
        }
    }
    assert_eq!(rig.worker.lock().unwrap().histories_read, 2);
}
