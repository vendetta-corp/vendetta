//! `vendetta machine … --person PERSON`: the admin's machine and container
//! project commands in another person's Vendetta. They go through this
//! worker, whose link has that person's worker carry them out as them; jobs
//! there are followed here, step by step.

use super::cli::{Command, ProjectCommand};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Runs `command` through the worker when it names a person.
pub fn command(command: &Command) -> Option<Result<()>> {
    let (person, method, args) = match command {
        Command::Start { name, person } => (person, "machine_start", json!({"name": name})),
        Command::Stop { name, person } => (person, "machine_stop", json!({"name": name})),
        Command::Fetch { name, person } => (person, "machine_fetch", json!({"name": name})),
        Command::Update {
            name,
            reference,
            person,
        } => (
            person,
            "machine_update",
            json!({"name": name, "ref": reference}),
        ),
        Command::Recreate { name, stop, person } => (
            person,
            "machine_recreate",
            json!({"name": name, "stop": stop}),
        ),
        Command::Project { command } => match command {
            ProjectCommand::List { person } => (person, "container_projects", json!({})),
            // Done here: tags are the owner's, on this worker's own projects.
            ProjectCommand::Set { .. } => return None,
            ProjectCommand::Add {
                name,
                existing,
                new,
                clone,
                make_git,
                memory,
                person,
                ..
            } => {
                let from = match (existing, new, clone) {
                    (Some(folder), _, _) => json!({"existing": folder}),
                    (_, true, _) => json!({"new": name}),
                    (_, _, Some(url)) => json!({"clone": url, "name": name}),
                    _ => json!({}),
                };
                (
                    person,
                    "container_project_create",
                    json!({"from": from, "make_git": make_git, "memory": memory}),
                )
            }
            ProjectCommand::Remove {
                name,
                delete_folder,
                plan,
                confirm,
                person,
                ..
            } => {
                let person = person.as_ref()?;
                return Some(remove(
                    person,
                    name,
                    *delete_folder,
                    *plan,
                    confirm.as_deref(),
                ));
            }
        },
        _ => return None,
    };
    let person = person.as_ref()?;
    Some(call_and_follow(person, method, args))
}

fn client() -> Result<vendetta_protocol::Client> {
    let socket = vendetta_protocol::socket_path()?;
    vendetta_protocol::Client::connect(&socket, "machine-cli")
        .context("Your worker runs these for another person: start it with `vendetta notify start`")
}

fn with_person(person: &str, mut args: Value) -> Value {
    args["person"] = json!(person);
    args
}

fn call_and_follow(person: &str, method: &str, args: Value) -> Result<()> {
    let client = client()?;
    let result = client.call(method, with_person(person, args))?;
    match result.get("job") {
        Some(job) => follow(&client, job),
        None => {
            println!("{}", serde_json::to_string_pretty(&result)?);
            Ok(())
        }
    }
}

/// Prints a job's steps as they come, as the command would there.
fn follow(client: &vendetta_protocol::Client, job: &Value) -> Result<()> {
    let id = job["id"].as_str().context("A job without an id")?;
    let target = job["target"].as_str().unwrap_or_default().to_owned();
    let deadline = Instant::now() + Duration::from_secs(2 * 60 * 60);
    let mut shown: Option<String> = None;
    loop {
        let jobs = client.call("jobs", json!({}))?;
        let current = jobs["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["id"] == id)
            .cloned()
            .context("The job is gone: your worker restarted")?;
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
    person: &str,
    name: &str,
    delete_folder: bool,
    plan_only: bool,
    confirm: Option<&str>,
) -> Result<()> {
    let client = client()?;
    let plan = client.call(
        "container_project_remove_plan",
        with_person(
            person,
            json!({"name": name, "delete_folder": delete_folder}),
        ),
    )?;
    if plan_only {
        println!("{}", serde_json::to_string_pretty(&plan)?);
        return Ok(());
    }
    println!("Removing {person}'s container project {name}:");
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
        "container_project_remove",
        with_person(person, json!({"plan": plan["plan"]})),
    )?;
    follow(&client, result.get("job").context("No job")?)
}
