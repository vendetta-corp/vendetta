//! `vendetta skill`: review, install, update, list and remove the owner's
//! skills through the worker, which checks who is asking.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use std::time::Duration;
use vendetta_protocol::rpc::library::{
    Confirmed, ImportedSkill, McpAdd, McpImport, McpList, McpListing, McpLoginBegin,
    McpLoginFinish, McpRemove, McpRow, McpState, ReviewedSkill, SkillImport, SkillInstall,
    SkillList, SkillRemove, SkillReview, SkillReviewed, SkillRow, SkillUpdate,
};
use vendetta_protocol_rt::Client;

/// How long a fetch may take through the worker.
const FETCH_TIME: Duration = Duration::from_secs(6 * 60);

#[derive(Subcommand)]
pub enum Command {
    /// Fetch a source and print its skills whole: their files, what the scan
    /// flagged, and the commit an install pins. Installs nothing.
    Review {
        /// OWNER/REPO[/FOLDER] on GitHub, HOST/OWNER/REPO[/FOLDER], or a git
        /// URL or path with //FOLDER after it.
        source: String,
        /// A branch or tag (default: the source's default branch).
        #[arg(long = "ref")]
        git_ref: Option<String>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Review a source, then, once you confirm, install its skills at that
    /// commit for every agent of yours.
    Install {
        /// Where it is, as `review` takes it.
        source: String,
        /// A branch or tag (default: the source's default branch).
        #[arg(long = "ref")]
        git_ref: Option<String>,
        /// Install only these of the source's skills; all when none.
        #[arg(long = "skill")]
        names: Vec<String>,
        /// Read a folder of yours live, where it is: no commit is pinned.
        #[arg(long)]
        live: bool,
        /// Confirm a flagged file, `PATH:SHA256`, PATH relative to SOURCE.
        #[arg(long = "confirm")]
        confirm: Vec<String>,
        /// Skip the question.
        #[arg(long)]
        yes: bool,
    },
    /// Fetch an installed skill's source again; once you confirm what
    /// changed, move it to the new commit.
    Update {
        /// The skill's name.
        name: String,
        /// Only say whether it changed.
        #[arg(long)]
        check: bool,
        /// Confirm a flagged file, `PATH:SHA256`.
        #[arg(long = "confirm")]
        confirm: Vec<String>,
        /// Skip the question.
        #[arg(long)]
        yes: bool,
    },
    /// Take the skills your harnesses hold (Claude's, Codex's, omp's, OpenCode's,
    /// Antigravity's and `~/.agents/skills`) into the library, once: each is
    /// copied and checked, then removed from the harnesses. A skill several
    /// of them link is one.
    Import {
        /// Only these; all when none.
        names: Vec<String>,
        /// Confirm a flagged file, `PATH:SHA256`.
        #[arg(long = "confirm")]
        confirm: Vec<String>,
        /// Take the copy this one holds: `claude`, `codex`, `omp`, `opencode`,
        /// `agy` or `agents` (`~/.agents/skills`). Needed when harnesses hold
        /// different folders of one name; refused for a name it does not hold.
        #[arg(long, value_name = "SOURCE")]
        from: Option<String>,
        /// Skip the question.
        #[arg(long)]
        yes: bool,
    },
    /// The library's skills: name, source, commit.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Remove a skill from the library, for every agent.
    #[command(visible_alias = "uninstall")]
    Remove {
        /// The skill's name.
        name: String,
        /// Skip the question.
        #[arg(long)]
        yes: bool,
    },
}

fn worker() -> Result<Client> {
    vendetta_protocol_rt::worker("cli")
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

fn confirmed(given: &[String]) -> Result<Vec<Confirmed>> {
    given
        .iter()
        .map(|text| {
            let (path, sha256) = text
                .rsplit_once(':')
                .with_context(|| format!("{text}: --confirm takes PATH:SHA256"))?;
            Ok(Confirmed {
                path: path.to_owned(),
                sha256: sha256.to_owned(),
            })
        })
        .collect()
}

fn print_skill(skill: &ReviewedSkill) {
    println!("== {} ({} bytes) {}", skill.name, skill.bytes, skill.hash);
    if !skill.description.is_empty() {
        println!("{}", skill.description);
    }
    if let Some(installed) = &skill.installed {
        println!(
            "Installed: {}",
            installed.commit.as_deref().unwrap_or("live or built in")
        );
    }
    for file in &skill.files {
        println!(
            "--- {} ({} bytes, sha256 {})",
            file.path, file.bytes, file.sha256
        );
        if let Some(reason) = &file.flagged {
            println!(
                "FLAGGED: {reason}; confirm it with --confirm {}:{}",
                crate::source::confirm_path(&skill.folder, &file.path),
                file.sha256
            );
        }
        match &file.text {
            Some(text) => println!("{text}"),
            None => println!("(binary)"),
        }
    }
    for change in &skill.changes {
        println!("{change}");
    }
}

fn print_review(review: &SkillReviewed) {
    println!(
        "{} at {}",
        review.source,
        review.commit.as_deref().unwrap_or("a live folder")
    );
    for skill in &review.skills {
        println!();
        print_skill(skill);
    }
}

/// The flagged files of `skills` the owner confirms at the terminal, or
/// that `given` already did; each named as `--confirm` takes it.
fn flagged(skills: &[&ReviewedSkill], given: Vec<Confirmed>, yes: bool) -> Result<Vec<Confirmed>> {
    let mut all = given;
    for skill in skills {
        for file in skill.files.iter().filter(|file| file.flagged.is_some()) {
            let path = crate::source::confirm_path(&skill.folder, &file.path);
            if all
                .iter()
                .any(|c| c.path == path && c.sha256 == file.sha256)
            {
                continue;
            }
            let flag = format!("--confirm {path}:{}", file.sha256);
            // `--yes` never confirms a flagged file: it is named by digest.
            if !confirm(
                &format!(
                    "{path} is flagged ({}); confirm it ({flag})?",
                    file.flagged.as_deref().unwrap_or_default(),
                ),
                false,
            )
            .or_else(|error| {
                if yes {
                    bail!("{path} is flagged: {error}: pass {flag}")
                } else {
                    Err(error)
                }
            })? {
                bail!("{path} is flagged and not confirmed: pass {flag}");
            }
            all.push(Confirmed {
                path,
                sha256: file.sha256.clone(),
            });
        }
    }
    Ok(all)
}

fn line(skill: &SkillRow) -> String {
    let from = match (&skill.live, &skill.source, skill.builtin) {
        (_, _, true) => "built in".to_owned(),
        (Some(live), _, _) => format!("live {live}"),
        (_, Some(source), _) => format!(
            "{source} {}",
            skill
                .commit
                .as_deref()
                .map(|c| &c[..c.len().min(12)])
                .unwrap_or_default()
        ),
        _ => String::new(),
    };
    format!("{:<24} {from}", skill.name)
}

/// Who gets an entry, as `list` shows it.
fn gets_text(gets: &vendetta_protocol::rpc::library::Gets) -> String {
    let mut who = vec![if gets.skipped {
        "host (skipped)".to_owned()
    } else {
        "host".to_owned()
    }];
    who.extend(gets.to.iter().cloned());
    who.join(", ")
}

fn harness_import(client: &Client, op: serde_json::Value) -> Result<serde_json::Value> {
    client
        .call_timeout("tools_harness_import", op, FETCH_TIME)
        .context("Asking the harnesses")
}

fn import_skills(
    names: Vec<String>,
    given: Vec<String>,
    from: Option<String>,
    yes: bool,
) -> Result<()> {
    let client = worker()?;
    let (home, config) = crate::import::homes()?;
    let listed = harness_import(&client, serde_json::json!({"op": "list"}))?;
    let (mut found, clashes) =
        crate::import::found(&listed["results"], &home.join(".agents/skills"));
    found.retain(|skill| names.is_empty() || names.contains(&skill.name));
    for clash in &clashes {
        eprintln!("Skipped: {clash}");
    }
    if found.is_empty() {
        println!("No skills to import");
        return Ok(());
    }
    let roots = crate::import::scanned(&home, &config);
    // Each name: what the library takes (a copy, or none when it holds the name) and every
    // other copy listed with whether it is the same, so the owner confirms exactly those paths.
    struct Pick<'a> {
        skill: &'a crate::import::Found,
        chosen: Option<usize>,
        review: Option<ReviewedSkill>,
        remove: Vec<String>,
    }
    let mut reviewed: Vec<Pick> = Vec::new();
    'names: for skill in &found {
        let mut reviews = Vec::new();
        for place in &skill.copies {
            let review = client.request_timeout(
                &SkillReview {
                    source: place.real.display().to_string(),
                    git_ref: None,
                    live: true,
                },
                FETCH_TIME,
            )?;
            let Some(one) = review.skills.into_iter().find(|one| one.name == skill.name) else {
                eprintln!(
                    "Skipped {}: {} holds no skill of that name",
                    skill.name,
                    place.real.display()
                );
                continue 'names;
            };
            reviews.push(one);
        }
        let hashes: Vec<String> = reviews.iter().map(|one| one.hash.clone()).collect();
        let library = reviews
            .first()
            .and_then(|one| one.installed.as_ref())
            .map(|row| row.hash.clone());
        let plan = match crate::import::plan(skill, &hashes, library.as_deref(), from.as_deref()) {
            Ok(plan) => plan,
            Err(why) => {
                eprintln!("Skipped: {why}");
                continue;
            }
        };
        println!();
        let places = |at: usize| {
            skill.copies[at]
                .entries
                .iter()
                .map(|(harness, path)| format!("{harness} ({})", path.display()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut remove: Vec<String> = Vec::new();
        match plan.chosen {
            Some(at) => {
                print_skill(&reviews[at]);
                println!("In: {}", places(at));
                remove.extend(
                    skill.copies[at]
                        .entries
                        .iter()
                        .map(|(_, path)| path.display().to_string()),
                );
            }
            None => println!("{}: already in the library; nothing is copied", skill.name),
        }
        for (at, same) in &plan.others {
            println!(
                "{} {}: {}, will be removed",
                if plan.chosen.is_some() {
                    "Also"
                } else {
                    "Held in"
                },
                places(*at),
                match (same, plan.chosen) {
                    (true, Some(_)) => "same",
                    (false, Some(_)) => "differs",
                    (true, None) => "same as the library's",
                    (false, None) => "differs from the library's",
                }
            );
            remove.extend(
                skill.copies[*at]
                    .entries
                    .iter()
                    .map(|(_, path)| path.display().to_string()),
            );
        }
        reviewed.push(Pick {
            skill,
            chosen: plan.chosen,
            review: plan.chosen.map(|at| reviews[at].clone()),
            remove,
        });
    }
    println!();
    anyhow::ensure!(!reviewed.is_empty(), "Nothing to import");
    let picked: Vec<&ReviewedSkill> = reviewed
        .iter()
        .filter_map(|pick| pick.review.as_ref())
        .collect();
    let copied: Vec<&str> = picked.iter().map(|s| s.name.as_str()).collect();
    let question = if copied.is_empty() {
        "Remove the copies listed above from your harnesses?".to_owned()
    } else {
        format!(
            "Copy {} into the library and remove the copies listed above from your harnesses?",
            copied.join(", ")
        )
    };
    if !confirm(&question, yes)? {
        bail!("Not imported");
    }
    let confirmed = flagged(&picked, confirmed(&given)?, yes)?;
    let skills = reviewed
        .iter()
        .map(|pick| {
            let real = pick.chosen.map(|at| &pick.skill.copies[at].real);
            ImportedSkill {
                name: pick.skill.name.clone(),
                folder: real
                    .map(|real| real.display().to_string())
                    .unwrap_or_default(),
                remove_real: real
                    .is_some_and(|real| crate::import::removable(real, &roots).is_ok()),
                held: pick.chosen.is_none(),
                remove: pick.remove.clone(),
                confirm: confirmed
                    .iter()
                    .filter(|file| {
                        pick.review.as_ref().is_some_and(|one| {
                            one.files.iter().any(|f| {
                                crate::source::confirm_path(&one.folder, &f.path) == file.path
                            })
                        })
                    })
                    .cloned()
                    .collect(),
            }
        })
        .collect();
    let done = client.request_timeout(&SkillImport { skills }, FETCH_TIME)?;
    for skill in &done.installed {
        println!("Imported {}", line(skill));
    }
    for folder in &done.removed {
        println!("Removed {folder}");
    }
    // The worker removed the harnesses' entries after it verified the copies.
    print_harnesses(&done.harnesses);
    // Lines of `~/AGENTS.md` that name where an imported skill used to be.
    let old: Vec<String> = reviewed
        .iter()
        .filter(|pick| {
            done.installed.iter().any(|row| row.name == pick.skill.name) || pick.chosen.is_none()
        })
        .flat_map(|pick| {
            pick.skill.copies.iter().flat_map(|place| {
                std::iter::once(place.real.clone())
                    .chain(place.entries.iter().map(|(_, path)| path.clone()))
            })
        })
        .map(|path| path.display().to_string())
        .collect();
    if let Ok(text) = std::fs::read_to_string(home.join("AGENTS.md")) {
        for (number, text, path) in crate::import::lines_naming(&text, &old, &home) {
            println!("~/AGENTS.md line {number} names {path}, where a skill moved from: {text}");
        }
    }
    Ok(())
}

fn print_harnesses(answers: &serde_json::Value) {
    if let Some(error) = answers["error"].as_str() {
        eprintln!("The harnesses were not asked to remove theirs: {error}");
        return;
    }
    for (harness, reply) in answers.as_object().into_iter().flatten() {
        match reply["error"].as_str() {
            Some(error) => eprintln!("{harness}: could not remove its entries: {error}"),
            None => {
                // Only what the harness actually took out, and what it kept and why.
                let removed: Vec<&str> = reply["removed"]["skills"]
                    .as_array()
                    .into_iter()
                    .chain(reply["removed"]["servers"].as_array())
                    .flatten()
                    .filter_map(|name| name.as_str())
                    .collect();
                if !removed.is_empty() {
                    println!("{harness}: removed {}", removed.join(", "));
                }
                for row in reply["skipped"].as_array().into_iter().flatten() {
                    println!(
                        "{harness}: {}: {}",
                        row["name"].as_str().unwrap_or_default(),
                        row["why"].as_str().unwrap_or_default()
                    );
                }
            }
        }
    }
}

fn import_servers(names: Vec<String>, yes: bool) -> Result<()> {
    let client = worker()?;
    let listed = harness_import(&client, serde_json::json!({"op": "list"}))?;
    let (found, notes) = crate::import::servers(&listed["results"], &names);
    for (name, why) in &notes {
        eprintln!("Not taken, {name}: {why}");
    }
    if found.is_empty() {
        println!("No servers to import");
        return Ok(());
    }
    for server in &found {
        println!(
            "{}  {}  (in {})",
            server.name,
            crate::mcp::shown_url(&server.url),
            server.who.join(", ")
        );
        for (header, value) in &server.headers {
            println!("  {header}: {value}");
        }
    }
    if !confirm(
        "Add them to the library and remove them from your harnesses?",
        yes,
    )? {
        bail!("Not imported");
    }
    let done = client.request_timeout(
        &McpImport {
            names: found.iter().map(|server| server.name.clone()).collect(),
        },
        FETCH_TIME,
    )?;
    for row in &done.installed {
        println!("Imported {}", mcp_line(row));
    }
    for skipped in &done.skipped {
        eprintln!("Skipped {}: {}", skipped.name, skipped.why);
    }
    print_harnesses(&done.harnesses);
    Ok(())
}

pub fn run(command: Command) -> Result<()> {
    match command {
        Command::Import {
            names,
            confirm,
            from,
            yes,
        } => import_skills(names, confirm, from, yes)?,
        Command::Review {
            source,
            git_ref,
            json,
        } => {
            let review = worker()?.request_timeout(
                &SkillReview {
                    source,
                    git_ref,
                    live: false,
                },
                FETCH_TIME,
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&review)?);
            } else {
                print_review(&review);
            }
        }
        Command::Install {
            source,
            git_ref,
            names,
            live,
            confirm: given,
            yes,
        } => {
            let client = worker()?;
            let source = if live {
                std::path::absolute(&source)?.display().to_string()
            } else {
                source
            };
            let review = client.request_timeout(
                &SkillReview {
                    source: source.clone(),
                    git_ref: git_ref.clone(),
                    live,
                },
                FETCH_TIME,
            )?;
            let picked: Vec<&ReviewedSkill> = review
                .skills
                .iter()
                .filter(|skill| names.is_empty() || names.contains(&skill.name))
                .collect();
            if picked.is_empty() {
                bail!(
                    "{} holds {}: name one with --skill",
                    review.source,
                    review
                        .skills
                        .iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            println!(
                "{} at {}",
                review.source,
                review.commit.as_deref().unwrap_or("a live folder")
            );
            for skill in &picked {
                println!();
                print_skill(skill);
            }
            println!();
            if !confirm(
                &format!(
                    "Install {} for every agent of yours?",
                    picked
                        .iter()
                        .map(|s| s.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                yes,
            )? {
                bail!("Not installed");
            }
            let confirm = flagged(&picked, confirmed(&given)?, yes)?;
            let names = picked.iter().map(|skill| skill.name.clone()).collect();
            let installed = client.request_timeout(
                &SkillInstall {
                    source,
                    git_ref,
                    commit: review.commit.clone(),
                    names,
                    confirm,
                    live,
                },
                FETCH_TIME,
            )?;
            for skill in &installed.installed {
                println!("Installed {}", line(skill));
            }
        }
        Command::Update {
            name,
            check,
            confirm: given,
            yes,
        } => {
            let client = worker()?;
            let listing = client.request(&SkillList {})?;
            let entry = listing
                .skills
                .iter()
                .find(|skill| skill.name == name)
                .with_context(|| format!("No skill {name}"))?;
            let source = entry
                .source
                .clone()
                .with_context(|| format!("{name} is built in or live: nothing to fetch"))?;
            let review = client.request_timeout(
                &SkillReview {
                    source,
                    git_ref: entry.git_ref.clone(),
                    live: false,
                },
                FETCH_TIME,
            )?;
            let skill = review
                .skills
                .iter()
                .find(|skill| skill.name == name)
                .with_context(|| format!("{} no longer holds {name}", review.source))?;
            if skill.hash == entry.hash {
                println!("{name} is current");
                return Ok(());
            }
            if check {
                println!(
                    "{name} changed at {}",
                    review.commit.as_deref().unwrap_or_default()
                );
                return Ok(());
            }
            print_skill(skill);
            println!();
            if !confirm(&format!("Move {name} to this commit?"), yes)? {
                bail!("Not updated");
            }
            let confirm = flagged(&[skill], confirmed(&given)?, yes)?;
            let row = client.request_timeout(
                &SkillUpdate {
                    name,
                    commit: review.commit.clone().unwrap_or_default(),
                    confirm,
                },
                FETCH_TIME,
            )?;
            println!("Updated {}", line(&row));
        }
        Command::List { json } => {
            let listing = worker()?.request(&SkillList {})?;
            if json {
                println!("{}", serde_json::to_string_pretty(&listing)?);
            } else {
                for skill in &listing.skills {
                    println!("{}  {}", line(skill), gets_text(&skill.gets));
                }
            }
        }
        Command::Remove { name, yes } => {
            if !confirm(&format!("Remove {name} for every agent of yours?"), yes)? {
                bail!("Not removed");
            }
            worker()?.request(&SkillRemove { name: name.clone() })?;
            println!("Removed {name}");
        }
    }
    Ok(())
}

#[derive(Subcommand)]
pub enum McpCommand {
    /// Add an MCP server (a URL) for every agent of yours. A header's value is
    /// a secret reference such as `local://Library/brave/key`, never the secret.
    Add {
        /// What to call it here.
        name: String,
        /// Its address, https://….
        url: String,
        /// `NAME=REFERENCE`, once per header.
        #[arg(long = "header", value_name = "NAME=REFERENCE")]
        headers: Vec<String>,
        /// The server signs in with OAuth: then `vendetta mcp login NAME`.
        #[arg(long)]
        oauth: bool,
        /// Its OAuth client id, for a server that registers no client.
        #[arg(long, value_name = "ID", requires = "oauth")]
        client_id: Option<String>,
        /// A secret reference to that client's secret.
        #[arg(long, value_name = "REFERENCE", requires = "client_id")]
        client_secret: Option<String>,
        /// Send the server `X-Vendetta-Caller`, the token of the agent calling, for a server that
        /// checks it: only one on this machine or your tailnet.
        #[arg(long)]
        caller: bool,
    },
    /// Remove a server from the library, for every agent.
    #[command(visible_alias = "uninstall")]
    Remove {
        /// The server's name.
        name: String,
    },
    /// Sign in to a server that asks for it: your browser opens its page, and
    /// the token is kept in the `[plugins.library] tokens` vault.
    Login {
        /// The server's name.
        name: String,
    },
    /// Take the HTTP servers your harnesses hold into the library, once, and
    /// remove them from the harnesses. A server with a secret in its header is
    /// listed with what to do, never copied.
    Import {
        /// Only these; all when none.
        names: Vec<String>,
        /// Skip the question.
        #[arg(long)]
        yes: bool,
    },
    /// The library's servers: each one's URL, state and who gets it.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

fn mcp_line(server: &McpRow) -> String {
    let login = if server.oauth { "  signed in" } else { "" };
    format!("{:<24} {}{login}", server.name, server.url)
}

/// A server's state, and what the owner does about it.
fn state_text(server: &McpRow) -> String {
    let name = &server.name;
    match server.state {
        McpState::Ok => "ok".to_owned(),
        McpState::NeedsSignIn => format!("needs sign-in: `vendetta mcp login {name}`"),
        McpState::Refused => refused_text(server),
        McpState::NeedsConfirm => "waits for you: `vendetta secret confirm`".to_owned(),
        McpState::Failed => "couldn't start: the tools plugin's log says why".to_owned(),
        McpState::Unknown => "state unknown".to_owned(),
    }
}

/// What to do about each secret the server was sent, any of which it may have refused.
fn refused_text(server: &McpRow) -> String {
    let mut sent = Vec::new();
    if server
        .headers
        .values()
        .any(|value| !crate::mcp::references_in(value).is_empty())
    {
        sent.push("the secret its header names");
    }
    if crate::mcp::url_keyed(&server.url) {
        sent.push("the key in its URL");
    }
    let login = format!("`vendetta mcp login {}`", server.name);
    if sent.is_empty() {
        return format!("token refused: {login}");
    }
    let check = format!("token refused: check {}", sent.join(" and "));
    // A header of the owner's own `Authorization` is sent instead of the sign-in.
    let own = server
        .headers
        .keys()
        .any(|header| header.eq_ignore_ascii_case("authorization"));
    if own {
        check
    } else {
        format!("{check}, or {login}")
    }
}

/// `mcp list`: a line per server, then why states are unknown when some are.
fn listing_lines(listing: &McpListing) -> Vec<String> {
    let mut lines: Vec<String> = listing
        .servers
        .iter()
        .map(|server| {
            format!(
                "{}  {}  {}",
                mcp_line(server),
                state_text(server),
                gets_text(&server.gets)
            )
        })
        .collect();
    if let Some(why) = &listing.unavailable {
        lines.push(format!("No server's state is known. {why}"));
    } else if listing
        .servers
        .iter()
        .any(|server| server.state == McpState::Unknown)
    {
        lines.push("A server's state is known once an agent's session has used it.".to_owned());
    }
    lines
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReferenceState {
    Pending,
    Confirmed,
}

fn reference_state(
    server: &str,
    reference: &str,
    policy: Option<&vendetta_protocol::secrets::PolicyView>,
) -> ReferenceState {
    let Some(view) = policy else {
        return ReferenceState::Pending;
    };
    let Some(pending) = &view.config_pending else {
        return ReferenceState::Confirmed;
    };
    let owner = format!("mcp:{server}");
    let parsed = vendetta_credentials::SecretRef::parse(reference).ok();
    let found = pending.references.iter().find(|entry| {
        entry.path.len() == 2
            && entry.path[0] == "references"
            && entry.path[1] == owner
            && parsed
                .as_ref()
                .is_some_and(|secret| entry.reference == *secret)
    });
    match found {
        Some(entry) if !entry.new => ReferenceState::Confirmed,
        Some(_) | None => ReferenceState::Pending,
    }
}

/// Formats each header's (and optional client secret's) reference state for
/// `server`, returning the lines to print and whether any reference is pending.
fn mcp_reference_lines(
    server: &str,
    headers: &std::collections::BTreeMap<String, String>,
    client_secret: Option<&str>,
    policy: Option<&vendetta_protocol::secrets::PolicyView>,
) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    let mut any_pending = false;
    let format_ref = |label: &str, reference: &str| match reference_state(server, reference, policy)
    {
        ReferenceState::Pending => (
            format!(
                "  {server}  {label}: {reference} (pending: confirm with `vendetta secret confirm`)"
            ),
            true,
        ),
        ReferenceState::Confirmed => (
            format!("  {server}  {label}: {reference} (already confirmed)"),
            false,
        ),
    };
    for (header, value) in headers {
        let refs = crate::mcp::references_in(value);
        if refs.is_empty() {
            lines.push(format!("  {server}  {header}: not a secret"));
        } else {
            for reference in refs {
                let (line, pending) = format_ref(header, reference);
                any_pending |= pending;
                lines.push(line);
            }
        }
    }
    if let Some(secret) = client_secret {
        let refs = crate::mcp::references_in(secret);
        if refs.is_empty() {
            let (line, pending) = format_ref("--client-secret", secret);
            any_pending |= pending;
            lines.push(line);
        } else {
            for reference in refs {
                let (line, pending) = format_ref("--client-secret", reference);
                any_pending |= pending;
                lines.push(line);
            }
        }
    }
    (lines, any_pending)
}

pub fn run_mcp(command: McpCommand) -> Result<()> {
    match command {
        McpCommand::Add {
            name,
            url,
            headers,
            oauth,
            client_id,
            client_secret,
            caller,
        } => {
            let headers = headers
                .iter()
                .map(|text| {
                    let (name, value) = text
                        .split_once('=')
                        .with_context(|| format!("{text}: --header takes NAME=REFERENCE"))?;
                    Ok((name.to_owned(), value.to_owned()))
                })
                .collect::<Result<std::collections::BTreeMap<_, _>>>()?;
            let has_references = headers
                .values()
                .chain(client_secret.iter())
                .any(|value| !crate::mcp::references_in(value).is_empty());
            let client = worker()?;
            let added = client.request(&McpAdd {
                name: name.clone(),
                url,
                headers: headers.clone(),
                client_id,
                client_secret: client_secret.clone(),
                caller,
            })?;
            println!("Added {}", mcp_line(&added));
            if oauth {
                println!("Sign in: `vendetta mcp login {name}`");
            }
            let policy = if has_references {
                client
                    .call(
                        vendetta_protocol::secrets::SECRET_POLICY,
                        serde_json::json!({}),
                    )
                    .ok()
                    .and_then(|value| serde_json::from_value(value).ok())
            } else {
                None
            };
            let (lines, any_pending) =
                mcp_reference_lines(&name, &headers, client_secret.as_deref(), policy.as_ref());
            for line in lines {
                println!("{line}");
            }
            if any_pending {
                // Its references wait for the owner's word, like the config's.
                use std::io::IsTerminal;
                if std::io::stdin().is_terminal() {
                    let status = std::process::Command::new(std::env::current_exe()?)
                        .args(["secret", "confirm"])
                        .status()?;
                    anyhow::ensure!(status.success(), "`vendetta secret confirm` did not finish");
                }
            }
        }
        McpCommand::Remove { name } => {
            worker()?.request(&McpRemove { name: name.clone() })?;
            println!("Removed {name}");
        }
        McpCommand::Import { names, yes } => import_servers(names, yes)?,
        McpCommand::Login { name } => {
            use std::io::{BufRead, BufReader, Write};
            let client = worker()?;
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            let redirect = format!(
                "http://127.0.0.1:{}/callback",
                listener.local_addr()?.port()
            );
            let started = client.request_timeout(
                &McpLoginBegin {
                    name: name.clone(),
                    redirect,
                },
                FETCH_TIME,
            )?;
            anyhow::ensure!(
                started.url.bytes().all(|byte| byte.is_ascii_graphic()),
                "The sign-in address holds a space or a control character; refused"
            );
            println!("Open this address to sign in to {name}:\n{}", started.url);
            if opens(&started.url) {
                let _ = std::process::Command::new("xdg-open")
                    .arg(&started.url)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
            let expected = query_value(&started.url, "state");
            anyhow::ensure!(expected.is_some(), "The sign-in address names no state");
            let deadline = std::time::Instant::now() + Duration::from_secs(5 * 60);
            let (code, state) = loop {
                anyhow::ensure!(
                    std::time::Instant::now() < deadline,
                    "The sign-in timed out"
                );
                listener.set_nonblocking(true)?;
                let Ok((stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                stream.set_nonblocking(false)?;
                stream.set_read_timeout(Some(Duration::from_secs(10)))?;
                let mut line = String::new();
                if std::io::Read::take(BufReader::new(&stream), 8192)
                    .read_line(&mut line)
                    .is_err()
                {
                    continue;
                }
                let target = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                let mut stream = stream;
                // Only the browser's way back from this sign-in, by its state.
                let (Some(code), Some(state)) = (
                    query_value(&target, "code"),
                    query_value(&target, "state").filter(|state| Some(state) == expected.as_ref()),
                ) else {
                    let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                    continue;
                };
                let page = "Signed in. You can close this tab.";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
                    page.len()
                );
                break (code, state);
            };
            let done = client.request_timeout(
                &McpLoginFinish {
                    session: started.session,
                    code,
                    state,
                },
                FETCH_TIME,
            )?;
            println!("Signed in to {}", done.name);
        }
        McpCommand::List { json } => {
            let listing = worker()?.request(&McpList {})?;
            if json {
                println!("{}", serde_json::to_string_pretty(&listing)?);
            } else if listing.servers.is_empty() {
                println!("No MCP servers: `vendetta mcp add NAME URL`");
            } else {
                for line in listing_lines(&listing) {
                    println!("{line}");
                }
            }
        }
    }
    Ok(())
}

/// A query value with its percent escapes decoded.
fn decode(text: &str) -> String {
    let hex = |byte: u8| (byte as char).to_digit(16).map(|digit| digit as u8);
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                match (
                    bytes.get(at + 1).and_then(|b| hex(*b)),
                    bytes.get(at + 2).and_then(|b| hex(*b)),
                ) {
                    (Some(high), Some(low)) => {
                        out.push(high << 4 | low);
                        at += 3;
                    }
                    _ => {
                        out.push(b'%');
                        at += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                at += 1;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The value of `key` in a URL's query, decoded.
fn query_value(url: &str, key: &str) -> Option<String> {
    let query = url.split_once('?')?.1.split('#').next()?;
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(name, _)| *name == key)
        .map(|(_, value)| decode(value))
}

/// Whether a sign-in address is opened in the browser: https alone, so no
/// other scheme reaches `xdg-open`.
fn opens(url: &str) -> bool {
    url.starts_with("https://") && url.bytes().all(|byte| byte.is_ascii_graphic())
}

#[cfg(test)]
mod state_tests {
    use super::*;

    fn row(state: McpState) -> McpRow {
        McpRow {
            name: "shop".into(),
            url: "https://mcp.example.com/mcp".into(),
            oauth: true,
            state,
            ..McpRow::default()
        }
    }

    #[test]
    fn a_line_says_the_state_and_what_to_do() {
        for (state, says) in [
            (McpState::Ok, "  ok  "),
            (
                McpState::NeedsSignIn,
                "needs sign-in: `vendetta mcp login shop`",
            ),
            (
                McpState::Refused,
                "token refused: `vendetta mcp login shop`",
            ),
            (McpState::NeedsConfirm, "`vendetta secret confirm`"),
            (McpState::Failed, "couldn't start"),
            (McpState::Unknown, "state unknown"),
        ] {
            let listing = McpListing {
                servers: vec![row(state)],
                ..McpListing::default()
            };
            let lines = listing_lines(&listing);
            assert!(lines[0].contains(says), "{lines:?}");
            assert_eq!(lines.len() > 1, state == McpState::Unknown, "{lines:?}");
        }
        // A header of the owner's is what was refused, not the sign-in.
        let mut keyed = row(McpState::Refused);
        keyed
            .headers
            .insert("authorization".into(), "local://Library/shop/key".into());
        assert_eq!(
            state_text(&keyed),
            "token refused: check the secret its header names"
        );
        // One that never signed in and has a key in its URL, as a listing shows it.
        let mut url = row(McpState::Refused);
        url.oauth = false;
        url.url = "https://mcp.example.com/mcp?api_key=…".into();
        assert_eq!(
            state_text(&url),
            "token refused: check the key in its URL, or `vendetta mcp login shop`"
        );
    }

    #[test]
    fn a_listing_with_no_tools_plugin_says_why_nothing_is_known() {
        let listing = McpListing {
            servers: vec![row(McpState::Unknown)],
            unavailable: Some("The tools plugin is not running".into()),
            ..McpListing::default()
        };
        assert_eq!(
            listing_lines(&listing)[1],
            "No server's state is known. The tools plugin is not running"
        );
    }
}

#[cfg(test)]
mod decode_tests {
    #[test]
    fn escapes_decode_and_odd_bytes_never_panic() {
        assert_eq!(super::decode("a%20b+c%41"), "a b cA");
        assert_eq!(super::decode("%é%"), "%é%");
        assert_eq!(super::decode("%4"), "%4");
        assert_eq!(
            super::query_value("http://x/cb?code=c%2F1&state=s1#f", "state").as_deref(),
            Some("s1")
        );
        assert_eq!(super::query_value("http://x/cb", "state"), None);
    }
}

#[cfg(test)]
mod opens_tests {
    #[test]
    fn only_an_https_sign_in_address_is_opened() {
        assert!(super::opens("https://auth.example.com/authorize?x=1"));
        for url in [
            "http://auth.example.com/authorize",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://a b",
            "https://a\n",
        ] {
            assert!(!super::opens(url), "{url}");
        }
    }
}

#[cfg(test)]
mod mcp_reference_tests {
    use super::mcp_reference_lines;
    use std::collections::BTreeMap;
    use vendetta_credentials::SecretRef;
    use vendetta_protocol::secrets::{ConfigReference, PendingConfig, Policy, PolicyView};

    fn policy_with(entries: Vec<(&str, &str, bool)>) -> PolicyView {
        let references: Vec<ConfigReference> = entries
            .into_iter()
            .map(|(server, reference, new)| ConfigReference {
                plugin: "library".to_owned(),
                path: vec!["references".to_owned(), format!("mcp:{server}")],
                reference: SecretRef::parse(reference).unwrap(),
                command: Vec::new(),
                new,
            })
            .collect();
        let any_new = references.iter().any(|entry| entry.new);
        PolicyView {
            effective: Policy::default(),
            config: Policy::default(),
            app: Policy::default(),
            config_pending: any_new.then(|| PendingConfig {
                hash: "deadbeef".to_owned(),
                policy: Policy::default(),
                references,
                providers: Vec::new(),
            }),
        }
    }

    #[test]
    fn reports_pending_confirmed_and_not_a_secret_per_server() {
        let mut headers = BTreeMap::new();
        headers.insert(
            "Authorization".to_owned(),
            "Bearer {pass://Vault/Brave}".to_owned(),
        );
        headers.insert("Accept".to_owned(), "application/json".to_owned());

        // Pending (even when another server `gateway` is also pending).
        let pending_policy = policy_with(vec![
            ("gateway", "pass://Vault/Gateway", true),
            ("brave", "pass://Vault/Brave", true),
        ]);
        let (lines, any_pending) =
            mcp_reference_lines("brave", &headers, None, Some(&pending_policy));
        assert!(any_pending);
        assert_eq!(lines.len(), 2);
        assert!(
            lines[0].contains("brave") && lines[0].contains("not a secret"),
            "{lines:?}"
        );
        assert!(
            lines[1].contains("brave")
                && lines[1].contains("pass://Vault/Brave")
                && lines[1].contains("pending")
                && lines[1].contains("vendetta secret confirm"),
            "{lines:?}"
        );
        assert!(!lines.iter().any(|l| l.contains("gateway")), "{lines:?}");

        // Already confirmed while another server `gateway` is still pending.
        let confirmed_with_other_pending = policy_with(vec![
            ("gateway", "pass://Vault/Gateway", true),
            ("brave", "pass://Vault/Brave", false),
        ]);
        let (lines, any_pending) =
            mcp_reference_lines("brave", &headers, None, Some(&confirmed_with_other_pending));
        assert!(!any_pending);
        assert!(
            lines[1].contains("brave")
                && lines[1].contains("pass://Vault/Brave")
                && lines[1].contains("already confirmed"),
            "{lines:?}"
        );
        assert!(!lines.iter().any(|l| l.contains("gateway")), "{lines:?}");

        // Already confirmed when nothing at all is pending (`config_pending: None`).
        let none_pending = policy_with(vec![("brave", "pass://Vault/Brave", false)]);
        let (lines, any_pending) =
            mcp_reference_lines("brave", &headers, None, Some(&none_pending));
        assert!(!any_pending);
        assert!(lines[1].contains("already confirmed"), "{lines:?}");
    }
}
