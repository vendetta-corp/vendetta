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
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
        "diff",
        env!("CARGO_MANIFEST_DIR"),
    );
}

/// What the stand-in worker serves and what the plugin sent it.
#[derive(Default)]
struct Worker {
    agents: Vec<Value>,
    /// Pages as last set, by id.
    pages: BTreeMap<String, Value>,
    /// Every `ui_set_page` refused.
    refused: Vec<String>,
    contributions: Option<Value>,
    annotations: Vec<Value>,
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
                "list_history" => Ok(json!({"entries": []})),
                "teams" => Ok(json!({"managers": {}})),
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
    assert_eq!(labels, ["Branch vs main", "Commits", "Uncommitted"]);
    assert_eq!(views["options"][0]["short"], "Branch");
    assert_eq!(views["options"][0]["selected"], true);
    assert_eq!(
        views["options"][1]["on"],
        json!({"page": format!("commits-{id}")})
    );
    assert_eq!(views["options"][1]["count"], 3);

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
