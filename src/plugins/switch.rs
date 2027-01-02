//! `vendetta plugin list`, `enable`, and `disable`: every plugin, Vendetta's own and those
//! installed, with what it is doing; and turning one on once it is here and has the
//! settings it needs.

use super::install::{Record, cli, first_party, record};
use crate::config_keys::{self, Node, listed, nearest};
use crate::worker::{config_check::lacks, config_edit, config_reload};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};
use vendetta_base::settings::shared::{Layers, lookup};
use vendetta_base::worker_state::{Paths, WorkerState};
use vendetta_protocol::rpc::coordinator::{PluginRun, PluginRuns, PluginRunsReply};

/// How long `enable` waits to see the plugin start.
const STARTS: Duration = Duration::from_secs(5);

/// One plugin as `vendetta plugin list` shows it.
pub(crate) struct Row {
    pub(crate) name: String,
    /// What it is for, in a sentence.
    pub(crate) summary: String,
    pub(crate) on: bool,
    pub(crate) installed: bool,
    /// What it is doing, in words: `running`, `off`, `runs on demand`.
    pub(crate) state: String,
    /// Where it runs in a fleet (`once`, `every`, `local`).
    pub(crate) runs: vendetta_plugins::Runs,
    /// The install it came from, for one Vendetta does not ship.
    pub(crate) record: Option<Record>,
    /// Which of its keys can't be read on this computer.
    pub(crate) lacks: Option<String>,
}

/// What the worker that runs on the config at `config_path` says of its plugins; none while
/// none does.
fn worker_states(config_path: &Path) -> Option<WorkerState> {
    if config_path != vendetta_base::config::default_path() {
        return None;
    }
    let paths = Paths::new().ok()?;
    if paths.lock("worker.lock").ok()?.is_some() {
        return None;
    }
    paths.load::<WorkerState>("status.json").ok()?
}

/// The first sentence of plugin `name`'s description.
fn summary(name: &str) -> String {
    let text = node(name).map(Node::description).unwrap_or_default();
    match text.split_once(". ") {
        Some((first, _)) => first.to_owned(),
        None => text.trim_end_matches('.').to_owned(),
    }
}

/// Plugin `name`'s settings, when Vendetta ships it.
fn node(name: &str) -> Option<Node> {
    vendetta_plugins::shipped_manifest(name)?;
    config_keys::node(&["plugins", name])
}

/// A shipped harness's own program, which it needs on `PATH`.
fn missing_program(name: &str, tabled: bool) -> Option<&str> {
    let program = name.strip_prefix("harness-")?;
    (!tabled && vendetta_protocol_rt::programs::on_path(program).is_err()).then_some(program)
}

/// Every plugin: Vendetta's own, those installed, and any other the config names.
pub(crate) fn rows(config_path: &Path) -> Result<Vec<Row>> {
    let plugins = plugins(config_path)?;
    let worker = worker_states(config_path);
    let states = worker.as_ref().map(|worker| &worker.plugins);
    let mut names: Vec<String> = vendetta_plugins::shipped_with_settings()
        .map(str::to_owned)
        .collect();
    let installed = super::install::list();
    for name in installed
        .iter()
        .map(|record| &record.name)
        .chain(plugins.keys())
    {
        if !names.contains(name) && vendetta_plugins::shipped_manifest(name).is_none() {
            names.push(name.clone());
        }
    }
    names.sort();
    Ok(names
        .into_iter()
        .map(|name| {
            let shipped = vendetta_plugins::shipped_manifest(&name);
            let record = installed.iter().find(|record| record.name == name).cloned();
            let here = shipped.is_none()
                || plugins.get(&name).is_some_and(|plugin| {
                    plugin
                        .argv(&name)
                        .is_ok_and(|argv| Path::new(&argv[0]).exists())
                })
                || vendetta_plugins::sibling(&format!("vendetta-{name}"))
                    .is_ok_and(|path| path.exists());
            let program = missing_program(&name, plugins.contains_key(&name));
            let on = program.is_none()
                && vendetta_plugins::configured(&plugins, &name)
                    .is_some_and(|plugin| plugin.enabled);
            let state = match (on, here) {
                (true, true) => doing(&name, states),
                (true, false) => "on, but not installed".to_owned(),
                (false, _) => match program {
                    Some(program) => format!("off: no {program} on your PATH"),
                    None => "off".to_owned(),
                },
            };
            let summary = match &record {
                Some(record) => format!("{} {}", record.source.text, record.version),
                None => summary(&name),
            };
            let runs = plugins
                .get(&name)
                .map(|plugin| plugin.manifest(&name).runs)
                .or_else(|| shipped.map(|manifest| manifest.runs))
                .unwrap_or_default();
            let lacks = worker
                .as_ref()
                .filter(|_| on)
                .and_then(|worker| worker.keys.get(&name).cloned());
            Row {
                name,
                summary,
                on,
                installed: here,
                state,
                lacks,
                runs,
                record,
            }
        })
        .collect())
}

