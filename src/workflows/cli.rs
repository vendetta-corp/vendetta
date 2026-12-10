//! `vendetta workflow`: list, review, install, update, remove, scope, and
//! edit workflows through the worker, which checks the owner; scaffold and
//! check a folder locally.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use vendetta_protocol::Client;
use vendetta_protocol::rpc::workflows::{
    AgentInstructions, Param, Part, Reviewed, Role, Scope, WorkflowEffective, WorkflowEntry,
    WorkflowInstall, WorkflowRemove, WorkflowReview, WorkflowSet, WorkflowUpdate, Workflows,
};

/// How long a fetch may take through the worker.
const FETCH_TIME: Duration = Duration::from_secs(6 * 60);

#[derive(Subcommand)]
pub enum Command {
    /// Workflows in your config: name, scope, version, source and commit.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Fetch a workflow and print it whole: its text for each role, its team
    /// settings, and the commit an install pins. Installs nothing.
    Review {
        /// OWNER/REPO[/FOLDER] on GitHub, HOST/OWNER/REPO[/FOLDER], or a git
        /// URL or path with //FOLDER after it.
        source: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Review a workflow, then, once you confirm, install it at that commit.
    Install {
        source: String,
        #[arg(long = "ref")]
        git_ref: Option<String>,
        /// Read a local folder live instead of pinning a commit.
        #[arg(long)]
        live: bool,
        /// Apply it only in these projects; every project when none.
        #[arg(long = "project")]
        projects: Vec<String>,
        /// Install it applying nowhere yet.
        #[arg(long, conflicts_with = "projects")]
        nowhere: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Fetch an installed workflow again; once you confirm what changed,
    /// move it to the new commit. Your settings stay.
    Update {
        name: String,
        /// Only say whether it changed.
        #[arg(long)]
        check: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Remove a workflow: its files and its table.
    #[command(visible_alias = "uninstall")]
    Remove {
        name: String,
        #[arg(long)]
        yes: bool,
    },
    /// Turn a workflow on.
    Enable { name: String },
    /// Turn a workflow off: installed, applying nowhere.
    Disable { name: String },
    /// Where a workflow applies: every project, or those named; which roles.
    Scope {
        name: String,
        /// Every project.
        #[arg(long, conflicts_with = "projects")]
        all: bool,
        #[arg(long = "project")]
        projects: Vec<String>,
        #[arg(long = "skip")]
        skip: Vec<String>,
        /// master, manager, member, agent; every role when none.
        #[arg(long = "role")]
        roles: Vec<String>,
        /// Its place among workflows of its scope: lower first.
        #[arg(long, allow_hyphen_values = true)]
        order: Option<i64>,
    },
    /// Your own text after a workflow's, for a part: all, master, manager,
    /// member, agent. Read from FILE, or `-` for standard input; an empty
    /// text removes it.
    Add {
        name: String,
        part: String,
        file: String,
    },
    /// Set a workflow's param, which its text reads as {{NAME}}.
    Param {
        name: String,
        param: String,
        value: String,
    },
    /// What applies in a project to a role: the text, in order, and the team
    /// settings with where each comes from.
    Show {
        #[arg(long)]
        project: String,
        #[arg(long = "role", default_value = "agent")]
        roles: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// The instructions an agent gets: yours, or KEY's.
    Mine {
        key: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Copy an installed workflow to FOLDER and read it from there, live:
    /// all of it yours to edit.
    Fork { name: String, folder: PathBuf },
    /// Start a workflow in FOLDER: a manifest and a file per role.
    New { folder: PathBuf, name: String },
    /// Check a workflow folder as an install would.
    Check { folder: PathBuf },
}

fn worker() -> Result<Client> {
    let socket = vendetta_protocol::socket_path()?;
    Client::connect(&socket, "cli")
        .context("The Vendetta worker is not running; start it with `vendetta notify start`")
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

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(12)]
}

fn roles(names: &[String]) -> Result<Vec<Role>> {
    names
        .iter()
        .map(|name| {
            Role::parse(name).with_context(|| format!("{name}: master, manager, member, or agent"))
        })
        .collect()
}

fn print_review(review: &Reviewed) {
    println!(
        "{} {} from {} at {}",
        review.name,
        review.version,
        review.source,
        short(&review.commit)
    );
    if !review.description.is_empty() {
        println!("{}", review.description);
    }
    if !review.changes.is_empty() {
        println!(
            "\nChanged since the installed {}:",
            short(review.installed.as_deref().unwrap_or_default())
        );
        for change in &review.changes {
            println!("{change}");
        }
        return;
    }
    for (part, text) in &review.instructions {
        println!("\n--- {} ---\n{text}", part.as_str());
    }
    for (name, role) in &review.roles {
        println!(
            "\n--- role {name} (as {}) ---\n{}",
            role.base.unwrap_or(Role::Member).as_str(),
            role.instructions.as_deref().unwrap_or_default()
        );
    }
    if !review.team.is_empty() || !review.manager.is_empty() || !review.params.is_empty() {
        println!();
    }
    if let Some(harness) = &review.team.harness {
        println!("Team harness: {harness}");
    }
    for (provider, choice) in &review.team.providers {
        println!(
            "Team on {provider}: model {}, effort {}",
            choice.model.as_deref().unwrap_or("default"),
            choice.effort.as_deref().unwrap_or("default")
        );
    }
    if let Some(remind) = &review.manager.remind_after {
        println!("Managers reminded after {remind}");
    }
    if let Some(max) = review.manager.max_members {
        println!("At most {max} members a team");
    }
    if let Some(sub) = review.manager.sub_managers {
        println!("Sub-managers: {}", if sub { "yes" } else { "no" });
    }
    for (name, value) in &review.params {
        println!("Param {name} = {value}");
    }
    if !review.declared.is_empty() {
        println!("\nStarts in each trusted project it applies in:");
        for line in &review.declared {
            println!("  {line}");
        }
    }
}

fn line(entry: &WorkflowEntry) -> String {
    let scope = match &entry.scope.projects {
        None => "all projects".to_owned(),
        Some(projects) if projects.is_empty() => "nowhere".to_owned(),
        Some(projects) => projects.join(","),
    };
    format!(
        "{}\t{}\t{}\t{}\t{}{}{}",
        entry.name,
        if entry.enabled { "on" } else { "off" },
        scope,
        entry.version,
        entry.source,
        entry
            .commit
            .as_deref()
            .map(|commit| format!(" at {}", short(commit)))
            .unwrap_or_else(|| if entry.local {
                " (live)".into()
            } else {
                String::new()
            }),
        entry
            .error
            .as_deref()
            .map(|error| format!("\t{error}"))
            .unwrap_or_default()
    )
}

fn set(client: &Client, request: WorkflowSet) -> Result<WorkflowEntry> {
    client.request(&request)
}

pub fn run(command: Command, config: Option<PathBuf>) -> Result<()> {
    let (config_path, _) = vendetta_protocol::config_path(config);
    match command {
        Command::List { json } => {
            let list = worker()?.request(&Workflows {})?.workflows;
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else if list.is_empty() {
                println!("No workflows. Install one with `vendetta workflow install SOURCE`.");
            } else {
                for entry in &list {
                    println!("{}", line(entry));
                }
            }
        }
        Command::Review {
            source,
            git_ref,
            json,
        } => {
            let review =
                worker()?.request_timeout(&WorkflowReview { source, git_ref }, FETCH_TIME)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&review)?);
            } else {
                print_review(&review);
            }
        }
        Command::Install {
            source,
            git_ref,
            live,
            projects,
            nowhere,
            yes,
        } => {
            let client = worker()?;
            let projects = if nowhere {
                Some(Vec::new())
            } else if projects.is_empty() {
                None
            } else {
                Some(projects)
            };
            let commit = if live {
                let folder = std::path::absolute(&source)?;
                let source = folder.display().to_string();
                let entry = client.request(&WorkflowInstall {
                    source,
                    live: true,
                    projects,
                    ..WorkflowInstall::default()
                })?;
                println!("{}", line(&entry));
                return Ok(());
            } else {
                let review = client.request_timeout(
                    &WorkflowReview {
                        source: source.clone(),
                        git_ref: git_ref.clone(),
                    },
                    FETCH_TIME,
                )?;
                print_review(&review);
                println!();
                if !confirm(
                    &format!(
                        "Install {} at {}? Its text reaches your agents as your instructions.",
                        review.name,
                        short(&review.commit)
                    ),
                    yes,
                )? {
                    bail!("Not installed");
                }
                review.commit
            };
            let entry = client.request_timeout(
                &WorkflowInstall {
                    source,
                    git_ref,
                    commit: Some(commit),
                    live: false,
                    projects,
                },
                FETCH_TIME,
            )?;
            println!("{}", line(&entry));
        }
        Command::Update { name, check, yes } => {
            let client = worker()?;
            let entry = client
                .request(&Workflows {})?
                .workflows
                .into_iter()
                .find(|entry| entry.name == name)
                .with_context(|| format!("No workflow {name}"))?;
            let Some(installed) = entry.commit.clone() else {
                bail!("{name} is not installed from a repository: nothing to update");
            };
            let review = client.request_timeout(
                &WorkflowReview {
                    source: entry.source.clone(),
                    git_ref: entry.git_ref.clone(),
                },
                FETCH_TIME,
            )?;
            if review.commit == installed {
                println!("{name} is current at {}", short(&installed));
                return Ok(());
            }
            print_review(&review);
            if check {
                return Ok(());
            }
            if !confirm(&format!("Update {name} to {}?", short(&review.commit)), yes)? {
                bail!("Not updated");
            }
            let entry = client.request_timeout(
                &WorkflowUpdate {
                    name,
                    commit: review.commit,
                },
                FETCH_TIME,
            )?;
            println!("{}", line(&entry));
        }
        Command::Remove { name, yes } => {
            if !confirm(&format!("Remove {name} and its table?"), yes)? {
                bail!("Not removed");
            }
            worker()?.request(&WorkflowRemove { name: name.clone() })?;
            println!("Removed {name}");
        }
        Command::Enable { name } => {
            let entry = set(
                &worker()?,
                WorkflowSet {
                    name,
                    enabled: Some(true),
                    ..WorkflowSet::default()
                },
            )?;
            println!("{}", line(&entry));
        }
        Command::Disable { name } => {
            let entry = set(
                &worker()?,
                WorkflowSet {
                    name,
                    enabled: Some(false),
                    ..WorkflowSet::default()
                },
            )?;
            println!("{}", line(&entry));
        }
        Command::Scope {
            name,
            all,
            projects,
            skip,
            roles: role_names,
            order,
        } => {
            let client = worker()?;
            let current = client
                .request(&Workflows {})?
                .workflows
                .into_iter()
                .find(|entry| entry.name == name)
                .with_context(|| format!("No workflow {name}"))?
                .scope;
            let scope = Scope {
                projects: if all {
                    None
                } else if projects.is_empty() {
                    current.projects
                } else {
                    Some(projects)
                },
                skip_projects: if skip.is_empty() {
                    current.skip_projects
                } else {
                    skip
                },
                roles: if role_names.is_empty() {
                    current.roles
                } else {
                    Some(roles(&role_names)?)
                },
            };
            let entry = set(
                &client,
                WorkflowSet {
                    name,
                    scope: Some(scope),
                    order,
                    ..WorkflowSet::default()
                },
            )?;
            println!("{}", line(&entry));
        }
        Command::Add { name, part, file } => {
            let part = Part::parse(&part)
                .with_context(|| format!("{part}: all, master, manager, member, or agent"))?;
            let text = if file == "-" {
                std::io::read_to_string(std::io::stdin())?
            } else {
                std::fs::read_to_string(&file).with_context(|| file.clone())?
            };
            let entry = set(
                &worker()?,
                WorkflowSet {
                    name,
                    add: BTreeMap::from([(part, text)]),
                    ..WorkflowSet::default()
                },
            )?;
            println!("{}", line(&entry));
        }
        Command::Param { name, param, value } => {
            let client = worker()?;
            let entry = client
                .request(&Workflows {})?
                .workflows
                .into_iter()
                .find(|entry| entry.name == name)
                .with_context(|| format!("No workflow {name}"))?;
            if !entry.params.contains_key(&param) {
                bail!("{name} has no param {param}");
            }
            let value = match value.as_str() {
                "true" => Param::Bool(true),
                "false" => Param::Bool(false),
                _ => value
                    .parse::<i64>()
                    .map(Param::Number)
                    .unwrap_or(Param::Text(value)),
            };
            // The owner's params, this one set: those the workflow defaults stay unset.
            let table =
                crate::base::install::config::table_in(super::store::SECTION, &config_path, &name)?
                    .and_then(|table| {
                        toml::Value::Table(table)
                            .try_into::<super::Configured>()
                            .ok()
                    })
                    .map(|configured| configured.params)
                    .unwrap_or_default();
            let mut params = table;
            params.insert(param, value);
            let entry = set(
                &client,
                WorkflowSet {
                    name,
                    params: Some(params),
                    ..WorkflowSet::default()
                },
            )?;
            println!("{}", line(&entry));
        }
        Command::Show {
            project,
            roles: role_names,
            json,
        } => {
            let effective = worker()?.request(&WorkflowEffective {
                project,
                roles: roles(&role_names)?,
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&effective)?);
                return Ok(());
            }
            if effective.text.is_empty() {
                println!("No workflow text applies.");
            } else {
                println!("{}", effective.text);
            }
            let s = &effective.settings;
            println!();
            if let Some(harness) = &s.harness {
                println!("Team harness: {} (from {})", harness.value, harness.from);
            }
            for (provider, model) in &s.models {
                println!(
                    "Team model on {provider}: {} (from {})",
                    model.value, model.from
                );
            }
            for (provider, effort) in &s.efforts {
                println!(
                    "Team effort on {provider}: {} (from {})",
                    effort.value, effort.from
                );
            }
            if let Some(remind) = &s.remind_after {
                println!("Reminders after {} (from {})", remind.value, remind.from);
            }
            if let Some(max) = &s.max_members {
                println!("At most {} members (from {})", max.value, max.from);
            }
            if let Some(sub) = &s.sub_managers {
                println!("Sub-managers: {} (from {})", sub.value, sub.from);
            }
        }
        Command::Mine { key, json } => {
            let instructions = worker()?.request(&AgentInstructions { key })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&instructions)?);
            } else if instructions.text.is_empty() {
                println!("No workflow text applies to {}.", instructions.key);
            } else {
                println!("{}", instructions.text);
            }
        }
        Command::Fork { name, folder } => {
            let folder = std::path::absolute(&folder)?;
            super::store::fork(&name, &folder, &config_path)?;
            println!("{name} reads {} live now: edit it there", folder.display());
        }
        Command::New { folder, name } => {
            super::manifest::scaffold(&folder, &name)?;
            println!(
                "Started {name} in {}: edit it, then `vendetta workflow check {}`",
                folder.display(),
                folder.display()
            );
        }
        Command::Check { folder } => {
            let workflow = super::manifest::load(&folder)?;
            println!(
                "{} {} checks: {} parts, {} roles",
                workflow.manifest.name,
                workflow.manifest.version,
                workflow.texts.len(),
                workflow.role_texts.len()
            );
            for line in workflow.manifest.declared() {
                println!("  {line}");
            }
        }
    }
    Ok(())
}
