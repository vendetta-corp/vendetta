//! `vendetta plugin` against the debug binary on owned folders, with no
//! worker: the example plugin (examples/plugins/alert-log, the same script as
//! docs/plugin-authoring.md) installed from a local repository's subfolder,
//! the index searched, Vendetta's own groups refused with the rerun that adds
//! them, removed with what they need, and an installed plugin turned on.

use std::{
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

struct Owned {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    config: PathBuf,
}

impl Owned {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().to_owned();
        for folder in [
            "home",
            "state",
            "config/vendetta",
            "cache",
            "data",
            "runtime",
        ] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let config = root.join("config/vendetta/config.toml");
        std::fs::write(&config, "# the owner's\n[master]\n").unwrap();
        Self {
            _temporary: temporary,
            root,
            config,
        }
    }

    fn run(&self, binary: &Path, arguments: &[&str]) -> Output {
        let mut command = Command::new(binary);
        command.arg("--config").arg(&self.config).args(arguments);
        for (name, folder) in [
            ("HOME", "home"),
            ("XDG_STATE_HOME", "state"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_RUNTIME_DIR", "runtime"),
        ] {
            command.env(name, self.root.join(folder));
        }
        for (name, _) in std::env::vars() {
            if name.starts_with("TMUX") || name.starts_with("VENDETTA") || name.starts_with("GIT_")
            {
                command.env_remove(name);
            }
        }
        command
            .env("VENDETTA_PLUGIN_INDEX", self.root.join("index.json"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn vendetta(&self, arguments: &[&str]) -> Output {
        self.run(Path::new(env!("CARGO_BIN_EXE_vendetta")), arguments)
    }

    fn table(&self) -> Option<toml::Value> {
        let text = std::fs::read_to_string(&self.config).unwrap();
        let config: toml::Table = text.parse().unwrap();
        config.get("plugins")?.get("alert-log").cloned()
    }
}

fn ok(output: Output) -> Output {
    assert!(output.status.success(), "{output:?}");
    output
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn git(folder: &Path, arguments: &[&str]) {
    let ran = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(arguments)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn the_docs_example_is_the_published_one() {
    let docs = std::fs::read_to_string(Path::new(ROOT).join("docs/plugin-authoring.md")).unwrap();
    let script =
        std::fs::read_to_string(Path::new(ROOT).join("examples/plugins/alert-log/alert-log.py"))
            .unwrap();
    assert!(
        docs.contains(&format!("```python\n{script}```")),
        "examples/plugins/alert-log/alert-log.py differs from docs/plugin-authoring.md"
    );
}

#[test]
fn a_plugin_installs_from_a_repository_with_yes_and_turns_on() {
    let owned = Owned::new();
    let repo = owned.root.join("repo");
    copy_folder(
        &Path::new(ROOT).join("examples/plugins/alert-log"),
        &repo.join("plugins/alert-log"),
    );
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let source = format!("{}//plugins/alert-log", repo.display());
    std::fs::write(
        owned.root.join("index.json"),
        serde_json::json!({"plugins": [
            {"name": "alert-log", "description": "Logs alerts", "source": source, "tags": ["alerts"]},
            {"name": "other", "description": "Another", "source": "me/other"},
        ]})
        .to_string(),
    )
    .unwrap();
    let data = owned.root.join("data/vendetta/plugins");

    // Without a terminal or --yes, nothing.
    let refused = owned.vendetta(&["plugin", "install", &source]);
    assert!(!refused.status.success() && stderr(&refused).contains("--yes"));
    assert!(owned.table().is_none() && !data.join("alert-log").exists());

    let installed = ok(owned.vendetta(&["plugin", "install", &source, "--yes"]));
    assert!(
        stderr(&installed).contains("Runs `python3 ./alert-log.py` as you"),
        "{installed:?}"
    );
    let listed: serde_json::Value =
        serde_json::from_slice(&ok(owned.vendetta(&["plugin", "list", "--json"])).stdout).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(listed[0]["name"], "alert-log");
    assert_eq!(listed[0]["enabled"], false);
    let commit = listed[0]["commit"].as_str().unwrap();
    let checkout = data.join("alert-log").join(&commit[..12]);
    let table = owned.table().unwrap();
    assert_eq!(table["enabled"].as_bool(), Some(false));
    assert_eq!(
        table["command"],
        toml::Value::Array(vec![
            "python3".into(),
            checkout
                .join("plugins/alert-log/alert-log.py")
                .display()
                .to_string()
                .into(),
        ])
    );
    assert_eq!(table["path"].as_str(), Some("~/vendetta-alerts.log"));
    assert!(
        std::fs::read_to_string(&owned.config)
            .unwrap()
            .starts_with("# the owner's\n[master]\n")
    );
    let found =
        String::from_utf8(ok(owned.vendetta(&["plugin", "search", "alerts"])).stdout).unwrap();
    assert!(
        found.contains("alert-log (installed)") && !found.contains("other"),
        "{found}"
    );

    // The owner's setting kept, then on.
    ok(owned.vendetta(&["plugin", "enable", "alert-log"]));
    let table = owned.table().unwrap();
    assert_eq!(table["enabled"].as_bool(), Some(true));
    assert_eq!(table["path"].as_str(), Some("~/vendetta-alerts.log"));
}

#[test]
fn vendettas_own_groups_install_with_install_sh_and_remove_with_what_they_need() {
    let owned = Owned::new();
    // No checkout recorded by install.sh: the rerun that adds it.
    let own = owned.vendetta(&["plugin", "install", "discord", "--yes"]);
    assert!(
        !own.status.success() && stderr(&own).contains("bash install.sh --plugins discord"),
        "{own:?}"
    );
    // A group that needs another names both.
    let own = owned.vendetta(&["plugin", "install", "voice-calls", "--yes"]);
    assert!(
        stderr(&own).contains("bash install.sh --plugins app,voice-calls"),
        "{own:?}"
    );

    // A link to the binary beside stand-ins for the plugins'.
    let bin = owned.root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let vendetta = bin.join("vendetta");
    if std::fs::hard_link(env!("CARGO_BIN_EXE_vendetta"), &vendetta).is_err() {
        std::fs::copy(env!("CARGO_BIN_EXE_vendetta"), &vendetta).unwrap();
    }
    for name in [
        "vendetta-dictation",
        "vendetta-shortcuts",
        "vendetta-speech",
        "vendetta-app",
        "vendetta-voice-elevenlabs",
        "vendetta-voice-brain",
    ] {
        std::fs::write(bin.join(name), "").unwrap();
    }
    let web = owned.root.join("data/vendetta/web");
    std::fs::create_dir_all(&web).unwrap();
    let remove = |name: &str| owned.run(&vendetta, &["plugin", "remove", name, "--yes"]);
    // What it needs stays.
    ok(remove("dictation"));
    assert!(!bin.join("vendetta-dictation").exists() && !bin.join("vendetta-shortcuts").exists());
    assert!(bin.join("vendetta-speech").exists());
    // One an installed group needs is refused, naming both.
    let refused = remove("app");
    assert!(
        !refused.status.success() && stderr(&refused).contains("voice-calls needs app"),
        "{refused:?}"
    );
    assert!(bin.join("vendetta-app").exists() && web.exists());
    ok(remove("voice-calls"));
    // Its data folder goes with it.
    ok(remove("app"));
    assert!(!bin.join("vendetta-app").exists() && !web.exists());
    let refused = remove("core");
    assert!(
        !refused.status.success() && stderr(&refused).contains("The core stays"),
        "{refused:?}"
    );
}
