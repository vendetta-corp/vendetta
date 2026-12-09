//! `vendetta plugin`: install a plugin from a Git repository, list, update,
//! switch on or off, and remove those installed, and search the index.

use super::{Record, Reviewed, first_party, index, source::Source};
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde_json::json;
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
    /// Installed plugins: version, source, commit, and whether each is on.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Fetch each installed plugin (or NAME) again and, once you confirm what
    /// changed, install the new commit; your settings stay.
    Update {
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
        name: String,
        #[arg(long)]
        yes: bool,
    },
    /// Turn an installed plugin on: the worker starts it.
    Enable { name: String },
    /// Turn an installed plugin off: the worker stops it.
    Disable { name: String },
    /// Plugins in the public index, matching every word and --tag.
    Search {
        words: Vec<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

/// Asks `question` at the terminal; refused without one.
fn confirm(question: &str, yes: bool) -> Result<bool> {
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

fn show(reviewed: &Reviewed, before: Option<&Record>) {
    let manifest = &reviewed.manifest;
    eprintln!();
    match before {
        Some(record) => eprintln!(
            "{} {} → {} ({} → {})",
            manifest.name,
            record.version,
            manifest.version,
            record.short_commit(),
            reviewed.short_commit()
        ),
        None => eprintln!(
            "{} {}: {}",
            manifest.name, manifest.version, manifest.description
        ),
    }
    eprintln!(
        "From {} at {}",
        reviewed.source.text,
        reviewed.short_commit()
    );
    eprintln!("It asks for:");
    for ask in reviewed.asks_against(before) {
        eprintln!("  {ask}");
    }
    eprintln!();
}

fn line(record: &Record, on: bool) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}",
        record.name,
        record.version,
        if on { "on" } else { "off" },
        record.short_commit(),
        record.source.text
    )
}

pub fn run(command: Command, config: Option<PathBuf>) -> Result<()> {
    let (config_path, _) = vendetta_protocol::config_path(config);
    super::sweep_staging();
    match command {
        Command::Install {
            source,
            git_ref,
            yes,
        } => install(&source, git_ref.as_deref(), yes, &config_path),
        Command::List { json } => {
            let records = super::list();
            if json {
                let list: Vec<_> = records
                    .iter()
                    .map(|record| {
                        let mut value = serde_json::to_value(record).unwrap_or_default();
                        value["enabled"] = json!(super::enabled(&record.name, &config_path));
                        value
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else if records.is_empty() {
                println!("No plugins installed. Find some with `vendetta plugin search`.");
            } else {
                for record in &records {
                    println!(
                        "{}",
                        line(record, super::enabled(&record.name, &config_path))
                    );
                }
            }
            Ok(())
        }
        Command::Update { name, check, yes } => update(name.as_deref(), check, yes, &config_path),
        Command::Remove { name, .. }
            if super::record(&name)?.is_none() && first_party::in_core(&name) =>
        {
            bail!("{name} comes with Vendetta: The core stays")
        }
        Command::Remove { name, yes }
            if super::record(&name)?.is_none() && first_party::group_of(&name).is_some() =>
        {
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
        Command::Enable { name } => {
            super::enable(&name, true, &config_path)?;
            println!("{name} is on: the worker starts it");
            Ok(())
        }
        Command::Disable { name } => {
            super::enable(&name, false, &config_path)?;
            println!("{name} is off");
            Ok(())
        }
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
    let source = Source::parse(source, git_ref)?;
    eprintln!("Fetching {}", source.url);
    let reviewed = super::review(&source, false)?;
    let before = super::record(&reviewed.manifest.name)?;
    show(&reviewed, before.as_ref());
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
        let reviewed = match super::review(&record.source, true) {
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
        show(&reviewed, Some(&record));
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
fn install_own(name: &str, yes: bool) -> Result<()> {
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
        "Installed {}. Turn each on in your config: https://docs.vendetta.sh/running/plugins/",
        names.join(", ")
    );
    Ok(())
}
