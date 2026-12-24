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
        /// (agents only, starts in seconds), or a run's, as `vendetta host
        /// options` lists it.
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
        /// The repository a run is of, by its clone URL, for a --kind a
        /// provisioner plugin adds; its NAME begins with the kind.
        #[arg(long, value_name = "URL")]
        repository: Option<String>,
        /// Its worker's tags; repeat for more.
        #[arg(long = "tag", value_name = "TAG")]
        tags: Vec<String>,
        /// On another worker of the fleet, by name: the one that makes or
        /// made the host.
        #[arg(long, value_name = "WORKER")]
        at: Option<String>,
    },
    /// The hosts made here, and the [hosts] SSH hosts.
    List {
        /// Print JSON.
        #[arg(long)]
        json: bool,
        /// On another worker of the fleet, by name: the one that makes or
        /// made the host.
        #[arg(long, value_name = "WORKER")]
        at: Option<String>,
    },
    Start {
        /// The host's name.
        name: String,
        /// On another worker of the fleet, by name: the one that makes or
        /// made the host.
        #[arg(long, value_name = "WORKER")]
        at: Option<String>,
    },
    Stop {
        /// The host's name.
        name: String,
        /// On another worker of the fleet, by name: the one that makes or
        /// made the host.
        #[arg(long, value_name = "WORKER")]
        at: Option<String>,
    },
    /// A new OS disk on this install's host image; its home disk stays.
    Update {
        /// The host's name.
        name: String,
        /// On another worker of the fleet, by name: the one that makes or
        /// made the host.
        #[arg(long, value_name = "WORKER")]
        at: Option<String>,
    },
    /// A root shell inside, through its guest agent; or COMMAND.
    Shell {
        /// The host's name.
        name: String,
        /// A command to run instead of a shell, after `--`.
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Remove the host: its worker leaves the coordinator, and its VM and
    /// every disk of it go. Refused while its agents run.
    Destroy {
        /// The host's name.
        name: String,
        /// Confirm without a terminal.
        #[arg(long)]
        yes: bool,
        /// On another worker of the fleet, by name: the one that makes or
        /// made the host.
        #[arg(long, value_name = "WORKER")]
        at: Option<String>,
    },
    /// What this worker can make: the kinds, their defaults, and the VM
    /// folder's budget.
    Options {
        /// Print JSON.
        #[arg(long)]
        json: bool,
        /// On another worker of the fleet, by name: the one that makes or
        /// made the host.
        #[arg(long, value_name = "WORKER")]
        at: Option<String>,
    },
}

#[derive(clap::Subcommand)]
pub enum VmCommand {
    /// Remove VM bases no disk uses, and say what the VM folder holds.
    Prune,
}

fn worker() -> Result<vendetta_protocol_rt::Client> {
    vendetta_protocol_rt::worker("cli")
}

/// Follows job `job` until it ends, printing each step: on worker `at`
/// when named.
fn follow(client: &vendetta_protocol_rt::Client, started: &Value, at: Option<&str>) -> Result<()> {
    let id = started["job"]["id"].as_str().context("No job")?.to_owned();
    let mut said: Option<String> = None;
    loop {
        let jobs = client.call("jobs", with_at(json!({}), at))?;
        let job = jobs["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|job| job["id"] == id.as_str())
            .cloned()
            .with_context(|| format!("The job {id} is gone"))?;
        let step = job["step"].as_str().map(str::to_owned);
        if step != said {
            let steps: Vec<&str> = job["steps"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            for passed in passed_steps(&steps, said.as_deref(), step.as_deref()) {
                println!(
                    "== {}: {passed}",
                    job["target"].as_str().unwrap_or_default()
                );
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

/// The steps to print on reaching `now` from `said`: those of `steps` after
/// `said` through `now`, so a step shorter than a poll is still said.
pub(super) fn passed_steps<'a>(
    steps: &[&'a str],
    said: Option<&str>,
    now: Option<&'a str>,
) -> Vec<&'a str> {
    let Some(now) = now else {
        return Vec::new();
    };
    let Some(to) = steps.iter().position(|step| *step == now) else {
        return vec![now];
    };
    let from = said
        .and_then(|said| steps.iter().position(|step| *step == said))
        .map_or(0, |at| at + 1);
    if from > to {
        return vec![now];
    }
    steps[from..=to].to_vec()
}

fn with_at(mut args: Value, at: Option<&str>) -> Value {
    if let Some(at) = at {
        args["at"] = json!(at);
    }
    args
}

fn job(method: &str, args: Value, at: Option<&str>) -> Result<()> {
    let client = worker()?;
    let started = client.call(method, with_at(args, at))?;
    follow(&client, &started, at)
}

pub fn command(config: Option<std::path::PathBuf>, command: Command) -> Result<()> {
    match command {
        Command::Create {
            name,
            kind,
            cpus,
            memory,
            disk,
            repository,
            tags,
            at,
        } => {
            job(
                "host_create",
                json!({"name": name, "kind": kind,
                    "size": {"cpus": cpus, "memory": memory, "disk": disk}, "repository": repository, "tags": tags}),
                at.as_deref(),
            )?;
            println!("{name} is up and linked to the coordinator");
            Ok(())
        }
        Command::List { json, at } => list(json, at.as_deref()),
        Command::Start { name, at } => job("host_start", json!({"name": name}), at.as_deref()),
        Command::Stop { name, at } => job("host_stop", json!({"name": name}), at.as_deref()),
        Command::Update { name, at } => job("host_update", json!({"name": name}), at.as_deref()),
        Command::Shell { name, command } => {
            let argv = super::shell_argv(config, &name, command)?;
            let status = vendetta_instance::command(&argv[0])
                .args(&argv[1..])
                .status()
                .with_context(|| format!("Run {}", argv[0]))?;
            std::process::exit(status.code().unwrap_or(1));
        }
        Command::Destroy { name, yes, at } => {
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
            job("host_destroy", json!({"name": name}), at.as_deref())?;
            println!("Destroyed {name}");
            Ok(())
        }
        Command::Options { json, at } => {
            let options = worker()?.call("host_options", with_at(json!({}), at.as_deref()))?;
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

fn list(json_output: bool, at: Option<&str>) -> Result<()> {
    let hosts = worker()?.call("host_list", with_at(json!({}), at))?;
    let mut config = vendetta_base::config::load_current()?;
    // Another worker's SSH hosts are its own config's.
    if at.is_some() {
        config.hosts.clear();
    }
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
