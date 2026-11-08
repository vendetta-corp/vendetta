//! `muxscope share`: this person's shares, and the people they can share
//! with, through the worker. Agents use it as people use their apps.

use anyhow::{Context, Result};
use clap::{Subcommand, ValueEnum};
use muxscope_protocol::Client;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Role {
    Viewer,
    Collaborator,
}

impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Viewer => "viewer",
            Self::Collaborator => "collaborator",
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Shares you gave, and those given to you, as JSON.
    List,
    /// The people on this computer you can share with, as JSON.
    People,
    /// Share every conversation of a container project, now and later.
    Project {
        project: String,
        /// The person's name, as `people` lists it.
        #[arg(long = "with")]
        person: String,
        #[arg(long, value_enum, default_value = "viewer")]
        role: Role,
    },
    /// Share one conversation of a container project, by its conversation key.
    Chat {
        conversation_key: String,
        #[arg(long = "with")]
        person: String,
        #[arg(long, value_enum, default_value = "viewer")]
        role: Role,
    },
    /// Change a share's role.
    Role {
        id: String,
        #[arg(value_enum)]
        role: Role,
    },
    /// End a share you gave.
    Remove { id: String },
    /// Leave a share someone gave you.
    Leave { id: String },
}

fn request(command: Command) -> (&'static str, Value) {
    match command {
        Command::List => ("shares", json!({})),
        Command::People => ("people", json!({})),
        Command::Project {
            project,
            person,
            role,
        } => (
            "share",
            json!({"kind": "project", "project": project, "person": person, "role": role.name()}),
        ),
        Command::Chat {
            conversation_key,
            person,
            role,
        } => (
            "share",
            json!({"kind": "chat", "conversation_key": conversation_key, "person": person,
                "role": role.name()}),
        ),
        Command::Role { id, role } => ("set_share_role", json!({"id": id, "role": role.name()})),
        Command::Remove { id } => ("unshare", json!({ "id": id })),
        Command::Leave { id } => ("leave_share", json!({ "id": id })),
    }
}

/// Prints the worker's JSON reply. Exits 1 on an error or a refusal, 2 when
/// the outcome is uncertain.
pub fn command(command: Command) -> Result<()> {
    let (method, params) = request(command);
    let socket = muxscope_protocol::socket_path()?;
    let client = Client::connect(&socket, "cli")
        .context("The Muxscope worker is not running; start it with `muxscope notify start`")?;
    match client.call(method, params) {
        Ok(value) => {
            println!("{}", serde_json::to_string_pretty(&value)?);
            Ok(())
        }
        Err(error) => {
            eprintln!("{error:#}");
            std::process::exit(if muxscope_protocol::uncertain(&error) {
                2
            } else {
                1
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_the_worker_methods() {
        let (method, params) = request(Command::Project {
            project: "groceries".into(),
            person: "ana".into(),
            role: Role::Collaborator,
        });
        assert_eq!(method, "share");
        assert_eq!(
            params,
            json!({"kind": "project", "project": "groceries", "person": "ana",
                "role": "collaborator"})
        );
        assert_eq!(
            request(Command::Leave { id: "s-1".into() }).0,
            "leave_share"
        );
    }
}
