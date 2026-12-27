//! `vendetta secret ask`: a value only the owner has now, typed on a card in the
//! agent's chat (`secret_ask`), handed to one command as `exec` hands a stored one;
//! `vendetta secret confirm` from an agent (`secret_confirm`); and the owner's answer
//! to an ask from `vendetta secret decide`. None prints a value.

use super::exec::{PENDING_EXIT, call, undecided, wait_ms, worker};
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsString,
    io::{self, IsTerminal},
};
use vendetta_protocol::secrets::{
    self as wire, ConfirmSubject, MAX_LABEL, RequestState, SecretAskAnswer, SecretAskArgs,
    SecretConfirmArgs, SecretRequestAnswer, SecretRunAnswer, SecretRunArgs,
};
use vendetta_secret_exec::{
    Error as RunError, Exec, Secret, exit_with, read_hidden, read_secret, valid_name,
};

#[derive(clap::Args)]
pub struct AskArgs {
    /// What the owner is asked for, such as "GitHub 2FA code" (at most 80 characters).
    #[arg(long)]
    label: String,
    /// NAME: the variable NAME holds the value. Repeatable.
    #[arg(long = "env", value_name = "NAME")]
    env: Vec<String>,
    /// The command reads the value on its stdin, then end of file.
    #[arg(long)]
    stdin: bool,
    /// NAME: the value in a private 0600 file, removed when the command ends; NAME holds
    /// its path. Repeatable.
    #[arg(long = "file", value_name = "NAME")]
    file: Vec<String>,
    /// Why, shown to the owner (at most 200 characters).
    #[arg(long)]
    reason: Option<String>,
    /// Seconds to wait for the owner's answer (90 by default, at most 600).
    #[arg(long, value_name = "SECONDS")]
    wait: Option<u64>,
    /// Pick up the answer to a request an earlier run printed.
    #[arg(long, value_name = "ID")]
    request: Option<String>,
    /// The command and its arguments, after `--`.
    #[arg(last = true, required = true, value_name = "COMMAND")]
    command: Vec<OsString>,
}

/// The names `--env` and `--file` give, checked before anything is asked.
fn names(args: &AskArgs) -> Result<()> {
    let label = args.label.trim();
    if label.is_empty() || label.chars().count() > MAX_LABEL {
        bail!("--label is 1 to {MAX_LABEL} characters");
    }
    let mut names: Vec<&str> = Vec::new();
    for (flag, name) in args
        .env
        .iter()
        .map(|name| ("--env", name))
        .chain(args.file.iter().map(|name| ("--file", name)))
    {
        if name.contains('=') {
            bail!("{flag} takes NAME alone: the owner types the value");
        }
        if !valid_name(name) {
            bail!("{flag}: {name:?} is not a variable name (letters, digits, and _)");
        }
        names.push(name);
    }
    names.sort_unstable();
    if let Some(twice) = names.windows(2).find(|pair| pair[0] == pair[1]) {
        bail!("{} is given twice", twice[0]);
    }
    if names.is_empty() && !args.stdin {
        bail!("Hand the value over with --env NAME, --stdin, or --file NAME");
    }
    Ok(())
}

pub(crate) fn ask(args: AskArgs) -> Result<()> {
    names(&args)?;
    let (program, rest) = args
        .command
        .split_first()
        .context("Name the command after --")?;
    let client = worker()?;
    let wait = wait_ms(args.wait);
    let params = serde_json::to_value(SecretAskArgs {
        label: args.label.trim().to_owned(),
        reason: args.reason.clone(),
        command: args
            .command
            .iter()
            .map(|word| word.to_string_lossy().into_owned())
            .collect(),
        wait_ms: wait,
        request: args.request.clone(),
    })?;
    let answer = match call(&client, wire::SECRET_ASK, params, wait) {
        Ok(answer) => answer,
        Err(error) => return undecided(error, "ask"),
    };
    drop(client);
    let answer: SecretAskAnswer =
        serde_json::from_value(answer).context("The worker's answer is not secret_ask's")?;
    let value = Secret::from(answer.value);
    let copy = || Secret::new(value.expose().to_vec());
    let mut command = Exec::new(program, rest);
    for name in &args.env {
        command = command.env(name.clone(), copy());
    }
    for name in &args.file {
        command = command.file(name.clone(), copy());
    }
    if args.stdin {
        command = command.stdin(copy());
    }
    drop(value);
    match command.run() {
        Ok(status) => exit_with(status),
        Err(RunError::Spawn(error)) => {
            let program = program.to_string_lossy();
            eprintln!("vendetta secret ask: {program}: {error}");
            let code = if error.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            };
            std::process::exit(code);
        }
        Err(error) => Err(error).context("vendetta secret ask"),
    }
}