/// What a plugin that is on is doing, by the worker's `states`.
fn doing(name: &str, states: Option<&BTreeMap<String, String>>) -> String {
    let Some(states) = states else {
        return "on".to_owned();
    };
    let manifest = vendetta_plugins::shipped_manifest(name).unwrap_or_default();
    match states.get(name).map(String::as_str) {
        Some("standby") if vendetta_base::proxies::offered(name) => {
            "another computer serves it".to_owned()
        }
        Some("standby") if manifest.runs == vendetta_plugins::Runs::Once => {
            "another computer runs it now".to_owned()
        }
        Some("standby") => "starts when needed".to_owned(),
        Some("unavailable") => "does not start".to_owned(),
        Some(state) => state.to_owned(),
        None => "on".to_owned(),
    }
}

fn plugins(config_path: &Path) -> Result<vendetta_plugins::Plugins> {
    let text = std::fs::read_to_string(config_path).unwrap_or_default();
    Ok(
        vendetta_base::config::layered_with_unknown(config_path, &text)?
            .1
            .plugins,
    )
}

/// Where one job of a run-once plugin runs, in a line.
fn place(run: &PluginRun) -> String {
    match (&run.runs_on, &run.next) {
        (Some(on), Some(next)) => format!("runs on {on}, next {next}"),
        (Some(on), None) => format!("runs on {on}"),
        (None, Some(next)) => format!("runs nowhere yet, next {next}"),
        (None, None) => {
            let why = run
                .cannot
                .iter()
                .map(|one| format!("{}: {}", one.computer, one.why));
            match why.collect::<Vec<_>>().join("; ") {
                why if why.is_empty() => "runs nowhere".to_owned(),
                why => format!("runs nowhere: {why}"),
            }
        }
    }
}

/// `row`'s lines of where it runs: one per job, none unless it runs once and there is a
/// coordinator that knows of it.
fn places(row: &Row, runs: &PluginRunsReply) -> Vec<String> {
    if row.runs != vendetta_plugins::Runs::Once {
        return Vec::new();
    }
    let lines: Vec<String> = runs
        .jobs
        .iter()
        .filter(|run| run.plugin == row.name)
        .map(place)
        .collect();
    if !runs.away {
        lines
    } else if !lines.is_empty() {
        let away = |line| format!("{line} (the coordinator can't be reached)");
        lines.into_iter().map(away).collect()
    } else if row.on {
        vec!["does not run here (the coordinator can't be reached)".to_owned()]
    } else {
        Vec::new()
    }
}

/// What the worker on the config at `config_path` says of where plugins run; nothing when
/// none runs, or to a caller it does not tell.
fn where_they_run(config_path: &Path) -> PluginRunsReply {
    if config_path != vendetta_base::config::default_path() {
        return PluginRunsReply::default();
    }
    vendetta_protocol_rt::worker("cli")
        .and_then(|worker| worker.request(&PluginRuns {}))
        .unwrap_or_default()
}

