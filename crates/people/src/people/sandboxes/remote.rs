//! `vendetta sandbox … --person PERSON` and `--at WORKER`: the sandbox and
//! container project commands in another person's Vendetta, for the admin, or
//! on another worker of the fleet, for its owner. They go through this
//! worker, which has the other carry them out; jobs there are followed here,
//! step by step.

use super::cli::{Command, Of, ProjectCommand};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Runs `command` through the worker when it names a person or a worker.
pub fn command(command: &Command) -> Option<Result<()>> {
    if let Command::Runtimes { at: at @ Some(_) } = command {
        let of = Of {
            person: None,
            at: at.clone(),
        };
        return Some(call_and_follow(&of, "sandbox_runtimes", json!({})));
    }
    let (of, method, args) = match command {
        Command::Start { name, of } => (of, "sandbox_start", json!({"name": name})),
        Command::Stop { name, of } => (of, "sandbox_stop", json!({"name": name})),
        Command::Fetch { name, of } => (of, "sandbox_fetch", json!({"name": name})),
        Command::Update {
            name,
            reference,
            of,
        } => (
            of,
            "sandbox_update",
            json!({"name": name, "ref": reference}),
        ),
        Command::Recreate { name, stop, of } => {
            (of, "sandbox_recreate", json!({"name": name, "stop": stop}))
        }
        Command::Project { command } => match command {
            ProjectCommand::List { of } => (of, "sandbox_projects", json!({})),
            // Done here: tags are the owner's, on this worker's own projects.
            ProjectCommand::Set { .. } => return None,
            ProjectCommand::Add {
                name,
                existing,
                new,
                clone,
                make_git,
                memory,
                on_host,
                runtime,
                cpus,
                disk,
                of,
                ..
            } => {
                // Read only for another's: it is read again where it is made.
                of.other()?;
                let input = std::io::stdin().lock();
                let from = match from(existing.as_deref(), *new, clone.as_deref(), name, input) {
                    Ok(from) => from,
                    Err(error) => return Some(Err(error)),
                };
                (
                    of,
                    "sandbox_project_create",
                    json!({"from": from, "make_git": make_git, "memory": memory,
                           "host": on_host, "runtime": runtime,
                           "size": {"cpus": cpus, "disk": disk}}),
                )
            }
            ProjectCommand::Remove {
                name,
                delete_folder,
                plan,
                confirm,
                of,
                ..
            } => {
                of.other()?;
                return Some(remove(of, name, *delete_folder, *plan, confirm.as_deref()));
            }
        },
        _ => return None,
    };
    of.other()?;
    Some(call_and_follow(of, method, args))
}

/// What another's project is made from, as `sandbox_project_create` takes it;
/// `input` holds the URL of a `--clone -`.
fn from(
    existing: Option<&std::path::Path>,
    new: bool,
    clone: Option<&str>,
    name: &Option<String>,
    input: impl std::io::BufRead,
) -> Result<Value> {
    Ok(match (existing, new, clone) {
        (Some(folder), _, _) => json!({"existing": folder}),
        (_, true, _) => json!({"new": name}),
        (_, _, Some(url)) => json!({"clone": super::cli::clone_url(url, input)?, "name": name}),
        _ => json!({}),
    })
}

fn client() -> Result<vendetta_protocol_rt::Client> {
    vendetta_protocol_rt::worker("sandbox-cli")
}

/// `args` for the person or the worker `of` names.
fn with(of: &Of, mut args: Value) -> Value {
    match (&of.person, &of.at) {
        (Some(person), _) => args["person"] = json!(person),
        (None, Some(at)) => args["at"] = json!(at),
        (None, None) => {}
    }
    args
}

fn call_and_follow(of: &Of, method: &str, args: Value) -> Result<()> {
    let client = client()?;
    let result = client.call(method, with(of, args))?;
    match result.get("job") {
        Some(job) => follow(&client, job, of.at.as_deref()),
        None => {
            println!("{}", serde_json::to_string_pretty(&result)?);
            Ok(())
        }
    }
}

/// Prints a job's steps as they come, as the command would there: a person's
/// job is mirrored here, a worker's (`at`) is its own.
fn follow(client: &vendetta_protocol_rt::Client, job: &Value, at: Option<&str>) -> Result<()> {
    let id = job["id"].as_str().context("A job without an id")?;
    let target = job["target"].as_str().unwrap_or_default().to_owned();
    let deadline = Instant::now() + Duration::from_secs(2 * 60 * 60);
    let mut shown: Option<String> = None;
    loop {
        let jobs = client.call("jobs", json!({"at": at}))?;
        let current = jobs["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["id"] == id)
            .cloned()
            .context("The job is gone: its worker restarted")?;
        let step = current["step"].as_str().map(str::to_owned);
        if step.is_some() && step != shown {
            println!("== {target}: {}", step.as_deref().unwrap_or_default());
            shown = step;
        }
        match current["state"].as_str() {
            Some("done") => return Ok(()),
            Some("failed") => bail!("{}", current["error"].as_str().unwrap_or("The job failed")),
            _ => {}
        }
        ensure!(Instant::now() < deadline, "The job did not end");
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn remove(
    of: &Of,
    name: &str,
    delete_folder: bool,
    plan_only: bool,
    confirm: Option<&str>,
) -> Result<()> {
    let client = client()?;
    let plan = client.call(
        "sandbox_project_remove_plan",
        with(of, json!({"name": name, "delete_folder": delete_folder})),
    )?;
    if plan_only {
        println!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    println!(
        "Removing {}'s sandbox project {name}:",
        of.other().unwrap_or_default()
    );
    let warnings: Vec<&str> = plan["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|warning| warning.as_str())
        .collect();
    for line in plan["lines"].as_array().into_iter().flatten() {
        let line = line.as_str().unwrap_or_default();
        if !warnings.contains(&line) {
            println!("  {line}");
        }
    }
    for warning in &warnings {
        println!("Warning: {warning}");
    }
    ensure!(
        confirm == Some(name),
        "Confirm with --confirm {name} once the plan above is right"
    );
    let result = client.call(
        "sandbox_project_remove",
        with(of, json!({"plan": plan["plan"]})),
    )?;
    follow(
        &client,
        result.get("job").context("No job")?,
        of.at.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_persons_clone_url_is_read_from_stdin_for_a_dash_alone() {
        let name = Some("shop".to_owned());
        let from =
            |clone: &str, input: &str| from(None, false, Some(clone), &name, input.as_bytes());
        let url = "https://me:pw@h.dev/o/shop";
        assert_eq!(
            from("-", &format!("{url}\n")).unwrap(),
            json!({"clone": url, "name": "shop"})
        );
        assert_eq!(from(url, "unread").unwrap()["clone"], url);
        assert!(from("-", "").is_err());
    }
}
