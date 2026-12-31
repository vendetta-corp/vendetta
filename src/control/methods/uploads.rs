//! `stage_agent_file`: a file the owner sends an agent from an app whose disk is not its worker's
//! (the coordinator's app, or one for another worker's agent). The prompt that names it goes on its
//! own (`send_message`).

use super::{Control, Method};
use anyhow::{Context, Result};
use serde_json::Value;
use std::time::SystemTime;
use vendetta_agents::agents::staged;
use vendetta_protocol::rpc::people::StageAgentFile;

pub(super) const METHODS: &[Method] = &[("stage_agent_file", stage_agent_file)];

fn stage_agent_file(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    // The owner and messaging, or another worker over the coordinator's
    // link, which checked its own caller.
    if !control.is_coordinator_link() {
        control.require_owner("stage_agent_file")?;
    }
    let args: StageAgentFile = serde_json::from_value(arguments)?;
    let process = match control.archives.get(&args.id) {
        // For a message that starts it again.
        Some(entry) => format!("{}:{}", entry.pid, entry.process_start),
        None => {
            let (_, agent) = control.resolve_recent(&args.id)?;
            control.still(&args.id)?;
            let start = &control
                .agents
                .get(&args.id)
                .context("Agent identity unavailable")?
                .start;
            format!("{}:{start}", agent.pid)
        }
    };
    let staged = staged::stage(&staged::folder(), &args, &process, SystemTime::now())?;
    Ok(serde_json::to_value(staged)?)
}
