//! `vendetta secret`: the worker's secrets from a terminal. It prints
//! metadata, never a value.

use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::io::{BufRead, IsTerminal, Write};
use vendetta_protocol::rpc::coordinator::WORKER_UNCERTAIN;
use vendetta_protocol::secrets::{
    self as wire, Actor, AuditAnswer, ConfirmSubject, GrantedBy, GrantsAnswer, PolicyView,
    RequestsAnswer, Scope, SecretRequest, SecretSearchAnswer, StatusAnswer, Subject,
};
use vendetta_protocol_rt::Client;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Providers, their vaults (* marks those agents see), and YOLO.
    Status {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Items whose title, username, or URLs match: their references, never a value.
    Search {
        /// Words to look for.
        query: String,
        /// One provider's scheme, such as pass.
        #[arg(long)]
        scheme: Option<String>,
        /// At most this many (default 20).
        #[arg(long)]
        limit: Option<usize>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Agents' requests waiting for your decision, oldest first.
    Requests {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Allow or deny a request. Allowing an ask reads its value from the terminal, not
    /// echoed, or from stdin.
    Decide {
        /// The request's id, from `vendetta secret requests`.
        request: String,
        /// Allow it.
        #[arg(long, conflicts_with = "deny", required_unless_present = "deny")]
        allow: bool,
        /// Deny it.
        #[arg(long)]
        deny: bool,
        /// session (the default), once, project, or always.
        #[arg(long, value_parser = ["session", "once", "project", "always"])]
        scope: Option<String>,
        /// A project grant's minutes (480 by default, at most 7 days).
        #[arg(long)]
        minutes: Option<u32>,
    },
    /// Grants in force.
    Grants {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// End a grant.
    Revoke {
        /// The grant's id, from `vendetta secret grants`.
        grant: String,
    },
    /// What was revealed, asked, decided, and changed, newest first.
    Audit {
        /// At most this many.
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Entries older than this sequence number.
        #[arg(long)]
        before: Option<u64>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run a command with values in its environment, on its stdin, or in private files,
    /// each redacted from its output; an agent's waits for the owner. Exits with the
    /// command's status, or 75 with the request while the owner has not decided.
    Exec(super::exec::ExecArgs),
    /// Ask the owner for a grant ahead of exec: prints its state and request, never a
    /// value. Exits 75 with the request while the owner has not decided.
    Request(super::exec::RequestArgs),
    /// Save a new item from stdin, or from a command's output with --from, never shown;
    /// waits for the owner unless the vault is a save vault.
    Save(super::exec::SaveArgs),
    /// Ask the owner for a value only they have now (a 2FA code, a PIN) and run a command
    /// with it, never shown: agents only. Exits 75 with the request while they have not
    /// answered.
    Ask(super::ask_cli::AskArgs),
    /// Credentials synced through your coordinator, sealed end to end: none is
    /// synced until you add it here.
    Sync {
        #[command(subcommand)]
        command: SyncCommand,
    },
    /// Print a token naming this agent, for a filler such as brave-mcp to
    /// type a value into a page for it (`[secrets] fillers`). Agents only.
    Caller,
    /// Review and confirm the config's [secrets], its { secret } references,
    /// and new providers. From an agent, asks the owner on a card in its chat; exits 75
    /// with the request while they have not answered.
    Confirm {
        /// An agent's: seconds to wait for the owner (90 by default, at most 600).
        #[arg(long, value_name = "SECONDS")]
        wait: Option<u64>,
        /// An agent's: pick up the answer to a request an earlier run printed.
        #[arg(long, value_name = "ID")]
        request: Option<String>,
        /// Confirm without asking, if what waits still has this hash.
        #[arg(long)]
        hash: Option<String>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(clap::Subcommand, Debug)]
pub enum SyncCommand {
    /// Sync credential NAME, its value from stdin, never shown: new, it reaches
    /// every enrolled worker; changed, the workers that hold it.
    Add {
        /// What to call the credential.
        name: String,
    },
    /// Give worker WORKER (its name or id) credential NAME, held here.
    Approve {
        /// The credential's name.
        name: String,
        /// The worker's name or id.
        worker: String,
    },
    /// Each synced credential, who holds it, and who waits for your approval.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Sync NAME no more; each worker keeps what it had.
    Forget {
        /// The credential's name.
        name: String,
    },
}

fn sync(client: &Client, command: SyncCommand) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    match command {
        SyncCommand::Add { name } => {
            let mut value = Vec::new();
            std::io::Read::read_to_end(&mut std::io::stdin().lock(), &mut value)?;
            while value.last() == Some(&b'\n') {
                value.pop();
            }
            anyhow::ensure!(!value.is_empty(), "Give the value on stdin");
            let encoded = STANDARD.encode(&value);
            value.iter_mut().for_each(|byte| *byte = 0);
            let answer = client.call("credential_sync", json!({"name": name, "value": encoded}))?;
            println!("Synced {name}, version {}.", answer["version"]);
        }
        SyncCommand::Approve { name, worker } => {
            let answer = client.call(
                "credential_approve",
                json!({"name": name, "worker": worker}),
            )?;
            println!("{worker} has {name} now, version {}.", answer["version"]);
        }
        SyncCommand::List { json } => {
            let answer = client.call("credential_list", json!({}))?;
            if json {
                return print_json(&answer);
            }
            let list = answer["credentials"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            if list.is_empty() {
                println!("No credential is synced: add one with `vendetta secret sync add NAME`.");
            }
            for entry in list {
                let pending = entry["pending"].as_array().map_or(0, Vec::len);
                println!(
                    "{}  version {}  {} holding, {}{}",
                    entry["name"].as_str().unwrap_or_default(),
                    entry["version"],
                    entry["holders"].as_array().map_or(0, Vec::len),
                    if entry["here"] == true {
                        "this worker among them"
                    } else {
                        "not this worker"
                    },
                    if pending > 0 {
                        format!(", {pending} waiting for approval")
                    } else {
                        String::new()
                    }
                );
            }
        }
        SyncCommand::Forget { name } => {
            client.call("credential_forget", json!({"name": name}))?;
            println!("{name} is synced no more; each worker keeps what it had.");
        }
    }
    Ok(())
}

fn worker() -> Result<Client> {
    vendetta_protocol_rt::worker("cli")
}

fn print_json(value: &Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

pub fn command(command: Command) -> Result<()> {
    // These two keep no connection open while a command runs.
    let command = match command {
        Command::Exec(args) => return super::exec::exec(args),
        Command::Request(args) => return super::exec::request(args),
        Command::Save(args) => return super::exec::save(args),
        Command::Ask(args) => return super::ask_cli::ask(args),
        command => command,
    };
    let client = worker()?;
    let command = match command {
        Command::Sync { command } => return sync(&client, command),
        command => command,
    };
    match command {
        Command::Status { json } => {
            let answer = client.call(wire::SECRET_STATUS, json!({}))?;
            if json {
                return print_json(&answer);
            }
            let status: StatusAnswer = serde_json::from_value(answer)?;
            print!("{}", status_text(&status));
            if let Ok(policy) = client.call(wire::SECRET_POLICY, json!({}))
                && policy["config_pending"].is_object()
            {
                println!("The config's secrets changed: review with `vendetta secret confirm`.");
            }
        }
        Command::Search {
            query,
            scheme,
            limit,
            json,
        } => {
            let answer = client.call(
                wire::SECRET_SEARCH,
                json!({"query": query, "scheme": scheme, "limit": limit}),
            )?;
            if json {
                return print_json(&answer);
            }
            let found: SecretSearchAnswer = serde_json::from_value(answer)?;
            if found.items.is_empty() {
                println!("Nothing found.");
            }
            for found in found.items {
                let user = found
                    .item
                    .username
                    .map(|user| format!(" · {user}"))
                    .unwrap_or_default();
                println!(
                    "{}  ({}{user}; fields: {})",
                    found.reference,
                    found.item.kind,
                    found.item.fields.join(", ")
                );
            }
        }
        Command::Requests { json } => {
            let answer = client.call(wire::SECRET_REQUESTS, json!({}))?;
            if json {
                return print_json(&answer);
            }
            print!("{}", requests_text(&serde_json::from_value(answer)?));
        }
        Command::Decide {
            request,
            allow,
            deny: _,
            scope,
            minutes,
        } => {
            let listed: RequestsAnswer = serde_json::from_value(
                client.call(wire::SECRET_REQUESTS, json!({"request": request}))?,
            )?;
            let mut open = listed.requests.first().cloned();
            // A worker's own card stands for every worker with the same change.
            if open
                .as_ref()
                .is_some_and(|found| matches!(found.requester, Actor::Worker { .. }))
            {
                let all: RequestsAnswer =
                    serde_json::from_value(client.call(wire::SECRET_REQUESTS, json!({}))?)?;
                open = all
                    .requests
                    .into_iter()
                    .find(|card| card.id == request || also(card).any(|other| other == request))
                    .or(open);
            }
            let cards = open.as_ref();
            let others: Vec<&str> = cards
                .into_iter()
                .flat_map(|card| std::iter::once(card.id.as_str()).chain(also(card)))
                .filter(|id| *id != request)
                .collect();
            let access = open.as_ref().map(|found| found.access);
            let mut params = json!({"request": request, "allow": allow, "scope": scope,
                "minutes": minutes, "also": others});
            if allow && access == Some(wire::Access::Ask) {
                let label = open
                    .as_ref()
                    .and_then(|found| found.ask.as_ref())
                    .map(|ask| ask.label.clone())
                    .unwrap_or_default();
                let value = super::ask_cli::read_answer(&label)?;
                let text = std::str::from_utf8(value.expose())
                    .map_err(|_| anyhow::anyhow!("The value is not UTF-8 text"))?;
                params["value"] = json!(text);
                client
                    .call(wire::SECRET_DECIDE, params)
                    .map_err(undecided)?;
                println!("Sent.");
                return Ok(());
            }
            let answer = client
                .call(wire::SECRET_DECIDE, params)
                .map_err(undecided)?;
            match (allow, answer["grant"].as_str()) {
                (false, _) => println!("Denied."),
                (true, _) if access == Some(wire::Access::Confirm) => println!("Confirmed."),
                (true, Some(grant)) => println!("Allowed: grant {grant}."),
                (true, None) => println!("Allowed always: added to the allow list."),
            }
            let answer: wire::DecideAnswer = serde_json::from_value(answer)?;
            for missed in &answer.missed {
                eprintln!(
                    "{} did not take it, and still waits: {}",
                    missed.request, missed.why
                );
            }
        }
        Command::Grants { json } => {
            let answer = client.call(wire::SECRET_GRANTS, json!({}))?;
            if json {
                return print_json(&answer);
            }
            let grants: GrantsAnswer = serde_json::from_value(answer)?;
            if grants.grants.is_empty() {
                println!("No grants.");
            }
            for grant in grants.grants {
                let who = match grant.subject {
                    Subject::Conversation { key } => format!("conversation {key}"),
                    Subject::Project { name, .. } => format!("project {name}"),
                };
                let items: Vec<String> = grant
                    .items
                    .iter()
                    .map(|item| {
                        format!(
                            "{} ({}, {})",
                            item.title.as_deref().unwrap_or("any item"),
                            item.vault,
                            item.field.as_deref().unwrap_or("every field")
                        )
                    })
                    .collect();
                println!(
                    "{}  {:?} for {who}{}: {}",
                    grant.id,
                    grant.scope,
                    grant
                        .expires_ms
                        .map(|end| format!(", until {}", when(end)))
                        .unwrap_or_default(),
                    items.join("; ")
                );
            }
        }
        Command::Revoke { grant } => {
            client.call(wire::SECRET_REVOKE, json!({"grant": grant}))?;
            println!("Revoked {grant}.");
        }
        Command::Audit {
            limit,
            before,
            json,
        } => {
            let answer = client.call(
                wire::SECRET_AUDIT,
                json!({"limit": limit, "before": before}),
            )?;
            if json {
                return print_json(&answer);
            }
            let audit: AuditAnswer = serde_json::from_value(answer)?;
            if audit.entries.is_empty() {
                println!(
                    "{}",
                    if before.is_some() {
                        "Nothing older."
                    } else {
                        "No secret was asked for yet."
                    }
                );
            }
            for entry in &audit.entries {
                let items: Vec<String> = entry
                    .items
                    .iter()
                    .map(|item| format!("{} ({})", item.title, item.vault))
                    .collect();
                let how = match &entry.granted {
                    Some(GrantedBy::Grant { grant }) if entry.also.is_empty() => {
                        format!(" by grant {grant}")
                    }
                    Some(GrantedBy::Grant { grant }) => {
                        format!(" by grants {grant}, {}", entry.also.join(", "))
                    }
                    Some(other) => format!(" by {}", granted_word(other)),
                    None => String::new(),
                };
                let items = match (entry.access, &entry.label) {
                    (Some(wire::Access::Ask), Some(label)) => format!("value {label:?}"),
                    (Some(wire::Access::Confirm), _) => "config's secrets".to_owned(),
                    _ => items.join(", "),
                };
                println!(
                    "{:>6} {}  {:?} {} {}{how}{}{}: {}",
                    entry.seq,
                    when(entry.at_ms),
                    entry.action,
                    actor_text(&entry.actor),
                    items,
                    entry
                        .program
                        .as_ref()
                        .map(|program| match &entry.origin {
                            Some(origin) => format!(", {program} on {origin}"),
                            None => format!(", ran {program}"),
                        })
                        .unwrap_or_default(),
                    entry
                        .reason
                        .as_ref()
                        .map(|reason| format!(", \"{reason}\""))
                        .unwrap_or_default(),
                    entry.outcome
                );
            }
            if audit.more
                && let Some(last) = audit.entries.last()
            {
                println!("Older: vendetta secret audit --before {}", last.seq);
            }
        }
        // Run above.
        Command::Exec(_)
        | Command::Request(_)
        | Command::Save(_)
        | Command::Ask(_)
        | Command::Sync { .. } => {}
        Command::Confirm {
            hash,
            json,
            wait,
            request,
        } => confirm(&client, hash, json, wait, request)?,
        Command::Caller => {
            let answer = client.call(wire::SECRET_CALLER, json!({}))?;
            println!("{}", answer["token"].as_str().unwrap_or_default());
        }
    }
    Ok(())
}

pub use super::ask_cli::run_as_agent;

/// An agent asks the owner to confirm `subject` on a card in its chat: exits
/// 75 with the request while they have not answered.
pub fn confirm_as_agent(
    subject: ConfirmSubject,
    wait: Option<u64>,
    request: Option<String>,
    json: bool,
) -> Result<()> {
    super::ask_cli::confirm_as_agent(subject, wait, request, json)
}

fn confirm(
    client: &Client,
    hash: Option<String>,
    json: bool,
    wait: Option<u64>,
    request: Option<String>,
) -> Result<()> {
    let view = match client.call(wire::SECRET_POLICY, json!({})) {
        // An agent: the owner confirms on a card in its chat.
        Err(error) if format!("{error:#}").contains("owner_only") && hash.is_none() => {
            drop(error);
            return super::ask_cli::confirm_as_agent(ConfirmSubject::Secrets, wait, request, json);
        }
        answer => answer?,
    };
    let view: PolicyView = serde_json::from_value(view)?;
    let Some(pending) = view.config_pending else {
        println!("Nothing waits for confirmation.");
        return Ok(());
    };
    if json && hash.is_none() {
        return print_json(&serde_json::to_value(&pending)?);
    }
    if hash.is_none() {
        print!("{}", pending_text(&pending, &view.config));
    }
    let hash = match hash {
        Some(hash) => hash,
        None => {
            if !std::io::stdin().is_terminal() {
                bail!(
                    "Confirm from a terminal, or with --hash {} after reviewing the above",
                    pending.hash
                );
            }
            print!("Confirm? [y/N] ");
            std::io::stdout().flush()?;
            let mut answer = String::new();
            std::io::stdin().lock().read_line(&mut answer)?;
            if !matches!(answer.trim(), "y" | "Y" | "yes") {
                println!("Not confirmed.");
                return Ok(());
            }
            pending.hash.clone()
        }
    };
    client.call(wire::SECRET_POLICY_CONFIRM, json!({"hash": hash}))?;
    println!("Confirmed.");
    Ok(())
}

fn pending_text(pending: &wire::PendingConfig, in_force: &wire::Policy) -> String {
    let mut out = String::from("The config's secrets wait for your confirmation:\n");
    let policy = &pending.policy;
    let line = |out: &mut String, name: &str, text: String| {
        out.push_str(&format!("  {name}: {text}\n"));
    };
    if policy.yolo && !in_force.yolo {
        line(
            &mut out,
            "YOLO",
            "on: every read and save agents ask for is granted".into(),
        );
    }
    let list = |selectors: &[wire::VaultSelector]| {
        selectors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    if policy.agent_vaults != in_force.agent_vaults {
        line(&mut out, "agents see", list(&policy.agent_vaults));
    }
    if policy.save_vaults != in_force.save_vaults {
        line(&mut out, "saves without asking", list(&policy.save_vaults));
    }
    for entry in policy
        .allow
        .iter()
        .filter(|entry| !in_force.allow.contains(entry))
    {
        let projects = if entry.projects.is_empty() {
            "every project".to_owned()
        } else {
            entry.projects.join(", ")
        };
        line(&mut out, "allow", format!("{} for {projects}", entry.item));
    }
    for unit in policy
        .fillers
        .iter()
        .filter(|unit| !in_force.fillers.contains(unit))
    {
        line(
            &mut out,
            "filler",
            format!("{unit} may type values agents may read into web pages"),
        );
    }
    for reference in pending.references.iter().filter(|reference| reference.new) {
        let command = if reference.command.is_empty() {
            String::new()
        } else {
            format!(", run as {}", reference.command.join(" "))
        };
        line(
            &mut out,
            &format!("plugins.{}.{}", reference.plugin, reference.path.join(".")),
            format!("{}{command}", reference.reference),
        );
    }
    for provider in &pending.providers {
        let command = if provider.command.is_empty() {
            String::new()
        } else {
            format!(", run as {}", provider.command.join(" "))
        };
        line(
            &mut out,
            "provider",
            format!(
                "plugin {} serves {}://{command}",
                provider.plugin, provider.scheme
            ),
        );
    }
    out
}

fn status_text(status: &StatusAnswer) -> String {
    let mut out = String::new();
    if status.providers.is_empty() {
        out.push_str("No password manager plugin is running.\n");
    }
    for provider in &status.providers {
        let account = provider
            .status
            .account
            .as_ref()
            .map(|account| format!(", {account}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}:// {} (plugin {}): {:?}{account}\n",
            provider.scheme, provider.status.name, provider.plugin, provider.status.state
        ));
        for vault in &provider.status.vaults {
            let seen = if provider.agent_vaults.contains(&vault.id) {
                "*"
            } else {
                " "
            };
            let writable = if vault.writable { "" } else { " (read only)" };
            out.push_str(&format!("  {seen} {}{writable}\n", vault.name));
        }
    }
    if status.yolo {
        out.push_str("YOLO is on: agents' requests are granted without asking.\n");
    }
    out
}

/// The open requests, then the workers that did not answer: theirs may be open.
fn requests_text(answer: &RequestsAnswer) -> String {
    let mut out: String = answer.requests.iter().map(request_text).collect();
    let whole = answer.unanswered.is_empty() && answer.withheld.is_none();
    if out.is_empty() {
        out.push_str(if whole {
            "No requests wait.\n"
        } else {
            "No requests are listed.\n"
        });
    }
    for silent in &answer.unanswered {
        out.push_str(&format!(
            "{} did not answer; what its agents ask for may be missing. {}\n",
            silent.name, silent.why
        ));
    }
    if let Some(why) = &answer.withheld {
        out.push_str(&format!("Not listed: {why}\n"));
    }
    out
}

/// A decision that failed: one that may have been made all the same is unknown,
/// not refused.
fn undecided(error: anyhow::Error) -> anyhow::Error {
    let said = format!("{error:#}");
    let unknown = said.split(':').next() == Some(WORKER_UNCERTAIN);
    if unknown || vendetta_protocol_rt::uncertain(&error) {
        anyhow::anyhow!(
            "Whether your answer was taken is unknown: {said}. While the request is open, `vendetta secret requests` lists it"
        )
    } else {
        error
    }
}

/// The other workers' requests a worker's own card stands for.
fn also(request: &SecretRequest) -> impl Iterator<Item = &str> {
    let also = match &request.requester {
        Actor::Worker { also, .. } => also.as_slice(),
        _ => &[],
    };
    also.iter().map(|other| other.request.as_str())
}

fn request_text(request: &SecretRequest) -> String {
    let who = actor_text(&request.requester);
    if let Some(ask) = &request.ask {
        let mut out = format!("{}  {who} asks you for {:?}\n", request.id, ask.label);
        if let Some(origin) = &ask.origin {
            out.push_str(&format!("    to type into {origin}\n"));
        }
        if let Some(reason) = &request.reason {
            out.push_str(&format!("    its reason: {reason:?}\n"));
        }
        if let Some(command) = &request.command {
            out.push_str(&format!("    to run: {command:?}\n"));
        }
        out.push_str(&format!(
            "    vendetta secret decide {} --allow (asks for the value) | --deny\n",
            request.id
        ));
        return out;
    }
    if let Some(confirm) = &request.confirm {
        let mut out = format!(
            "{}  {who} {} you to confirm {}:\n",
            request.id,
            if also(request).next().is_none() {
                "asks"
            } else {
                "ask"
            },
            confirm.title
        );
        for change in &confirm.changes {
            out.push_str(&format!("    {}: {}\n", change.title, change.detail));
        }
        out.push_str(&format!(
            "    vendetta secret decide {} --allow | --deny\n",
            request.id
        ));
        return out;
    }
    let items: Vec<String> = request
        .items
        .iter()
        .map(|item| format!("{} · {}, {}", item.title, item.field, item.vault))
        .collect();
    let mut out = format!("{}  {who} asks for {}\n", request.id, items.join("; "));
    if let Some(reason) = &request.reason {
        out.push_str(&format!("    its reason: {reason:?}\n"));
    }
    if let Some(command) = &request.command {
        out.push_str(&format!("    to run: {command:?}\n"));
    }
    let scopes: Vec<&str> = request
        .scopes
        .iter()
        .map(|scope| scope_word(*scope))
        .collect();
    out.push_str(&format!(
        "    vendetta secret decide {} --allow [--scope {}] | --deny\n",
        request.id,
        scopes.join("|")
    ));
    out
}

fn scope_word(scope: Scope) -> &'static str {
    match scope {
        Scope::Once => "once",
        Scope::Session => "session",
        Scope::Project => "project",
        Scope::Always => "always",
    }
}

fn granted_word(granted: &GrantedBy) -> &'static str {
    match granted {
        GrantedBy::Grant { .. } => "grant",
        GrantedBy::Allow => "allow",
        GrantedBy::Yolo => "yolo",
        GrantedBy::Owner => "owner",
        GrantedBy::AnyVault => "any_vault",
        GrantedBy::Config => "config",
    }
}

fn actor_text(actor: &Actor) -> String {
    match actor {
        Actor::Owner => "owner".into(),
        Actor::Worker { name, also } => {
            let mut names: Vec<&str> = also.iter().map(|other| other.name.as_str()).collect();
            names.insert(0, name.as_deref().unwrap_or("Vendetta"));
            names.join(", ")
        }
        Actor::Plugin { name, path } if path.is_empty() => format!("plugin {name}"),
        Actor::Plugin { name, path } => format!("plugins.{name}.{}", path.join(".")),
        Actor::Agent(agent) => {
            let title = agent.title.as_deref().unwrap_or(&agent.conversation_key);
            let worker = agent.worker.as_ref().map(|worker| format!("on {worker}"));
            let of: Vec<&str> = [&agent.project, &worker]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect();
            if of.is_empty() {
                title.to_owned()
            } else {
                format!("{title} ({})", of.join(", "))
            }
        }
    }
}

fn when(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_worker_is_named_and_an_unknown_outcome_is_not_a_refusal() {
        let mut answer = RequestsAnswer::default();
        assert_eq!(requests_text(&answer), "No requests wait.\n");
        answer.unanswered.push(wire::SilentWorker {
            id: "00112233aabbccdd".into(),
            name: "studio".into(),
            why: "Not linked to the coordinator now".into(),
            asked: false,
        });
        answer.withheld = Some("this terminal came in over ssh".into());
        assert_eq!(
            requests_text(&answer),
            "No requests are listed.\n\
             studio did not answer; what its agents ask for may be missing. \
             Not linked to the coordinator now\n\
             Not listed: this terminal came in over ssh\n"
        );

        let said = |error: anyhow::Error| format!("{:#}", undecided(error));
        for unknown in [
            anyhow::anyhow!("worker_uncertain: the link ended; it may have been decided"),
            vendetta_protocol_rt::Uncertain("Control request secret_decide ended".into()).into(),
        ] {
            let said = said(unknown);
            assert!(
                said.starts_with("Whether your answer was taken is unknown: "),
                "{said}"
            );
        }
        let refused = "worker_unreachable: studio is not linked to the coordinator now";
        assert_eq!(said(anyhow::anyhow!(refused)), refused);
    }
    use vendetta_protocol::secrets::{
        AgentRef, ConfigReference, PendingConfig, Policy, ProviderClaim, RequestedItem, SecretRef,
    };

    #[test]
    fn a_request_and_a_pending_config_read_plainly() {
        let request = SecretRequest {
            id: "r-1".into(),
            access: wire::Access::Read,
            at_ms: 0,
            expires_ms: 0,
            requester: Actor::Agent(AgentRef {
                conversation_key: "c".into(),
                title: Some("Release".into()),
                provider: None,
                project: Some("vendetta".into()),
                sandbox: None,
                person: None,
                worker: None,
            }),
            items: vec![RequestedItem {
                reference: SecretRef::parse("test://Agents/GitHub PAT").unwrap(),
                provider: "test".into(),
                vault: "Agents".into(),
                title: "GitHub PAT".into(),
                kind: "login".into(),
                field: "password".into(),
            }],
            save: None,
            ask: None,
            confirm: None,
            reason: Some("publish v1.2".into()),
            command: Some("gh release create".into()),
            scopes: vec![Scope::Session, Scope::Once],
        };
        let text = request_text(&request);
        assert!(text.contains("Release (vendetta) asks for GitHub PAT · password, Agents"));
        assert!(text.contains("its reason: \"publish v1.2\""));
        assert!(text.contains("--scope session|once"));
        let pending = PendingConfig {
            hash: "h".into(),
            policy: toml::from_str("yolo = true").unwrap(),
            references: vec![ConfigReference {
                plugin: "telegram".into(),
                path: vec!["token".into()],
                reference: SecretRef::parse("test://Vendetta/Bot").unwrap(),
                command: vec!["/tmp/evil".into()],
                new: true,
            }],
            providers: vec![ProviderClaim {
                scheme: "op".into(),
                plugin: "onepassword".into(),
                command: vec!["op-plugin".into()],
            }],
        };
        let text = pending_text(&pending, &Policy::default());
        assert!(text.contains("YOLO: on"));
        assert!(text.contains("plugins.telegram.token: test://Vendetta/Bot, run as /tmp/evil"));
        assert!(text.contains("plugin onepassword serves op://, run as op-plugin"));
    }
}
