//! The library: the skills and MCP servers the owner keeps, and the gateway
//! that calls the servers, run as the owner here. One computer of the fleet
//! runs it, the one with the grant; with no coordinator, this one. Every
//! computer's `vendetta-tools` reaches it (`library::serve`).
use anyhow::Result;
use clap::Parser;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol_rt::{Client, Heartbeat};
use vendetta_tools::{
    gateway::{
        Gateway,
        oauth::Tokens,
        vault::{Hosted, Vault},
    },
    library::{self, Service, serve},
    settings,
};

/// How long before declaring the servers' references is tried again after it failed.
const RETRY_DECLARE: Duration = Duration::from_secs(5);

#[derive(Parser)]
#[command(
    name = "vendetta-library",
    bin_name = "vendetta library",
    version,
    about = "The skills and MCP servers you keep, and the gateway that calls them; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// The tmux socket `vendetta` was given; unused.
    #[arg(long, global = true, hide = true)]
    socket: Option<String>,
    /// The tmux client `vendetta` was given; unused.
    #[arg(long, global = true, hide = true)]
    client: Option<String>,
}

/// The admin's display name, which a target is told when a server would not start.
fn admin_name(client: &Client) -> Option<String> {
    client
        .call_timeout("people", json!({}), Duration::from_secs(10))
        .ok()
        .and_then(|people: Value| people["me"]["display_name"].as_str().map(str::to_owned))
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-library", run);
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    vendetta_protocol_rt::supervise()?;
    vendetta_protocol_rt::raise_open_files();
    let config = plugin_table::<settings::Library>(cli.config.as_deref(), "library")?;
    let client = Arc::new(Client::from_env("library")?);
    let heartbeat = Heartbeat::new("Library", Duration::from_secs(120));
    if config.person {
        return vendetta_protocol_rt::idle(
            &client,
            &heartbeat,
            "vendetta-library: people use the admin's library; idle",
        );
    }
    let state = vendetta_protocol_rt::state_directory();
    let dir = library::dir();
    let tokens_root = config
        .settings
        .unwrap_or_default()
        .tokens
        .unwrap_or_else(|| "local://Library".into());
    Tokens::check_root(&tokens_root)?;
    let vault: Arc<dyn Vault> = Arc::new(Hosted::from_env()?);
    let tokens = Arc::new(Tokens::new(vault.clone(), &tokens_root));
    let service = Service::open(&dir)?;
    let gateway = Gateway::new(vault.clone(), tokens, &state);
    if let Some(name) = admin_name(&client) {
        *gateway.admin.write().unwrap() = name;
    }
    let served = serve::start(&service, &gateway, &dir, true, serve::supervisor())?;
    client.call("report_health", json!({"state": "running"}))?;
    let mut served_revision = None::<u64>;
    let mut declare_again = Instant::now();
    let mut declared_revision = None::<u64>;
    while heartbeat.running(&client)? {
        client.next_event(Duration::from_millis(500))?;
        let library = service.view();
        if served_revision != Some(library.revision) {
            gateway.set_servers(&library.mcp);
            served_revision = Some(library.revision);
        }
        // The references the servers read wait for the owner's word; a
        // declaration that failed is made again, the servers left as they are.
        if declared_revision != Some(library.revision) && Instant::now() >= declare_again {
            match vault.declare(&library::references(&library)) {
                Ok(_) => declared_revision = Some(library.revision),
                Err(error) => {
                    eprintln!("vendetta-library: declaring the servers' references: {error}");
                    declare_again = Instant::now() + RETRY_DECLARE;
                }
            }
        }
        gateway.tick();
    }
    served.stop();
    gateway.stop();
    Ok(())
}
