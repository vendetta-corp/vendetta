//! `vendetta host` and `vendetta vm`: the worker's host methods from a
//! terminal, each job followed step by step.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Make a host as a VM whose worker joins your coordinator, and wait
    /// until it links.
    Create {
        /// Its VM's, hostname's, and worker's name: a-z, 0-9, and '-'.
        name: String,
        /// vm (a full VM, which runs container sandboxes too) or microvm
        /// (agents only, starts in seconds).
        #[arg(long, default_value = "vm")]
        kind: String,
        /// vCPUs ([vms] cpus by default).
        #[arg(long)]
        cpus: Option<u32>,
        /// RAM, as 4g ([vms] memory by default).
        #[arg(long)]
        memory: Option<String>,
        /// The OS disk, thin, as 40G ([vms] disk by default).
        #[arg(long)]
        disk: Option<String>,
        /// Its worker's tags; repeat for more.
        #[arg(long = "tag", value_name = "TAG")]
        tags: Vec<String>,
    },
    /// The hosts made here, and the [hosts] SSH hosts.
    List {
        #[arg(long)]
        json: bool,
    },
    Start {
        name: String,
    },
    Stop {
        name: String,
    },
    /// A new OS disk on this install's host image; its home disk stays.
    Update {
        name: String,
    },
    /// A root shell inside, through its guest agent; or COMMAND.
    Shell {
        name: String,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Remove the host: its worker leaves the coordinator, and its VM and
    /// every disk of it go. Refused while its agents run.
    Destroy {
        name: String,
        /// Confirm without a terminal.
        #[arg(long)]
        yes: bool,
    },
    /// What this worker can make: the kinds, their defaults, and the VM
    /// folder's budget.
    Options {
        #[arg(long)]
        json: bool,
    },
}

#[derive(clap::Subcommand)]
pub enum VmCommand {
    /// Remove VM bases no disk uses, and say what the VM folder holds.
    Prune,
}

fn worker() -> Result<vendetta_protocol::Client> {
    crate::people::sandboxes::updates::worker()
        .context("The worker is not running: start it with vendetta worker")
}

/// Follows job `job` until it ends, printing each step.
fn follow(client: &vendetta_protocol::Client, started: &Value) -> Result<()> {
    let id = started["job"]["id"].as_str().context("No job")?.to_owned();
    let mut said = None;
    loop {
        let jobs = client.call("jobs", json!({}))?;
        let job = jobs["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|job| job["id"] == id.as_str())
            .cloned()
            .with_context(|| format!("The job {id} is gone"))?;
        let step = job["step"].as_str().map(str::to_owned);
        if step != said {
            if let Some(step) = &step {
                println!("== {}: {step}", job["target"].as_str().unwrap_or_default());
            }
            said = step;
        }
        match job["state"].as_str() {
            Some("done") => return Ok(()),
            Some("failed") => bail!("{}", job["error"].as_str().unwrap_or("It failed")),
            _ => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

fn job(method: &str, args: Value) -> Result<()> {
    let client = worker()?;
    let started = client.call(method, args)?;
    follow(&client, &started)
}

pub fn command(config: Option<std::path::PathBuf>, command: Command) -> Result<()> {
    match command {
        Command::Create {
            name,
            kind,
            cpus,
            memory,
            disk,
            tags,
        } => {
            job(
                "host_create",
                json!({"name": name, "kind": kind,
                    "size": {"cpus": cpus, "memory": memory, "disk": disk}, "tags": tags}),
            )?;
            println!("{name} is up and linked to the coordinator");
            Ok(())
        }
        Command::List { json } => list(json),
        Command::Start { name } => job("host_start", json!({"name": name})),
        Command::Stop { name } => job("host_stop", json!({"name": name})),
        Command::Update { name } => job("host_update", json!({"name": name})),
        Command::Shell { name, command } => {
            let argv = super::shell_argv(config, &name, command)?;
            let status = std::process::Command::new(&argv[0])
                .args(&argv[1..])
                .status()
                .with_context(|| format!("Run {}", argv[0]))?;
            std::process::exit(status.code().unwrap_or(1));
        }
        Command::Destroy { name, yes } => {
            if !yes {
                use std::io::{BufRead, IsTerminal, Write};
                ensure!(
                    std::io::stdin().is_terminal(),
                    "Destroying a host needs a terminal to confirm, or --yes"
                );
                print!("Destroy {name}, its VM and every disk of it? Type {name}: ");
                std::io::stdout().flush()?;
                let mut line = String::new();
                std::io::stdin().lock().read_line(&mut line)?;
                ensure!(line.trim() == name, "Not destroyed");
            }
            job("host_destroy", json!({"name": name}))?;
            println!("Destroyed {name}");
            Ok(())
        }
        Command::Options { json } => {
            let options = worker()?.call("host_options", json!({}))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&options)?);
                return Ok(());
            }
            for kind in options["kinds"].as_array().into_iter().flatten() {
                match kind["available"].as_bool() {
                    Some(true) => println!("{}: available", kind["kind"].as_str().unwrap_or("")),
                    _ => println!(
                        "{}: {}",
                        kind["kind"].as_str().unwrap_or(""),
                        kind["reason"].as_str().unwrap_or("unavailable")
                    ),
                }
            }
            if options["can_enroll"] != true {
                println!("This worker has joined no coordinator: hosts need one");
            }
            Ok(())
        }
    }
}

fn list(json_output: bool) -> Result<()> {
    let hosts = worker()?.call("host_list", json!({}))?;
    let config = crate::config::load_current()?;
    if json_output {
        let ssh: Vec<Value> = config
            .hosts
            .keys()
            .map(|name| json!({"name": name, "kind": "ssh"}))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({"hosts": hosts["hosts"], "ssh": ssh}))?
        );
        return Ok(());
    }
    let made = hosts["hosts"].as_array().cloned().unwrap_or_default();
    if made.is_empty() && config.hosts.is_empty() {
        println!("No hosts: make one with vendetta host create NAME");
        return Ok(());
    }
    for host in made {
        println!(
            "{}  {}  {}  {} vCPU  {}  disk {} of {}{}",
            host["name"].as_str().unwrap_or(""),
            host["kind"].as_str().unwrap_or(""),
            host["state"].as_str().unwrap_or(""),
            host["cpus"],
            super::vms::gib(host["memory"].as_u64().unwrap_or(0)),
            super::vms::gib(host["disk_used"].as_u64().unwrap_or(0)),
            super::vms::gib(host["disk"].as_u64().unwrap_or(0)),
            if host["linked"] == true {
                "  linked"
            } else {
                ""
            },
        );
    }
    for name in config.hosts.keys() {
        println!("{name}  ssh  ([hosts], sandboxes only)");
    }
    Ok(())
}

pub fn vm_command(config: Option<std::path::PathBuf>, command: VmCommand) -> Result<()> {
    match command {
        VmCommand::Prune => super::vms::prune_command(config),
    }
}
