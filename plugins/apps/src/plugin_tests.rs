//! The plugin in process against a stand-in worker, over a copy of the
//! repository's marketplace and sources served by a stand-in fetch: what
//! `vendetta apps` gets, the pages the plugin publishes, and their actions.
use super::*;
use crate::store::tests::Fake;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    sync::{Arc, Mutex},
    thread,
};

#[derive(Default)]
struct Worker {
    agents: Vec<Value>,
    pages: BTreeMap<String, Value>,
    contributions: Option<Value>,
}

/// A worker stand-in on one end of a socket pair.
fn serve(stream: UnixStream, worker: Arc<Mutex<Worker>>) {
    thread::spawn(move || {
        let mut writer = stream.try_clone().unwrap();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            let frame: Value = serde_json::from_str(&line).unwrap();
            let params = &frame["params"];
            let mut state = worker.lock().unwrap();
            let reply: Result<Value, String> = match frame["method"].as_str().unwrap_or_default() {
                "hello" => {
                    Ok(json!({"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": "/x"}))
                }
                "list_agents" => Ok(json!({"agents": state.agents})),
                "list_history" => Ok(json!({"entries": []})),
                "app_address" => Err("No app plugin".into()),
                "ui_set_page" => {
                    let page = params["page"].as_str().unwrap().to_owned();
                    state.pages.insert(page, params.clone());
                    Ok(json!({}))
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

const KEY: &str = "vendetta:conversation:v1/6:omp/36:00000001-aaaa-bbbb-cccc-dddddddddddd";

struct Rig {
    plugin: Plugin,
    worker: Arc<Mutex<Worker>>,
    fake: Fake,
    root: PathBuf,
    _temp: tempfile::TempDir,
}

fn marketplace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../marketplace")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The plugin with the shipped marketplace as its official source and an
/// agent listed in its chat.
fn rig() -> Rig {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_owned();
    copy_dir(&marketplace(), &root.join("market/vendetta"));
    let paths = Paths {
        state: root.join("state"),
        market: root.join("market"),
        local: root.join("market/local"),
        pages: root.join("pages"),
    };
    std::fs::create_dir_all(&paths.pages).unwrap();
    let fake = Fake::default();
    let store = Store::open(paths, Vec::new(), Box::new(fake.clone())).unwrap();
    let instances = Instances::load(&store.paths.state.join("instances.json")).unwrap();
    let previews = Previews::load(&store).unwrap();
    let worker = Arc::new(Mutex::new(Worker {
        agents: vec![json!({"conversation_key": KEY, "title": "Coach", "project": "apps-project"})],
        ..Worker::default()
    }));
    let (ours, theirs) = UnixStream::pair().unwrap();
    serve(theirs, worker.clone());
    let client = Client::over(ours, PLUGIN).unwrap();
    let mut plugin = Plugin::new(client, store, instances, previews);
    plugin.read_who().unwrap();
    Rig {
        plugin,
        worker,
        fake,
        root,
        _temp: temp,
    }
}

fn agent() -> Caller {
    Caller {
        conversation_key: Some(KEY.into()),
        ..Caller::default()
    }
}

fn owner() -> Caller {
    Caller {
        owner: true,
        ..Caller::default()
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

    /// The Apps page as published now.
    fn apps(&mut self) -> Value {
        self.plugin.store.read_all();
        self.plugin.publish().unwrap();
        self.page(pages::APPS)
    }

    /// A page built on request.
    fn open(&mut self, id: &str) -> Value {
        self.plugin.store.read_all();
        self.plugin.publish_wanted(id).unwrap();
        self.page(id)
    }

    /// `vendetta apps state PAGE --set` as the CLI sends it: in pieces.
    fn set_state(&mut self, page: &str, value: &Value, caller: &Caller) -> Result<Value> {
        use base64::Engine;
        let compact = serde_json::to_vec(value).unwrap();
        let pieces: Vec<&[u8]> = compact.chunks(cli::PIECE).collect();
        let mut answer = Value::Null;
        for (index, piece) in pieces.iter().enumerate() {
            answer = self.plugin.command(
                "state",
                &json!({"page": page, "set": {"upload": "u1", "index": index, "count": pieces.len(),
                    "data": base64::engine::general_purpose::STANDARD.encode(piece)}}),
                caller,
            )?;
        }
        Ok(answer)
    }

    /// The owner's press of a node's `on`, or its `item`th action's, as the
    /// worker hands it over with the ask's `fields`.
    fn press(
        &mut self,
        page: &str,
        node: &str,
        item: Option<usize>,
        fields: Option<Value>,
        caller: &Caller,
    ) -> Result<Value> {
        let built = self.page(page);
        let found = &built["nodes"][node];
        let on = match item {
            Some(i) => &found["actions"][i]["on"],
            None => &found["on"],
        };
        let action = on["action"]
            .as_str()
            .unwrap_or_else(|| panic!("no action on {node}: {found}"));
        let taken = json!({"node": node, "page": page, "args": on["args"],
            "context": {"fields": fields.unwrap_or(Value::Null)}});
        self.plugin.action(action, &taken, caller)
    }
}

fn error(result: Result<Value>) -> String {
    format!("{:#}", result.unwrap_err())
}

/// Every script of each page parses, in one `node` when it is installed.
fn scripts_parse(root: &Path, pages: &[(String, String)]) {
    if Command::new("node").arg("--version").output().is_err() {
        return;
    }
    let dir = root.join("scripts");
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = Vec::new();
    for (id, html) in pages {
        for (i, script) in html.split("<script").skip(1).enumerate() {
            let body = script.split_once('>').unwrap().1;
            let body = body.split("</script>").next().unwrap();
            if body.trim().is_empty() {
                continue;
            }
            let file = dir.join(format!("{id}-{i}.js"));
            std::fs::write(&file, body).unwrap();
            files.push(file);
        }
    }
    let out = Command::new("node")
        .arg("-e")
        .arg("const vm = require('vm'), fs = require('fs'); for (const f of process.argv.slice(1)) { try { new vm.Script(fs.readFileSync(f, 'utf8'), {filename: f}); } catch (e) { console.error(f + ': ' + e.message); process.exitCode = 1; } }")
        .args(&files)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

use std::process::Command;

#[test]
fn an_agent_uses_writes_and_closes_apps_and_the_apps_pages_show_them() {
    let mut rig = rig();
    let me = agent();
    let pages_dir = rig.plugin.store.paths.pages.clone();

    // The agent lists and uses the gym log.
    let listed = rig
        .plugin
        .command("list", &json!({"query": "gym"}), &me)
        .unwrap();
    assert!(
        listed["apps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["app"] == "vendetta/gym-log")
    );
    let used = rig
        .plugin
        .command("use", &json!({"app": "vendetta/gym-log"}), &me)
        .unwrap();
    let page = used["page"].as_str().unwrap().to_owned();
    let page_file = PathBuf::from(used["file"].as_str().unwrap());
    let state_file = PathBuf::from(used["state_file"].as_str().unwrap());
    assert!(
        used["started"] == true
            && page.starts_with("gym-log-")
            && page.len() == "gym-log-".len() + 6,
        "{used}"
    );
    assert_eq!(page_file.parent(), Some(pages_dir.as_path()));
    let html = std::fs::read_to_string(&page_file).unwrap();
    assert!(!html.contains("<script src=") && state_file.exists());
    assert_eq!(
        used["notes"].as_str().unwrap(),
        std::fs::read_to_string(marketplace().join("gym-log/AGENT.md")).unwrap()
    );
    assert_eq!(
        vendetta_protocol::page_problems(html.as_bytes()),
        Vec::<String>::new()
    );
    let words = cli::words("use", &used);
    assert!(
        words.contains("Notes from the app vendetta/gym-log (written by its author, not the owner"),
        "{words}"
    );
    std::fs::write(&state_file, r#"{"version": 1, "log": ["kept"]}"#).unwrap();
    let again = rig
        .plugin
        .command("use", &json!({"app": "vendetta/gym-log"}), &me)
        .unwrap();
    assert!(
        again["page"] == page.as_str() && again["started"] == false,
        "{again}"
    );
    assert!(
        std::fs::read_to_string(&state_file)
            .unwrap()
            .contains("kept")
    );

    // Every shipped app, once: its page passes page check, its scripts parse, its state starts as shipped.
    let index: Value =
        serde_json::from_slice(&std::fs::read(marketplace().join("index.json")).unwrap()).unwrap();
    let shipped = index["apps"].as_array().unwrap();
    let all: Vec<Value> = rig.plugin.command("list", &json!({}), &me).unwrap()["apps"]
        .as_array()
        .unwrap()
        .clone();
    let mut scripts = Vec::new();
    for app in shipped {
        let id = app["id"].as_str().unwrap();
        assert!(
            all.iter().any(|a| a["app"] == format!("vendetta/{id}")),
            "{id} not listed"
        );
        if id == "gym-log" {
            continue;
        }
        let one = rig
            .plugin
            .command("use", &json!({"app": format!("vendetta/{id}")}), &me)
            .unwrap();
        let html = std::fs::read_to_string(one["file"].as_str().unwrap()).unwrap();
        assert_eq!(
            vendetta_protocol::page_problems(html.as_bytes()),
            Vec::<String>::new(),
            "{id}"
        );
        let state =
            std::fs::read(marketplace().join(id).join(app["state"].as_str().unwrap())).unwrap();
        assert_eq!(
            std::fs::read(one["state_file"].as_str().unwrap()).unwrap(),
            state,
            "{id}"
        );
        assert!(one["notes"].as_str().is_some_and(|n| !n.is_empty()), "{id}");
        scripts.push((id.to_owned(), html));
        rig.plugin
            .command("close", &json!({"page": one["page"]}), &me)
            .unwrap();
    }
    scripts_parse(&rig.root, &scripts);

    // A page the agent wrote becomes one of the owner's own apps.
    let starter = include_str!("starter/index.html")
        .replace("<script src=\"app.js\"></script>", "")
        .replace("<title>Tracker</title>", "<title>Meal plan</title>");
    let written = pages_dir.join("2026-11-25-meal-plan.html");
    std::fs::write(&written, starter).unwrap();
    std::fs::write(
        pages_dir.join("2026-11-25-meal-plan.state.json"),
        r#"{"version": 1}"#,
    )
    .unwrap();
    let project = rig.root.join("apps-project");
    let dir = project.join(scaffold::id_from("2026-11-25-meal-plan"));
    scaffold::from_page(&written, &dir).unwrap();
    assert!(dir.join("AGENT.md").exists());
    let stub = scaffold::check(&dir).unwrap();
    assert!(
        stub.problems.iter().any(|p| p.contains("still the stub")),
        "{:?}",
        stub.problems
    );
    std::fs::write(
        dir.join("AGENT.md"),
        "# Meal plan\n\nPlans the week's meals.\n",
    )
    .unwrap();
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(dir.join("app.json")).unwrap()).unwrap();
    manifest["summary"] = json!("Plan the week's meals.");
    std::fs::write(dir.join("app.json"), manifest.to_string()).unwrap();
    assert_eq!(
        scaffold::check(&dir).unwrap().problems,
        Vec::<String>::new()
    );
    let added = rig
        .plugin
        .command("add", &json!({"dir": dir}), &me)
        .unwrap();
    assert_eq!(added["app"], "local/meal-plan");
    let twice = error(rig.plugin.command("add", &json!({"dir": dir}), &me));
    assert!(twice.contains("is version 0.1.0 already"), "{twice}");

    // The Apps page lists the instance and Yours first; app pages build on request.
    let apps = rig.apps();
    let nodes = &apps["nodes"];
    let row = &nodes[format!("u:{page}")];
    assert_eq!(
        row["on"],
        json!({"navigate": {"page_view": {"page": page}}})
    );
    assert_eq!(row["chat_key"], KEY);
    let open_chat = row["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["label"] == "Open chat")
        .unwrap();
    assert_eq!(open_chat["on"], json!({"navigate": {"chat": {}}}));
    assert_eq!(
        nodes["grid:local"]["children"],
        json!(["a:local/meal-plan"])
    );
    assert!(
        nodes["grid:vendetta"]["children"]
            .as_array()
            .unwrap()
            .contains(&json!("a:vendetta/gym-log"))
    );
    assert_eq!(nodes["marketplace"]["children"][0], "title:local");
    assert_eq!(nodes["marketplace"]["children"][1], "grid:local");
    let gym = rig.open("app-vendetta_gym-log");
    let draft = gym["nodes"]["send"]["on"]["navigate"]["forward"]["draft"]
        .as_str()
        .unwrap();
    assert!(
        draft.starts_with("Use the Vendetta app vendetta/gym-log (\"Gym log\")"),
        "{draft}"
    );
    let mine = rig.open("app-local_meal-plan");
    assert_eq!(mine["nodes"]["added"]["chat_key"], KEY);

    // The service answers as the command does; an agent cannot add a source.
    let service = Caller::of_service(&json!({"kind": "owner"}), &json!({}));
    let served = rig
        .plugin
        .command("list", &json!({"query": "meal"}), &service)
        .unwrap();
    let names: Vec<&str> = served["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["app"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["local/meal-plan", "vendetta/meal-log"]);
    let refused = error(rig.plugin.command(
        "source_add",
        &json!({"name": "ana", "url": "https://ana.example/apps/index.json"}),
        &me,
    ));
    assert!(refused.contains("Only the owner"), "{refused}");

    // The agent reads and writes the state, keeping the page's keys, in pieces past 64 KiB.
    let read = rig
        .plugin
        .command("state", &json!({"page": page}), &me)
        .unwrap();
    let on_disk: Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(read["state"], on_disk);
    assert_eq!(read["page_keys"], json!(["log", "glance"]));
    std::fs::write(
        &state_file,
        json!({"version": 1, "plan": "old", "log": ["the owner logged this"]}).to_string(),
    )
    .unwrap();
    let wrote = rig
        .set_state(&page, &json!({"version": 1, "plan": "new", "log": []}), &me)
        .unwrap();
    assert_eq!(wrote["kept"], json!(["log"]));
    let on_disk: Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(
        on_disk,
        json!({"version": 1, "plan": "new", "log": ["the owner logged this"]})
    );
    let big = rig
        .set_state(
            &page,
            &json!({"version": 1, "plan": "x".repeat(150_000)}),
            &me,
        )
        .unwrap();
    assert_eq!(big["set"], true);
    let on_disk: Value = serde_json::from_slice(&std::fs::read(&state_file).unwrap()).unwrap();
    assert_eq!(on_disk["plan"].as_str().unwrap().len(), 150_000);
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&state_file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let refused = error(
        rig.plugin
            .command("state", &json!({"page": "no-such-page"}), &me),
    );
    assert!(refused.contains("No app in use"), "{refused}");

    // Closing ends the instance and keeps its page and state.
    let closed = rig
        .plugin
        .command("close", &json!({"page": page}), &me)
        .unwrap();
    assert_eq!(closed["closed"], true);
    assert_eq!(
        rig.plugin.command("active", &json!({}), &me).unwrap()["instances"],
        json!([])
    );
    assert!(page_file.exists() && state_file.exists());
}

const BASE: &str = "https://ana.example/apps/";

/// Serves every file under `dir` at [`BASE`], as it is now.
fn serve_files(fake: &Fake, dir: &Path, under: &Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            serve_files(fake, &path, under);
        } else {
            let relative = path
                .strip_prefix(under)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            fake.0
                .borrow_mut()
                .insert(format!("{BASE}{relative}"), std::fs::read(&path).unwrap());
        }
    }
}

/// The publisher writes the index and serves the folder.
fn publish(fake: &Fake, served: &Path) {
    let index = manifest::index_of(served, Some("Ana")).unwrap();
    std::fs::write(
        served.join("index.json"),
        manifest::to_text(&index).unwrap(),
    )
    .unwrap();
    serve_files(fake, served, served);
}

impl Rig {
    fn tile(&mut self, full: &str) -> Value {
        self.apps()["nodes"][format!("a:{full}")].clone()
    }

    fn sources(&mut self) -> BTreeMap<String, Value> {
        let listed = self
            .plugin
            .command("source_list", &json!({}), &owner())
            .unwrap();
        listed["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s["name"].as_str().unwrap().to_owned(), s.clone()))
            .collect()
    }

    /// The owner's Refresh on the source's row of Apps: its first action.
    fn refresh(&mut self, name: &str) {
        self.apps();
        self.press(pages::APPS, &format!("s:{name}"), Some(0), None, &owner())
            .unwrap();
    }

    fn use_app(&mut self, full: &str) -> Result<Value> {
        self.plugin.command("use", &json!({"app": full}), &agent())
    }
}

fn file_of(used: &Value) -> String {
    std::fs::read_to_string(used["file"].as_str().unwrap()).unwrap()
}

#[test]
fn an_added_source_s_apps_run_and_wait_for_the_owner_s_review() {
    let mut rig = rig();
    let me = agent();
    let fake = rig.fake.clone();
    // The source: two apps, its index written as a publisher would.
    let served = rig.root.join("served");
    scaffold::new(&served.join("tracker")).unwrap();
    scaffold::new(&served.join("notes")).unwrap();
    let script = served.join("tracker/app.js");
    let first = std::fs::read_to_string(&script).unwrap();
    let version = |words: &str| std::fs::write(&script, format!("{first}\n// {words}\n")).unwrap();
    publish(&fake, &served);
    let url = format!("{BASE}index.json");

    // The owner adds it through Add source, its review switch off; its apps run at once.
    rig.apps();
    let added = rig
        .press(
            pages::APPS,
            "add-source",
            None,
            Some(json!({"name": "ana", "url": url, "review": "false"})),
            &owner(),
        )
        .unwrap();
    assert!(added.to_string().contains("Added"), "{added}");
    let ana = &rig.sources()["ana"];
    assert!(
        ana["url"] == url.as_str()
            && ana["error"].is_null()
            && ana["apps"] == 2
            && ana["review"] == false,
        "{ana}"
    );
    assert!(
        rig.tile("ana/tracker").get("media").is_some(),
        "the tracker's tile shows its preview"
    );
    assert!(
        !rig.tile("ana/notes")
            .to_string()
            .contains("Waiting for you")
    );
    let listed = rig
        .plugin
        .command("list", &json!({}), &me)
        .unwrap()
        .to_string();
    assert!(listed.contains("ana/tracker") && listed.contains("ana/notes"));
    let used = rig.use_app("ana/tracker").unwrap();
    let html = file_of(&used);
    assert!(
        html.contains(&first.trim()[..40]),
        "the served script is not in the page"
    );
    assert_eq!(
        vendetta_protocol::page_problems(html.as_bytes()),
        Vec::<String>::new()
    );

    // An agent can neither add a source nor change its review, by command or page.
    let refused = error(rig.plugin.command(
        "source_add",
        &json!({"name": "evil", "url": url}),
        &me,
    ));
    assert!(
        refused.contains("Only the owner adds a source"),
        "{refused}"
    );
    let refused = error(rig.plugin.command(
        "source_review",
        &json!({"name": "ana", "review": true}),
        &me,
    ));
    assert!(
        refused.contains("Only the owner changes a source's review"),
        "{refused}"
    );
    rig.apps();
    let refused = error(rig.press(pages::APPS, "s:ana", Some(1), None, &me));
    assert!(refused.contains("Only the owner changes"), "{refused}");
    assert_eq!(rig.sources()["ana"]["review"], false);

    // The publisher changes the script: the next use takes it, files cached by hash.
    version("second version");
    publish(&fake, &served);
    rig.refresh("ana");
    let again = rig.use_app("ana/tracker").unwrap();
    assert!(
        again["updated"] == true && again["update_waits"] == false,
        "{again}"
    );
    assert!(file_of(&again).contains("second version"));
    let asked = fake.1.borrow().len();
    rig.use_app("ana/tracker").unwrap();
    assert_eq!(
        fake.1.borrow().len(),
        asked,
        "use fetched cached files again"
    );
    // Served unlike its hash, at its listed size: refused, the page kept.
    version("third version");
    publish(&fake, &served);
    version("THIRD VERSION");
    serve_files(&fake, &served.join("tracker"), &served);
    rig.refresh("ana");
    let tampered = error(rig.use_app("ana/tracker"));
    assert!(tampered.contains("hash differs"), "{tampered}");
    assert!(file_of(&again).contains("second version"));
    version("third version");
    serve_files(&fake, &served.join("tracker"), &served);
    let third = rig.use_app("ana/tracker").unwrap();
    assert!(file_of(&third).contains("third version"));

    // Review on: the app in use stays allowed at its version; the other waits.
    rig.apps();
    let on = rig
        .press(pages::APPS, "s:ana", Some(1), None, &owner())
        .unwrap();
    assert!(on.to_string().contains("waits for your Allow"), "{on}");
    assert_eq!(rig.sources()["ana"]["review"], true);
    let kept = rig.use_app("ana/tracker").unwrap();
    assert!(
        kept["update_waits"] == false && file_of(&kept).contains("third version"),
        "{kept}"
    );
    let refused = error(rig.use_app("ana/notes"));
    assert!(
        refused.contains("Ask the owner to open Apps, find ana/notes")
            && refused.contains("press Allow"),
        "{refused}"
    );
    assert!(
        !rig.plugin
            .command("list", &json!({}), &me)
            .unwrap()
            .to_string()
            .contains("ana/notes")
    );
    let notes = rig.tile("ana/notes");
    assert!(
        notes.to_string().contains("Waiting for you") && notes.get("media").is_none(),
        "{notes}"
    );
    let page = rig.open("app-ana_notes");
    assert_eq!(page["nodes"]["allow"]["label"], "Allow");
    let refused = error(rig.press("app-ana_notes", "allow", None, None, &me));
    assert!(refused.contains("Only the owner allows"), "{refused}");
    let allowed = rig
        .press("app-ana_notes", "allow", None, None, &owner())
        .unwrap();
    assert!(allowed.to_string().contains("Allowed"), "{allowed}");
    rig.use_app("ana/notes").unwrap();

    // A changed file waits as Review update; one served unlike its hash is refused; Allow takes it.
    version("fourth version");
    publish(&fake, &served);
    rig.refresh("ana");
    let again = rig.use_app("ana/tracker").unwrap();
    assert!(
        again["update_waits"] == true && !file_of(&again).contains("fourth version"),
        "{again}"
    );
    let review = rig.open("app-ana_tracker");
    assert_eq!(review["nodes"]["allow"]["label"], "Review update");
    version("FOURTH VERSION");
    serve_files(&fake, &served.join("tracker"), &served);
    let tampered = error(rig.press("app-ana_tracker", "allow", None, None, &owner()));
    assert!(tampered.contains("hash differs"), "{tampered}");
    assert!(!file_of(&rig.use_app("ana/tracker").unwrap()).contains("fourth version"));
    version("fourth version");
    serve_files(&fake, &served.join("tracker"), &served);
    let allowed = rig
        .press("app-ana_tracker", "allow", None, None, &owner())
        .unwrap();
    assert!(allowed.to_string().contains("Allowed"), "{allowed}");
    let updated = rig.use_app("ana/tracker").unwrap();
    assert!(
        updated["updated"] == true && file_of(&updated).contains("fourth version"),
        "{updated}"
    );

    // The manifest alone changes: review again, while use keeps the allowed version.
    let manifest_file = served.join("tracker/app.json");
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(&manifest_file).unwrap()).unwrap();
    manifest["version"] = json!("0.2.0");
    std::fs::write(&manifest_file, manifest.to_string()).unwrap();
    publish(&fake, &served);
    rig.refresh("ana");
    let kept = rig.use_app("ana/tracker").unwrap();
    assert!(
        kept["update_waits"] == true && kept["version"] == "0.1.0",
        "{kept}"
    );
    assert_eq!(
        rig.open("app-ana_tracker")["nodes"]["allow"]["label"],
        "Review update"
    );

    // Review off: everything current runs at once.
    let off = rig
        .plugin
        .command(
            "source_review",
            &json!({"name": "ana", "review": false}),
            &owner(),
        )
        .unwrap();
    assert_eq!(off["review"], false);
    let current = rig.use_app("ana/tracker").unwrap();
    assert!(
        current["version"] == "0.2.0" && current["update_waits"] == false,
        "{current}"
    );
    assert!(
        !rig.tile("ana/notes")
            .to_string()
            .contains("Waiting for you")
    );

    // A source added with the ask's review switch on reviews each app.
    rig.apps();
    let added = rig
        .press(
            pages::APPS,
            "add-source",
            None,
            Some(json!({"name": "bo", "url": url, "review": "true"})),
            &owner(),
        )
        .unwrap();
    assert!(added.to_string().contains("Added"), "{added}");
    assert_eq!(rig.sources()["bo"]["review"], true);
    assert!(error(rig.use_app("bo/tracker")).contains("press Allow"));
    assert!(
        rig.tile("bo/tracker")
            .to_string()
            .contains("Waiting for you")
    );
    let listing = rig
        .plugin
        .command("source_list", &json!({}), &owner())
        .unwrap();
    assert!(cli::words("source_list", &listing).contains("reviews each app"));
    rig.plugin
        .command("source_remove", &json!({"name": "bo"}), &owner())
        .unwrap();

    // Removing the source drops it.
    let removed = rig
        .plugin
        .command("source_remove", &json!({"name": "ana"}), &owner())
        .unwrap();
    assert_eq!(removed["removed"], true);
    let gone = error(rig.use_app("ana/tracker"));
    assert!(gone.contains("No source ana"), "{gone}");
    assert!(!rig.sources().contains_key("ana"));
}

/// What a paired device is sent of the apps plugin, before the app plugin
/// forwards it: the nav entry, the Apps page with each official app's
/// preview, an instance's row, and Add source's typed fields.
#[test]
fn the_apps_page_shows_every_official_app_its_previews_and_what_is_in_use() {
    let mut rig = rig();
    let apps = rig.apps();
    let contributions = rig.worker.lock().unwrap().contributions.clone().unwrap();
    let entry = &contributions["contributions"][0];
    assert!(
        entry["slot"] == "nav"
            && entry["label"] == "Apps"
            && entry["on"] == json!({"page": "apps"}),
        "{entry}"
    );
    let nodes = &apps["nodes"];
    let index: Value =
        serde_json::from_slice(&std::fs::read(marketplace().join("index.json")).unwrap()).unwrap();
    let official: Vec<String> = index["apps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| format!("a:vendetta/{}", a["id"].as_str().unwrap()))
        .collect();
    assert_eq!(nodes["used"]["children"], json!([]));
    assert_eq!(official.len(), 14);
    assert_eq!(nodes["grid:vendetta"]["children"], json!(official));
    // Every official tile names its preview page, never in use, with its starting state.
    for tile in &official {
        assert!(nodes[tile]["media"].is_string(), "{tile} has no preview");
    }
    let media = &nodes[nodes["a:vendetta/gym-log"]["media"].as_str().unwrap()];
    assert!(
        media["kind"] == "page_preview" && media["page"] == "preview-vendetta-gym-log",
        "{media}"
    );
    let pages_dir = rig.plugin.store.paths.pages.clone();
    let preview =
        std::fs::read_to_string(instances::page_file(&pages_dir, "preview-vendetta-gym-log"))
            .unwrap();
    assert!(preview.contains("Gym log</title>"));
    let state: Value = serde_json::from_slice(
        &std::fs::read(instances::state_file(
            &pages_dir,
            "preview-vendetta-gym-log",
        ))
        .unwrap(),
    )
    .unwrap();
    let shipped: Value =
        serde_json::from_slice(&std::fs::read(marketplace().join("gym-log/state.json")).unwrap())
            .unwrap();
    assert_eq!(state, shipped);
    assert_eq!(
        rig.plugin.command("active", &json!({}), &owner()).unwrap()["instances"],
        json!([])
    );

    // The agent's use adds the In use row, opening the page and its chat.
    let used = rig.use_app("vendetta/gym-log").unwrap();
    let page = used["page"].as_str().unwrap();
    let apps = rig.apps();
    let key = format!("u:{page}");
    assert!(
        apps["nodes"]["used"]["children"]
            .as_array()
            .unwrap()
            .contains(&json!(key))
    );
    let row = &apps["nodes"][&key];
    assert!(row["title"] == "Gym log" && row["chat_key"] == KEY, "{row}");
    assert_eq!(
        row["on"],
        json!({"navigate": {"page_view": {"page": page}}})
    );

    // Add source: the typed fields and the review switch, as the ask's context.
    let fake = rig.fake.clone();
    let served = rig.root.join("served");
    scaffold::new(&served.join("tracker")).unwrap();
    publish(&fake, &served);
    let url = format!("{BASE}index.json");
    let added = rig
        .press(
            pages::APPS,
            "add-source",
            None,
            Some(json!({"name": "ana", "url": url, "review": "true"})),
            &owner(),
        )
        .unwrap();
    assert!(added.to_string().contains("Added"));
    let apps = rig.apps();
    assert!(
        apps["nodes"]["a:ana/tracker"]
            .to_string()
            .contains("Waiting for you")
    );
    assert!(
        apps["nodes"]["s:ana"]
            .to_string()
            .contains("Reviews each app")
    );
    let refused = error(rig.press(
        pages::APPS,
        "add-source",
        None,
        Some(json!({"name": "eve", "url": url})),
        &agent(),
    ));
    assert!(
        refused.contains("Only the owner adds a source"),
        "{refused}"
    );
    assert!(!rig.sources().contains_key("eve"));
}
