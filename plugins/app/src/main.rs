use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use vendetta_app::{PLUGIN, Settings, app_pairing};
use vendetta_chat_router::{
    plugin::{self, RecoveryCommand},
    service,
};

#[derive(Parser)]
#[command(
    name = "vendetta-app",
    bin_name = "vendetta app",
    version,
    about = "The Vendetta app and web client's endpoint; started by the notification worker"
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
        /// The device's ID, as `devices` lists it.
        id: String,
    },
    /// Inspect or retire exact app fences offline, without replay.
    Recovery {
        #[command(subcommand)]
        command: RecoveryCommand,
    },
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
        Some(Command::Recovery { command }) => plugin::recover(PLUGIN, command),
        Some(Command::Pair { json }) => app(cli.config, AppCommand::Pair { json }),
        Some(Command::Devices) => app(cli.config, AppCommand::Devices),
        Some(Command::Revoke { id }) => app(cli.config, AppCommand::Revoke { id }),
        None => {
            let loaded = plugin::load::<Settings>(cli.config, PLUGIN)?;
            let settings = loaded
                .settings
                .context("Configure [plugins.app] before starting it")?;
            vendetta_app::validate(&settings, &loaded.master)?;
            plugin::serve(PLUGIN, Some(settings.endpoint()), |serving| {
                vendetta_app::start(settings, loaded.master, serving).map(Some)
            })
        }
    }
}

enum AppCommand {
    Pair { json: bool },
    Devices,
    Revoke { id: String },
}

fn app(config: Option<PathBuf>, command: AppCommand) -> Result<()> {
    let directory = vendetta_protocol::notifications_directory();
    vendetta_protocol::private_state_directory(&directory)?;
    match command {
        AppCommand::Pair { json } => {
            let loaded = plugin::load::<Settings>(config, PLUGIN)?;
            let mut app = loaded
                .settings
                .context("Configure [plugins.app] before pairing a device")?;
            if let Some(url) = vendetta_protocol::socket_path()
                .ok()
                .and_then(|control| service::address_in_use(&control, PLUGIN))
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