/// `row` as `vendetta plugin list --json` prints it.
fn as_json(row: &Row, runs: &PluginRunsReply) -> serde_json::Value {
    let mut value = row
        .record
        .as_ref()
        .and_then(|record| serde_json::to_value(record).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    value["name"] = row.name.clone().into();
    value["summary"] = row.summary.clone().into();
    value["enabled"] = row.on.into();
    value["installed"] = row.installed.into();
    value["state"] = row.state.clone().into();
    if let Some(lacks) = &row.lacks {
        value["lacks"] = lacks.clone().into();
    }
    value["runs"] = row.runs.as_str().into();
    value["mode"] = row.runs.label().into();
    let places = places(row, runs);
    if !places.is_empty() {
        value["where"] = places.into();
    }
    value["shipped"] = vendetta_plugins::shipped_manifest(&row.name)
        .is_some()
        .into();
    value
}

/// `vendetta plugin list`.
pub(crate) fn list(config_path: &Path, json: bool) -> Result<()> {
    let rows = rows(config_path)?;
    let runs_now = where_they_run(config_path);
    if json {
        let list: Vec<_> = rows.iter().map(|row| as_json(row, &runs_now)).collect();
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(());
    }
    let width = rows.iter().map(|row| row.name.len()).max().unwrap_or(0);
    let state_width = rows
        .iter()
        .filter(|row| row.on)
        .map(|row| row.state.chars().count())
        .max()
        .unwrap_or(0);
    let runs_width = rows
        .iter()
        .map(|row| row.runs.label().chars().count())
        .max()
        .unwrap_or(0);
    for (title, wanted) in [("On", 0), ("Off", 1), ("Not installed", 2)] {
        let group = |row: &&Row| match (row.on, row.installed) {
            (true, _) => wanted == 0,
            (false, true) => wanted == 1,
            (false, false) => wanted == 2,
        };
        if rows.iter().filter(group).count() == 0 {
            continue;
        }
        println!("{title}");
        for row in rows.iter().filter(group) {
            let summary = match row.state.strip_prefix("off: ") {
                Some(why) => format!("{} ({why})", row.summary),
                None => row.summary.clone(),
            };
            let runs = row.runs.label();
            if row.on {
                println!(
                    "  {:width$}  {:runs_width$}  {:state_width$}  {summary}",
                    row.name, runs, row.state
                );
            } else {
                println!("  {:width$}  {:runs_width$}  {summary}", row.name, runs);
            }
            if let Some(lacks) = &row.lacks {
                println!("  {:width$}  {lacks}", "");
            }
            for line in places(row, &runs_now) {
                println!("  {:width$}  {line}", "");
            }
        }
        println!();
    }
    println!("vendetta plugin enable NAME or disable NAME; `vendetta plugin search` finds others");
    Ok(())
}

/// The plugin `word` names: its own name, or that of the group it alone is in, as
/// `vendetta plugin install` takes it (`tmux` for `terminal-tmux`).
fn named(word: &str, config_path: &Path) -> Result<String> {
    if vendetta_plugins::shipped_manifest(word).is_some()
        || record(word)?.is_some()
        || plugins(config_path)?.contains_key(word)
    {
        return Ok(word.to_owned());
    }
    if let Some(group) = first_party::group_of(word) {
        let names: Vec<String> = group
            .bins
            .iter()
            .filter_map(|bin| bin.name.strip_prefix("vendetta-"))
            .filter(|name| vendetta_plugins::shipped_with_settings().any(|own| own == *name))
            .map(str::to_owned)
            .collect();
        match names.as_slice() {
            [one] => return Ok(one.clone()),
            [] => {}
            many => bail!("{word} is several plugins: name {}", listed(many)),
        }
    }
    let known: Vec<String> = rows(config_path)?.into_iter().map(|row| row.name).collect();
    match nearest(word, known.iter().map(String::as_str)) {
        Some(near) => bail!("No plugin {word}; did you mean {near}?"),
        None => bail!(
            "No plugin {word}: `vendetta plugin list` shows yours, and `vendetta plugin search {word}` looks for one to install"
        ),
    }
}

/// `vendetta config set plugins.NAME.enabled WORDS`: as `enable` and `disable` do.
pub(crate) fn set(name: &str, words: &[String], config_path: &Path) -> Result<()> {
    match words.join(" ").as_str() {
        "true" | "on" | "yes" => enable(name, config_path),
        "false" | "off" | "no" => disable(name, config_path),
        _ => bail!("plugins.{name}.enabled: it takes on or off"),
    }
}

/// `vendetta plugin enable WORD`: installs it when it is not here and asks for the
/// settings it lacks, at a terminal; elsewhere says what to run, and leaves it off.
pub(crate) fn enable(word: &str, config_path: &Path) -> Result<()> {
    let name = named(word, config_path)?;
    let row = |name: &str| -> Result<Row> {
        rows(config_path)?
            .into_iter()
            .find(|row| row.name == name)
            .with_context(|| format!("No plugin {name}"))
    };
    let now = row(&name)?;
    if !now.installed {
        ensure!(
            crate::interactive::allowed(),
            "{name} is not installed: vendetta plugin install {name}"
        );
        cli::install_own(&name, false)?;
    }
    let lacking = lacks(&name, &Layers::read(config_path)?.effective());
    if !lacking.is_empty() {
        if !crate::interactive::allowed() {
            let lines: Vec<String> = lacking
                .iter()
                .map(|(parts, node)| {
                    let key = config_keys::dotted(parts);
                    let example = if node.is_table() {
                        ".secret REFERENCE"
                    } else {
                        " VALUE"
                    };
                    format!(
                        "  vendetta config set {key}{example}\n      {}",
                        node.description()
                    )
                })
                .collect();
            bail!(
                "{name} needs {} first:\n{}{}",
                if lacking.len() == 1 {
                    "a setting"
                } else {
                    "settings"
                },
                lines.join("\n"),
                guide(&name)
            );
        }
        println!(
            "{name} needs {} to start.{}",
            counted(lacking.len()),
            guide(&name)
        );
        for (parts, _) in &lacking {
            crate::interactive::setting_shown(config_path, parts)?;
            let effective = Layers::read(config_path)?.effective();
            if lacks(&name, &effective)
                .iter()
                .any(|(left, _)| left == parts)
            {
                bail!(
                    "{name} {}: {} is not set",
                    if now.on {
                        "does not start"
                    } else {
                        "stays off"
                    },
                    config_keys::dotted(parts)
                );
            }
        }
    }
    if row(&name)?.on {
        println!("{name} is on already: {}", row(&name)?.state);
        return Ok(());
    }
    if let Some(program) = missing_program(&name, false)
        && !now.on
        && !plugins(config_path)?.contains_key(&name)
    {
        println!("There is no {program} on your PATH: {name} waits until you install it");
    }
    let parts = ["plugins".to_owned(), name.clone(), "enabled".to_owned()];
    config_edit::set(config_path, &parts, config_keys::node(&parts), &true.into())?;
    println!("{name} is on");
    config_reload::applied(config_path, &parts);
    started(&name, config_path);
    Ok(())
}

fn counted(count: usize) -> String {
    match count {
        1 => "one setting".to_owned(),
        count => format!("{count} settings"),
    }
}

/// Where plugin `name`'s guide is, on a line of its own.
fn guide(name: &str) -> String {
    node(name)
        .and_then(Node::docs)
        .map(|page| format!("\nGuide: https://docs.vendetta.sh/{page}"))
        .unwrap_or_default()
}

/// Waits a moment for the worker to start plugin `name`, and says so if it does not.
fn started(name: &str, config_path: &Path) {
    let deadline = Instant::now() + STARTS;
    loop {
        let Some(states) = worker_states(config_path).map(|worker| worker.plugins) else {
            return;
        };
        match states.get(name).map(String::as_str) {
            Some("starting") | None if Instant::now() < deadline => {}
            Some("unavailable") if Instant::now() < deadline => {}
            Some("unavailable") => {
                println!("It does not start: its reason is in {}", log());
                return;
            }
            Some(_) => {
                println!("It is {}", doing(name, Some(&states)));
                return;
            }
            None => return,
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Where the worker logs.
pub(crate) fn log() -> String {
    if cfg!(target_os = "linux") && service("is-active") {
        return "`journalctl --user -u vendetta-notify`".to_owned();
    }
    vendetta_protocol_rt::notifications_directory()
        .join("worker.log")
        .display()
        .to_string()
}

/// Whether the worker's unit `is`: `is-active`, when it logs to the journal, or `is-enabled`,
/// when it starts at login. On macOS, whether launchd has its job, which is both.
pub(crate) fn service(is: &str) -> bool {
    if cfg!(target_os = "macos") {
        let job = format!("gui/{}/dev.vendetta.notify", rustix::process::getuid());
        return vendetta_instance::command("launchctl")
            .args(["print", &job])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
    }
    vendetta_instance::command("systemctl")
        .args(["--user", is, "--quiet", "vendetta-notify.service"])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// `vendetta plugin disable WORD`.
pub(crate) fn disable(word: &str, config_path: &Path) -> Result<()> {
    let name = named(word, config_path)?;
    let parts = ["plugins".to_owned(), name.clone(), "enabled".to_owned()];
    // A harness that is off for want of its program may still be turned off for good.
    let own = Layers::read(config_path)?.own;
    let set_off =
        lookup(&own, &["plugins", &name, "enabled"]).and_then(toml::Value::as_bool) == Some(false);
    let on = rows(config_path)?
        .iter()
        .any(|row| row.name == name && row.on);
    if set_off || (!on && !name.starts_with("harness-")) {
        println!("{name} is off already");
        return Ok(());
    }
    config_edit::set(
        config_path,
        &parts,
        config_keys::node(&parts),
        &false.into(),
    )?;
    println!("{name} is off; its settings stay");
    config_reload::applied(config_path, &parts);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        (temp, path)
    }

    #[test]
    fn every_shipped_plugin_is_listed_and_says_what_it_is_for() {
        let (_temp, path) = config("[plugins.dashboard]\n[plugins.ntfy]\nenabled = false\n");
        let rows = rows(&path).unwrap();
        for name in vendetta_plugins::shipped_with_settings() {
            let row = rows.iter().find(|row| row.name == name).expect(name);
            assert!(!row.summary.is_empty(), "{name} has no description");
        }
        let on = |name: &str| rows.iter().find(|row| row.name == name).unwrap().on;
        assert!(on("dashboard") && on("tools"));
        assert!(!on("ntfy") && !on("telegram"));
    }

    #[test]
    fn an_installed_plugins_source_is_listed_without_user_info() {
        use crate::plugins::install::{self, tests};
        tests::with_notes(|path| {
            install::install(tests::reviewed(tests::WRITTEN), path, true).unwrap();
            let rows = rows(path).unwrap();
            let notes = rows.iter().find(|row| row.name == "notes").unwrap();
            assert_eq!(notes.summary, format!("{} 0.1.0", tests::SHOWN));
            let json = as_json(notes, &PluginRunsReply::default());
            assert_eq!(json["source"]["url"], tests::SHOWN);
            assert!(!json.to_string().contains("invented-pw"), "{json}");
        });
    }

    #[test]
    fn a_harness_with_settings_is_turned_off_and_keeps_them() {
        let (_temp, path) = config("[harnesses.codex]\ncommand = [\"/opt/codex\"]\n");
        disable("harness-codex", &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[harnesses.codex]\ncommand = [\"/opt/codex\"]"));
        assert!(!plugins(&path).unwrap()["harness-codex"].enabled);
    }

    #[test]
    fn a_plugin_is_found_by_its_name_or_its_group() {
        let (_temp, path) = config("");
        assert_eq!(named("ntfy", &path).unwrap(), "ntfy");
        assert_eq!(named("tmux", &path).unwrap(), "terminal-tmux");
        assert_eq!(named("overview", &path).unwrap(), "dashboard");
        let error = |word: &str| named(word, &path).unwrap_err().to_string();
        assert!(error("voice-calls").contains("voice-elevenlabs or voice-brain"));
        assert!(error("telgram").contains("did you mean telegram?"));
        assert!(error("zzz").contains("plugin search zzz"));
    }

    #[test]
    fn what_a_plugin_needs_is_what_is_not_set() {
        let (_temp, path) = config("[plugins.telegram]\nenabled = false\nowner_id = 7\n");
        let keys = |name: &str| -> Vec<String> {
            lacks(name, &Layers::read(&path).unwrap().effective())
                .iter()
                .map(|(parts, _)| parts[2].clone())
                .collect()
        };
        assert_eq!(keys("telegram"), ["token"]);
        assert_eq!(keys("personal-hub"), ["vault"]);
        assert_eq!(keys("github"), ["client_id"]);
        assert!(keys("dashboard").is_empty());
    }
    use vendetta_protocol::rpc::coordinator::CannotRun;

    fn forges(on: bool) -> Row {
        Row {
            name: "forges".into(),
            summary: String::new(),
            on,
            installed: true,
            state: String::new(),
            runs: vendetta_plugins::Runs::Once,
            record: None,
            lacks: None,
        }
    }

    fn reply(away: bool, runs_on: Option<&str>, next: Option<&str>) -> PluginRunsReply {
        PluginRunsReply {
            away,
            jobs: vec![PluginRun {
                plugin: "forges".into(),
                job: "forges".into(),
                runs_on: runs_on.map(str::to_owned),
                next: next.map(str::to_owned),
                cannot: Vec::new(),
            }],
        }
    }

    #[test]
    fn a_run_once_plugin_says_where_it_runs() {
        let line = |reply: &PluginRunsReply| places(&forges(true), reply);
        let one = |reply| line(&reply).join("\n");
        assert_eq!(
            one(reply(false, Some("desk"), Some("studio"))),
            "runs on desk, next studio"
        );
        assert_eq!(one(reply(false, Some("desk"), None)), "runs on desk");
        assert_eq!(
            one(reply(false, None, Some("studio"))),
            "runs nowhere yet, next studio"
        );
        let mut nowhere = reply(false, None, None);
        assert_eq!(line(&nowhere), ["runs nowhere"]);
        nowhere.jobs[0].cannot = [
            ("desk", "its key can't be read"),
            ("studio", "a placement rule keeps it off"),
        ]
        .map(|(computer, why)| CannotRun {
            computer: computer.into(),
            why: why.into(),
        })
        .into();
        assert_eq!(
            one(nowhere),
            "runs nowhere: desk: its key can't be read; studio: a placement rule keeps it off"
        );
    }

    #[test]
    fn with_the_coordinator_away_it_says_so_and_what_is_known_here() {
        let held = reply(true, Some("desk"), None);
        assert_eq!(
            places(&forges(true), &held),
            ["runs on desk (the coordinator can't be reached)"]
        );
        let nothing = PluginRunsReply {
            away: true,
            jobs: Vec::new(),
        };
        assert_eq!(
            places(&forges(true), &nothing),
            ["does not run here (the coordinator can't be reached)"]
        );
        assert!(places(&forges(false), &nothing).is_empty());
        // With no coordinator, and for a plugin that does not run once, there is no line.
        assert!(places(&forges(true), &PluginRunsReply::default()).is_empty());
        let mut every = forges(true);
        every.runs = vendetta_plugins::Runs::Every;
        assert!(places(&every, &held).is_empty());
    }
}
