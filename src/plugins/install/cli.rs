//! `vendetta plugin`: install a plugin from a Git repository, list, update,
//! switch on or off, and remove those installed, search the index, and
//! confirm the coordinator's fleet installs (`fleet`).

use super::{Record, Reviewed, first_party, index, source::Source};
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum Command {
    /// Add one of Vendetta's own plugins (a name such as `telegram`), built
    /// from your checkout at Vendetta's commit; or fetch someone's plugin, show
    /// what it asks for, and once you confirm, build it and add its table to
    /// your config, off until you turn it on.
    Install {
        /// One of Vendetta's own (`telegram`, `sandboxes`, ...), OWNER/REPO[/FOLDER]
        /// on GitHub, HOST/OWNER/REPO[/FOLDER], or a git URL or path with
        /// //FOLDER after it.
        source: String,
        /// A branch or tag; the default branch when not given.
        #[arg(long = "ref")]
        git_ref: Option<String>,
        /// Install without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Every plugin, Vendetta's own and those you installed: which are on, what
    /// each is doing, and what it is for.
    List {
        /// Print them as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Fetch each installed plugin (or NAME) again and, once you confirm what
    /// changed, install the new commit; your settings stay.
    Update {
        /// One plugin; every installed one when left out.
        name: Option<String>,
        /// Only say which have a new commit.
        #[arg(long)]
        check: bool,
        /// Update without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Remove an installed plugin: its table and its folder. One of
    /// Vendetta's own loses its binaries; its table stays.
    #[command(visible_alias = "uninstall")]
    Remove {
        /// The plugin, as `vendetta plugin list` names it, or one of Vendetta's own.
        name: String,
        /// Remove without asking.
        #[arg(long)]
        yes: bool,
    },
    /// Turn a plugin on: the worker starts it. At a terminal it is installed
    /// first when it is not here, and you are asked for the settings it needs.
    Enable {
        /// The plugin, as `vendetta plugin list` names it.
        name: String,
    },
    /// Turn a plugin off: the worker stops it, and its settings stay.
    Disable {
        /// The plugin, as `vendetta plugin list` names it.
        name: String,
    },
    /// Plugins in the public index, matching every word and --tag.
    Search {
        /// Words to look for; every plugin when left out.
        words: Vec<String>,
        /// Only plugins with this tag.
        #[arg(long)]
        tag: Option<String>,
        /// Print them as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Plugins a shared setting turns on for your workers, which install once
    /// you confirm: list, confirm, retry. Only you, at your terminal.
    Fleet {
        #[command(subcommand)]
        command: super::fleet::Command,
    },
}

/// Asks `question` at the terminal; refused without one.
pub(crate) fn confirm(question: &str, yes: bool) -> Result<bool> {
    use std::io::{BufRead, IsTerminal, Write};
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        bail!("Confirm at a terminal, or pass --yes");
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes"))
}

/// `reviewed` as the owner reads it before confirming.
fn shown(reviewed: &Reviewed, before: Option<&Record>) -> String {
    let manifest = &reviewed.manifest;
    let named = match before {
        Some(record) => format!(
            "{} {} → {} ({} → {})",
            manifest.name,
            record.version,
            manifest.version,
            record.short_commit(),
            reviewed.short_commit()
        ),
        None => format!(
            "{} {}: {}",
            manifest.name, manifest.version, manifest.description
        ),
    };
    let mut text = format!(
        "\n{named}\nFrom {} at {}\nIt asks for:\n",
        reviewed.source.text,
        reviewed.short_commit()
    );
    for ask in reviewed.asks_against(before) {
        text.push_str(&format!("  {ask}\n"));
    }
    text
}

pub fn run(command: Option<Command>, config: Option<PathBuf>) -> Result<()> {
    let (config_path, _) = vendetta_protocol_rt::config_path(config);
    let Some(command) = command else {
        if !crate::interactive::allowed() {
            return crate::subcommand_help("plugin");
        }
        return crate::interactive::plugins(&config_path);
    };
    super::sweep_staging();
    match command {
        Command::Install {
            source,
            git_ref,
            yes,
        } => install(&source, git_ref.as_deref(), yes, &config_path),
        Command::List { json } => crate::plugins::switch::list(&config_path, json),
        Command::Update { name, check, yes } => update(name.as_deref(), check, yes, &config_path),
        Command::Remove { name, .. }
            if super::record(&name)?.is_none() && first_party::in_core(&name) =>
        {
            bail!("{name} comes with Vendetta: The core stays")
        }
        Command::Remove { name, yes }
            if super::record(&name)?.is_none() && first_party::group_of(&name).is_some() =>
        {
            if first_party::group_of(&name).is_some_and(|group| !first_party::installed(&group)) {
                println!("{name} is not installed");
                return Ok(());
            }
            let groups = first_party::to_remove(std::slice::from_ref(&name))?;
            let names: Vec<_> = groups.iter().map(|g| g.name.as_str()).collect();
            if !confirm(
                &format!(
                    "Remove {}? Its settings stay in your config.",
                    names.join(", ")
                ),
                yes,
            )? {
                bail!("Not removed");
            }
            if names.contains(&"web") {
                // Else it is started again and again without its program.
                vendetta_coordinator::service::web_stop()?;
            }
            let removed = first_party::remove(&groups)?;
            if removed.is_empty() {
                println!("{} was not installed", names.join(", "));
            } else {
                println!("Removed {}", removed.join(", "));
            }
            Ok(())
        }
        Command::Remove { name, yes } => {
            super::record(&name)?.with_context(|| {
                format!("{name} was not installed with `vendetta plugin install`")
            })?;
            if !confirm(&format!("Remove {name} and its table?"), yes)? {
                bail!("Not removed");
            }
            super::remove(&name, &config_path)?;
            println!("Removed {name}");
            Ok(())
        }
        Command::Enable { name } => crate::plugins::switch::enable(&name, &config_path),
        Command::Disable { name } => crate::plugins::switch::disable(&name, &config_path),
        Command::Fleet { command } => super::fleet::run(command),
        Command::Search { words, tag, json } => {
            let location = index::location();
            let entries = index::load(&location)?.plugins;
            let found = index::search(&entries, &words, tag.as_deref());
            if json {
                println!("{}", serde_json::to_string_pretty(&found)?);
            } else if found.is_empty() {
                println!("Nothing in {location} matches");
            } else {
                let installed: Vec<String> = super::list()
                    .into_iter()
                    .map(|record| record.name)
                    .collect();
                for entry in found {
                    let mark = if installed.contains(&entry.name) {
                        " (installed)"
                    } else {
                        ""
                    };
                    println!(
                        "{}{mark}\t{}\t{}",
                        entry.name, entry.source, entry.description
                    );
                }
            }
            Ok(())
        }
    }
}

fn install(source: &str, git_ref: Option<&str>, yes: bool, config_path: &Path) -> Result<()> {
    if !source.contains(['/', ':']) && first_party::group_of(source).is_some() {
        return install_own(source, yes);
    }
    if !source.contains(['/', ':', '.']) {
        if first_party::in_core(source) {
            bail!(
                "{source} comes with Vendetta: turn it on with `vendetta plugin enable {source}`"
            );
        }
        let groups = first_party::groups();
        let names: Vec<&str> = groups
            .iter()
            .map(|group| group.name.as_str())
            .filter(|name| *name != "core")
            .collect();
        let near = crate::config_keys::nearest(source, names.iter().copied())
            .map_or_else(|| ".".to_owned(), |near| format!("; did you mean {near}?"));
        bail!(
            "Vendetta ships no plugin {source}{near} Its own: {}. For someone else's, give OWNER/REPO, or find it with `vendetta plugin search {source}`",
            names.join(", ")
        );
    }
    let source = Source::parse(source, git_ref)?.signed_in(super::sources(config_path));
    eprintln!("Fetching {}", source.url);
    let reviewed = super::review(&source, false)?;
    let before = super::record(&reviewed.manifest.name)?;
    eprintln!("{}", shown(&reviewed, before.as_ref()));
    if !confirm(&format!("Install {}?", reviewed.manifest.name), yes)? {
        bail!("Not installed");
    }
    let record = super::install(reviewed, config_path, false)?;
    println!(
        "Installed {} {} at {}, off. Its settings are [plugins.{}] in {}; turn it on with `vendetta plugin enable {}`.",
        record.name,
        record.version,
        record.short_commit(),
        record.name,
        config_path.display(),
        record.name
    );
    Ok(())
}

fn update(name: Option<&str>, check: bool, yes: bool, config_path: &Path) -> Result<()> {
    let records =
        match name {
            Some(name) => vec![super::record(name)?.with_context(|| {
                format!("{name} was not installed with `vendetta plugin install`")
            })?],
            None => super::list(),
        };
    if records.is_empty() {
        println!("No plugins installed");
        return Ok(());
    }
    let mut failed = false;
    for record in records {
        // Its login is its config's where that names the same folder, else its
        // record's.
        let source = Source {
            login: None,
            ..record.source.clone()
        };
        let source = source.signed_in(super::sources(config_path));
        let reviewed = match super::review(&source, true) {
            Ok(reviewed) => reviewed,
            Err(error) => {
                eprintln!("{}: {error:#}", record.name);
                failed = true;
                continue;
            }
        };
        if reviewed.commit == record.commit {
            println!("{}: up to date at {}", record.name, record.short_commit());
            continue;
        }
        if reviewed.manifest.name != record.name {
            eprintln!(
                "{}: its repository now names {}: remove it and install that",
                record.name, reviewed.manifest.name
            );
            failed = true;
            continue;
        }
        if check {
            println!(
                "{}: {} → {} ({} → {})",
                record.name,
                record.version,
                reviewed.manifest.version,
                record.short_commit(),
                reviewed.short_commit()
            );
            continue;
        }
        eprintln!("{}", shown(&reviewed, Some(&record)));
        if !confirm(&format!("Update {}?", record.name), yes)? {
            println!("{}: not updated", record.name);
            continue;
        }
        match super::install(reviewed, config_path, false) {
            Ok(new) => println!("{}: updated to {}", new.name, new.short_commit()),
            Err(error) => {
                eprintln!("{}: {error:#}", record.name);
                failed = true;
            }
        }
    }
    if failed {
        bail!("Some plugins were not updated");
    }
    Ok(())
}

/// One of Vendetta's own plugin groups, built from the checkout Vendetta was installed from.
pub(crate) fn install_own(name: &str, yes: bool) -> Result<()> {
    let (groups, added, source) = first_party::plan(&[name.to_owned()])?;
    for line in &added {
        eprintln!("Adding {line}.");
    }
    let wanted: Vec<_> = groups
        .iter()
        .filter(|g| !first_party::installed(g))
        .collect();
    if wanted.is_empty() {
        let names: Vec<_> = groups.iter().map(|g| g.name.as_str()).collect();
        println!("{} is installed", names.join(", "));
        return Ok(());
    }
    for group in &wanted {
        eprintln!("{}: {}", group.name, group.label);
    }
    let names: Vec<_> = wanted.iter().map(|g| g.name.as_str()).collect();
    if !confirm(
        &format!("Build {} in {}?", names.join(", "), source.display()),
        yes,
    )? {
        bail!("Not installed");
    }
    let wanted: Vec<_> = wanted.into_iter().cloned().collect();
    let skipped = first_party::install(&wanted, &source, false)?;
    for name in skipped {
        eprintln!("{name} needs macOS, or Linux with GTK 4.20 and gtk4-layer-shell 1.3 or newer.");
    }
    println!(
        "Installed {}. Turn it on: vendetta plugin enable {name}",
        names.join(", ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{ELSEWHERE, RENEWED, SHOWN, WRITTEN, commit, reviewed, with_notes};
    use super::*;

    /// Has `config` name the installed plugin `name`'s source.
    fn configure(config: &Path, name: &str, source: &str) {
        use super::super::config as edits;
        let mut table = edits::table(config, name).unwrap().unwrap();
        table.insert("source".into(), source.into());
        edits::edit(config, |text| edits::set_text(text, name, &table)).unwrap();
    }

    /// Git finds a plugin by a URL with a login alone, so each update and install
    /// here and below fetched with one.
    #[test]
    fn an_update_has_nothing_of_another_plugin_from_the_same_repository() {
        with_notes(|config| {
            let install = |url: &str| super::super::install(reviewed(url), config, true).unwrap();
            install(&format!("{WRITTEN}//a"));
            install(&format!("{WRITTEN}//b"));
            // Only `b` is installed again, with another login.
            let renewed = format!("{RENEWED}//b");
            install(&renewed);
            let updated = |message: &str| {
                commit(config, message);
                let before = super::super::record("b").unwrap().unwrap();
                update(Some("b"), false, true, config).unwrap();
                let after = super::super::record("b").unwrap().unwrap();
                assert_ne!(after.commit, before.commit);
                after.source.given()
            };
            assert_eq!(updated("one"), renewed);
            // `a`'s source in the config has none.
            configure(config, "a", &format!("{SHOWN}//a"));
            assert_eq!(updated("two"), renewed);
        });
    }

    #[test]
    fn an_update_and_an_install_as_listed_fetch_with_the_configs_login_else_the_records() {
        with_notes(|config| {
            let kept = || super::super::record("notes").unwrap().unwrap();
            super::super::install(reviewed(WRITTEN), config, true).unwrap();
            // No config names it: the record's.
            for again in ["one", "two"] {
                commit(config, again);
                let before = kept();
                match again {
                    "one" => update(Some("notes"), false, true, config).unwrap(),
                    _ => install(SHOWN, None, true, config).unwrap(),
                }
                assert_ne!(kept().commit, before.commit);
                assert_eq!(kept().source.given(), WRITTEN);
            }
            // The config's own, renewed: that one, and the record follows.
            configure(config, "notes", RENEWED);
            commit(config, "three");
            update(Some("notes"), false, true, config).unwrap();
            assert_eq!(kept().source.given(), RENEWED);
            // One for another repository says nothing of this one's.
            configure(config, "notes", ELSEWHERE);
            commit(config, "four");
            update(None, false, true, config).unwrap();
            assert_eq!(kept().source.given(), RENEWED);
        });
    }

    #[test]
    fn what_an_install_says_names_its_source_without_user_info() {
        with_notes(|_| {
            let text = shown(&reviewed(WRITTEN), None);
            assert!(text.contains(&format!("\nFrom {SHOWN} at ")), "{text}");
            assert!(text.contains("\nIt asks for:\n  "), "{text}");
            assert!(!text.contains("invented-pw"), "{text}");
        });
    }
}
