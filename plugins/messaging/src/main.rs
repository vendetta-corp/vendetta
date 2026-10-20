use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use muxscope_messaging::{Options, Runtime, config, router::recovery};
use muxscope_protocol::{Client, SOCKET_ENV};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

#[derive(Parser)]
#[command(
    name = "muxscope-messaging",
    version,
    about = "Telegram and Discord messaging for Muxscope; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Inspect or retire exact messaging fences offline, without replay.
    Recovery {
        #[command(subcommand)]
        command: RecoveryCommand,
    },
}

#[derive(Subcommand)]
enum RecoveryCommand {
    /// List checkpoint revisions and exact operation handles as JSON.
    List,
    /// Retire one supported fence, accepting lost input or an untracked topic.
    Retire {
        #[arg(long)]
        checkpoint: String,
        #[arg(long)]
        revision: String,
        #[arg(long)]
        operation: String,
        #[arg(long, required = true)]
        without_replay: bool,
    },
}

static TERMINATE: AtomicBool = AtomicBool::new(false);

extern "C" fn on_terminate(_: i32) {
    TERMINATE.store(true, Ordering::Release);
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Recovery { command }) => recover(command),
        None => serve(cli.config),
    }
}

fn recover(command: RecoveryCommand) -> Result<()> {
    let directory = muxscope_protocol::notifications_directory();
    muxscope_protocol::private_state_directory(&directory)?;
    match command {
        RecoveryCommand::List => {
            println!(
                "{}",
                serde_json::to_string(&recovery::inspect(&directory)?)?
            );
        }
        RecoveryCommand::Retire {
            checkpoint,
            revision,
            operation,
            without_replay,
        } => {
            ensure!(without_replay, "Retirement requires --without-replay");
            let _launch = muxscope_protocol::launch_lock(&directory)?;
            let _worker = muxscope_protocol::lock_state_file(&directory, "worker.lock")?.context(
                "Notification worker is active; stop it before retiring a messaging operation",
            )?;
            let inspection = recovery::retire(&directory, &checkpoint, &revision, &operation)?;
            println!("{}", serde_json::to_string(&inspection)?);
        }
    }
    Ok(())
}

/// Run until the supervising worker closes our stdin, or we are terminated.
fn serve(config: Option<PathBuf>) -> Result<()> {
    let loaded = config::load(config)?;
    let control = std::env::var_os(SOCKET_ENV)
        .map(PathBuf::from)
        .with_context(|| {
            format!("{SOCKET_ENV} is not set; this plugin is started by the worker")
        })?;
    // A panicked platform thread would stall messaging while reporting running;
    // exit instead so the worker restarts the plugin from its durable checkpoints.
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        std::process::exit(101);
    }));
    // SAFETY: the handler only stores to an atomic flag.
    unsafe {
        unsafe extern "C" {
            fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
        }
        signal(15, on_terminate);
    }
    thread::Builder::new()
        .name("supervisor-pipe".into())
        .spawn(|| {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            TERMINATE.store(true, Ordering::Release);
        })?;
    let health = Client::connect(&control, "messaging")?;
    health.call("report_health", serde_json::json!({"state":"starting"}))?;
    let directory = muxscope_protocol::notifications_directory();
    muxscope_protocol::private_state_directory(&directory)?;
    let runtime = Runtime::start(Options {
        settings: loaded.settings,
        master: loaded.master,
        personal_hub: loaded.personal_hub,
        default_provider: loaded.default_provider,
        directory,
        control,
    })?;
    let mut reported = "starting";
    while !TERMINATE.load(Ordering::Acquire) {
        let state = runtime.as_ref().map_or("running", Runtime::status);
        if state != reported {
            health.call("report_health", serde_json::json!({"state":state}))?;
            reported = state;
        }
        ensure!(!health.closed(), "Control connection closed");
        thread::sleep(Duration::from_millis(250));
    }
    drop(runtime);
    Ok(())
}
