use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use vendetta_chat_router::{router::recovery, service};
use vendetta_messaging::{Options, Runtime, app_pairing, config};
use vendetta_protocol::{Client, SOCKET_ENV, services::Endpoint};

#[derive(Parser)]
#[command(
    name = "vendetta-messaging",
    bin_name = "vendetta messaging",
    version,
    about = "Telegram, Discord, and native app messaging for Vendetta; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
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
    /// Pair and manage native app devices.
    App {
        #[command(subcommand)]
        command: AppCommand,
    },
}

#[derive(Subcommand)]
enum AppCommand {
    /// Show a one-time pairing code and QR for a new device.
    Pair {
        /// Print `{code, qr, web_url, expires_ms}` as JSON, the QR as its link.
        #[arg(long)]
        json: bool,
    },
    /// List paired devices as JSON.
    Devices,
    /// Revoke one paired device; its connections close within seconds.
    Revoke {
        /// The device's ID, as `app devices` lists it.
        id: String,
    },
}

#[derive(Subcommand)]
enum RecoveryCommand {
    /// List checkpoint revisions and exact operation handles as JSON.
    List,
    /// Retire one supported fence, accepting lost input or an untracked topic.
    Retire {
        /// The checkpoint's basename, as `recovery list` names it.
        #[arg(long)]
        checkpoint: String,
        /// The checkpoint's revision from `recovery list`; a stale one is refused.
        #[arg(long)]
        revision: String,
        /// The operation handle from `recovery list`.
        #[arg(long)]
        operation: String,
        /// Required: the operation is never replayed.
        #[arg(long, required = true)]
        without_replay: bool,
    },
}

static TERMINATE: AtomicBool = AtomicBool::new(false);

extern "C" fn on_terminate(_: i32) {
    TERMINATE.store(true, Ordering::Release);
}

fn main() {
    vendetta_protocol::few_arenas();
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Recovery { command }) => recover(command),
        Some(Command::App { command }) => app(cli.config, command),
        None => serve(cli.config),
    }
}

fn recover(command: RecoveryCommand) -> Result<()> {
    let directory = vendetta_protocol::notifications_directory();
    vendetta_protocol::private_state_directory(&directory)?;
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
            let _launch = vendetta_protocol::launch_lock(&directory)?;
            let _worker = vendetta_protocol::lock_state_file(&directory, "worker.lock")?.context(
                "Notification worker is active; stop it before retiring a messaging operation",
            )?;
            let inspection = recovery::retire(&directory, &checkpoint, &revision, &operation)?;
            println!("{}", serde_json::to_string(&inspection)?);
        }
    }
    Ok(())
}

fn app(config: Option<PathBuf>, command: AppCommand) -> Result<()> {
    let directory = vendetta_protocol::notifications_directory();
    vendetta_protocol::private_state_directory(&directory)?;
    match command {
        AppCommand::Pair { json } => {
            let loaded = config::load(config)?;
            let mut app = loaded
                .settings
                .app
                .context("Configure [plugins.messaging.app] before pairing a device")?;
            if let Some(url) = vendetta_protocol::socket_path()
                .ok()
                .and_then(|control| service::address_in_use(&control))
            {
                app.public_url = url;
            }
            let code = app_pairing::begin(&directory)?;
            let link = format!(
                "vendetta://pair?url={}&code={code}",
                percent_encode(&app.public_url)
            );
            if json {
                let expires_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis() as u64
                    + app_pairing::ttl_minutes() * 60_000;
                let web_url = vendetta_protocol::web_base(&app.public_url)
                    .unwrap_or_else(|| app.public_url.clone());
                println!(
                    "{}",
                    serde_json::json!({"code": code, "qr": link, "web_url": web_url,
                        "expires_ms": expires_ms})
                );
                return Ok(());
            }
            let shown = qr(&link);
            if !shown {
                println!("{link}");
            }
            let grouped: Vec<String> = code
                .as_bytes()
                .chunks(5)
                .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
                .collect();
            println!("Server: {}", app.public_url);
            println!("Pairing code: {}", grouped.join("-"));
            println!(
                "Scan this in the Vendetta app within {} minutes. The code works once.",
                app_pairing::ttl_minutes()
            );
        }
        AppCommand::Devices => {
            println!(
                "{}",
                serde_json::to_string_pretty(&app_pairing::devices(&directory)?)?
            );
        }
        AppCommand::Revoke { id } => {
            ensure!(
                app_pairing::revoke(&directory, &id)?,
                "No paired device has that ID"
            );
            println!("Revoked {id}");
        }
    }
    Ok(())
}

fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// Render a terminal QR with `qrencode`, passing the secret link on stdin.
fn qr(link: &str) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new("qrencode")
        .args(["-t", "ANSIUTF8", "-m", "2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let written = child
        .stdin
        .take()
        .is_some_and(|mut stdin| stdin.write_all(link.as_bytes()).is_ok());
    child.wait().is_ok_and(|status| status.success()) && written
}

/// Run until the supervising worker closes our stdin, or we are terminated.
fn serve(config: Option<PathBuf>) -> Result<()> {
    let mut loaded = config::load(config)?;
    let control = std::env::var_os(SOCKET_ENV)
        .map(PathBuf::from)
        .with_context(|| {
            format!("{SOCKET_ENV} is not set; this plugin is started by the worker")
        })?;
    vendetta_protocol::exit_on_panic();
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
    let directory = vendetta_protocol::notifications_directory();
    vendetta_protocol::private_state_directory(&directory)?;
    let endpoint = loaded.settings.app.as_ref().map(|app| Endpoint {
        listen: app.listen.to_string(),
        public_url: app.public_url.clone(),
    });
    service::start(&control, endpoint, directory.clone())?;
    // Devices, links, and pages use the address the worker moved it to.
    if let Some(app) = loaded.settings.app.as_mut()
        && let Some(url) = service::address_in_use(&control)
    {
        app.public_url = url;
    }
    let runtime = vendetta_messaging::start(Options {
        settings: loaded.settings,
        master: loaded.master,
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