/// An agent's `vendetta secret confirm`: a card in its chat; exits 75 with the request
/// while the owner has not answered, 1 when they did not confirm.
pub(crate) fn confirm_as_agent(
    subject: ConfirmSubject,
    wait: Option<u64>,
    request: Option<String>,
    json: bool,
) -> Result<()> {
    let client = worker()?;
    let wait = wait_ms(wait);
    let params = serde_json::to_value(SecretConfirmArgs {
        subject,
        wait_ms: wait,
        request,
    })?;
    let answer = call(&client, wire::SECRET_CONFIRM, params, wait)?;
    let asked: SecretRequestAnswer =
        serde_json::from_value(answer).context("The worker's answer is not secret_confirm's")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&asked)?);
    }
    let (what, again) = match subject {
        ConfirmSubject::Secrets => ("config's secrets", "vendetta secret confirm"),
        ConfirmSubject::OwnerAgents => ("what agents may do", "vendetta owner confirm"),
        ConfirmSubject::Command => bail!("A command is asked for with `vendetta owner run`"),
    };
    match (asked.state, &asked.request) {
        (RequestState::Granted, None) => {
            if !json {
                println!("Nothing waits for confirmation.");
            }
            Ok(())
        }
        (RequestState::Granted, Some(_)) => {
            if !json {
                println!("The owner confirmed {what}.");
            }
            Ok(())
        }
        (RequestState::Pending, Some(id)) => {
            eprintln!(
                "Waiting for the owner to confirm {what} on the card in your chat \
                 (request {id}). Run `{again} --request {id}` to pick up the answer."
            );
            std::process::exit(PENDING_EXIT);
        }
        (RequestState::Denied, _) => bail!("The owner did not confirm {what}"),
        _ => bail!("The request ended unanswered, or config changed since; run `{again}` again"),
    }
}

/// An agent's ask to have the owner run `method`: a card in its chat showing it and its
/// arguments. Returns what the method answered once the owner allowed it, `None` when
/// the caller is no agent (the owner runs it directly); exits 75 with the request while
/// the owner has not answered, 1 when they did not allow it. `again` names the command
/// that picks up the answer.
pub fn run_as_agent(
    method: &str,
    params: serde_json::Value,
    wait: Option<u64>,
    request: Option<String>,
    again: &str,
) -> Result<Option<serde_json::Value>> {
    let client = worker()?;
    let wait = wait_ms(wait);
    let args = serde_json::to_value(SecretRunArgs {
        method: method.to_owned(),
        params: Some(params),
        wait_ms: wait,
        request,
    })?;
    let answer = match call(&client, wire::SECRET_RUN, args, wait) {
        Ok(answer) => answer,
        Err(error) if format!("{error:#}").contains("owner_only: secret_run is for agents") => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let asked: SecretRunAnswer =
        serde_json::from_value(answer).context("The worker's answer is not secret_run's")?;
    match (asked.state, asked.request) {
        (RequestState::Granted, _) => Ok(Some(asked.result.unwrap_or_default())),
        (RequestState::Pending, Some(id)) => {
            eprintln!(
                "Waiting for the owner to allow {method} on the card in your chat (request {id}). \
                 Run `{again} --request {id}` to pick up the answer."
            );
            std::process::exit(PENDING_EXIT);
        }
        (RequestState::Denied, _) => bail!("The owner did not allow {method}; it did not run"),
        _ => bail!("The request ended unanswered; it did not run. Ask again with `{again}`"),
    }
}

/// The owner's answer to an ask labelled `label`: typed at the terminal without echo,
/// or read from stdin when it is not one.
pub(crate) fn read_answer(label: &str) -> Result<Secret> {
    if io::stdin().is_terminal() {
        let shown: String = label
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_LABEL)
            .collect();
        return read_hidden(&format!("{shown:?} (not shown): ")).context("vendetta secret decide");
    }
    read_secret(io::stdin().lock()).context("vendetta secret decide")
}
