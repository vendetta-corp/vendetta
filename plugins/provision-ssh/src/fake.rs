//! A host whose sandboxes the tests' fake provisioner makes (`runtime =
//! "fake"`, plugins/provision-fake): each call is that program's own call on
//! the host over SSH, and each argv it answers runs there over SSH too.

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{path::Path, time::Duration};
use vendetta_provision::{
    Argv, Call, Endpoint, Request, bounded,
    ssh::{self, Ssh},
};

pub fn call(settings: &ssh::Settings, call: Call) -> Result<Value> {
    let ssh = Ssh::new(settings)?;
    let program = settings
        .runtime_path
        .clone()
        .unwrap_or_else(|| vendetta_provision::program_name("fake"));
    let deadline = call.deadline();
    let terminal = match &call.request {
        // A host's restart unit is its own owner's to enable.
        Request::Setup { .. } => return Ok(Value::Null),
        Request::Endpoint => return Ok(serde_json::to_value(Endpoint { socket: None })?),
        Request::BuildCommand { .. } => {
            bail!("A host's image is copied from this host's, never built there")
        }
        Request::PushCommand { .. } => {
            bail!("An image is pushed from this host, with its login, never from another")
        }
        Request::ExecCommand { terminal, .. } => terminal.is_some(),
        _ => false,
    };
    let argv_answer = matches!(
        call.request,
        Request::ExecCommand { .. }
            | Request::PullCommand { .. }
            | Request::SaveCommand { .. }
            | Request::LoadCommand
    );
    let forwarded = Call {
        settings: None,
        program: None,
        ..call
    };
    let request = serde_json::to_string(&forwarded)?;
    let ran = bounded(
        ssh.command(Path::new(&program), &["call".into(), request]),
        deadline + Duration::from_secs(5),
    )
    .context("ssh")?;
    ssh::reached(&ssh, &ran)?;
    let answer: Value = serde_json::from_str(ran.stdout.trim()).with_context(|| {
        format!(
            "{program} on the host {} answered: {}",
            ssh.destination,
            ran.stderr.trim()
        )
    })?;
    if let Some(error) = answer.get("error") {
        bail!("{}", error.as_str().unwrap_or("failed"));
    }
    let value = answer.get("ok").cloned().context("An answer with no ok")?;
    if !argv_answer {
        return Ok(value);
    }
    let Argv { argv } = serde_json::from_value(value)?;
    let [first, rest @ ..] = argv.as_slice() else {
        bail!("An empty argv");
    };
    ensure!(!first.is_empty(), "An empty program");
    Ok(serde_json::to_value(Argv {
        argv: ssh.argv(Path::new(first), rest, terminal),
    })?)
}
