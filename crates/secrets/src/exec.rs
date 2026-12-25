//! `vendetta secret request`, `exec`, and `save`: a grant asked for ahead
//! (`secret_request`), values from the worker (`secret_reveal`) handed to a command by
//! `vendetta-secret-exec`, and a new item from stdin or a command's output (`secret_save`).
//! None prints a value.

use crate::answer::Answer;
use anyhow::{Context, Result, bail};
use std::{
    ffi::OsString,
    io::{self, IsTerminal},
    time::{Duration, Instant},
};
use vendetta_protocol::secrets::{
    self as wire, DEFAULT_FIELD, DEFAULT_WAIT_MS, GrantedBy, MAX_REFERENCES, MAX_WAIT_MS,
    RequestState, SecretRef, SecretRequestAnswer, SecretRequestArgs, SecretRevealAnswer,
    SecretRevealArgs, SecretSaveAnswer, SecretSaveArgs, SecretSaveCheckAnswer, SecretSaveCheckArgs,
    SecretValue, VaultSelector,
};
use vendetta_protocol_rt::Client;
use vendetta_secret_exec::{
    Capture, Error as RunError, Exec, Secret, exit_with, read_secret, valid_name,
};

/// What a call the owner has not decided exits with (EX_TEMPFAIL); it prints the request.
pub(crate) const PENDING_EXIT: i32 = 75;

/// How much longer than its wait a call may take before the CLI gives up on the worker.
const SLACK: Duration = Duration::from_secs(60);

/// How long a save with a value in hand waits for a worker that restarts.
const RESTART: Duration = Duration::from_secs(60);
const SILENT: &str = "does not answer";

#[derive(clap::Args)]
pub struct ExecArgs {
    /// NAME=REF: the variable NAME holds the value. Repeatable.
    #[arg(long = "env", value_name = "NAME=REF")]
    env: Vec<String>,
    /// REF: the command reads the value on its stdin, then end of file.
    #[arg(long, value_name = "REF")]
    stdin: Option<String>,
    /// NAME=REF: the value in a private 0600 file, removed when the command ends; NAME
    /// holds its path. Repeatable.
    #[arg(long = "file", value_name = "NAME=REF")]
    file: Vec<String>,
    /// NAME=REF: a GitHub App's private key (PEM) at REF mints an installation token for
    /// --repo, valid an hour, which NAME holds; the key reaches no command.
    #[arg(long = "github-app", value_name = "NAME=REF", requires_all = ["app_id", "repo"])]
    github_app: Option<String>,
    /// With --github-app: the App's ID, from its settings page.
    #[arg(long, value_name = "ID", requires = "github_app")]
    app_id: Option<String>,
    /// With --github-app: the repository the token is for, which the App is installed on.
    #[arg(long, value_name = "OWNER/REPO", requires = "github_app")]
    repo: Option<String>,
    /// With --github-app: the API, for GitHub Enterprise (https://HOST/api/v3).
    #[arg(long, value_name = "URL", requires = "github_app")]
    github_api: Option<String>,
    /// Why, shown to the owner (at most 200 characters).
    #[arg(long)]
    reason: Option<String>,
    /// Seconds to wait for the owner's decision (90 by default, at most 600).
    #[arg(long, value_name = "SECONDS")]
    wait: Option<u64>,
    /// Pick up the decision on a request an earlier run printed.
    #[arg(long, value_name = "ID")]
    request: Option<String>,
    /// Your own terminal only: read a vault agents do not see.
    #[arg(long)]
    any_vault: bool,
    /// The command and its arguments, after `--`.
    #[arg(last = true, required = true, value_name = "COMMAND")]
    command: Vec<OsString>,
}

#[derive(clap::Args)]
pub struct RequestArgs {
    /// The values to ask for, as `vendetta secret search` prints them.
    #[arg(required = true, value_name = "REF")]
    references: Vec<String>,
    /// Why, shown to the owner (at most 200 characters).
    #[arg(long)]
    reason: Option<String>,
    /// Seconds to wait for the owner's decision (90 by default, at most 600).
    #[arg(long, value_name = "SECONDS")]
    wait: Option<u64>,
    /// Pick up the decision on a request an earlier run printed.
    #[arg(long, value_name = "ID")]
    request: Option<String>,
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
pub struct SaveArgs {
    /// The vault, such as Agents: its name or id, or SCHEME://VAULT (pass://Agents) when
    /// several password managers have one of that name.
    #[arg(long)]
    vault: String,
    /// The new item's title.
    #[arg(long)]
    title: String,
    /// The field the value goes in: password when left out. With --request, another name
    /// for a value a failed save kept.
    #[arg(long)]
    field: Option<String>,
    /// The login's username.
    #[arg(long)]
    username: Option<String>,
    /// Repeatable.
    #[arg(long = "url")]
    urls: Vec<String>,
    /// Kept with the item and not secret: what it is for, its scope, when it expires.
    #[arg(long)]
    note: Option<String>,
    /// Why, shown to the owner (at most 200 characters).
    #[arg(long)]
    reason: Option<String>,
    /// Seconds to wait for the owner's decision (90 by default, at most 600).
    #[arg(long, value_name = "SECONDS")]
    wait: Option<u64>,
    /// Go on with a request an earlier run printed: one the owner decides, or one that
    /// keeps the value of a save that failed. A value the worker holds is not read or made
    /// again.
    #[arg(long, value_name = "ID")]
    request: Option<String>,
    /// Take the value from COMMAND's output, never shown, in place of stdin. It runs once
    /// the vault is known to take the save and the owner allowed it.
    #[arg(long, requires = "command")]
    from: bool,
    /// With --from: the command and its arguments, after `--`.
    #[arg(last = true, requires = "from", value_name = "COMMAND")]
    command: Vec<OsString>,
}

pub(crate) fn worker() -> Result<Client> {
    vendetta_protocol_rt::worker("cli")
}

pub(crate) fn wait_ms(seconds: Option<u64>) -> Option<u64> {
    seconds.map(|seconds| seconds.saturating_mul(1000).min(MAX_WAIT_MS))
}

/// Calls a method that may wait for the owner, with room for its wait.
pub(crate) fn call(
    client: &Client,
    method: &str,
    params: serde_json::Value,
    wait: Option<u64>,
) -> Result<serde_json::Value> {
    let wait = Duration::from_millis(wait.unwrap_or(DEFAULT_WAIT_MS));
    client.call_timeout(method, params, wait + SLACK)
}

/// Exits 75 with the request when the owner has not decided; else the error.
pub(crate) fn undecided<T>(error: anyhow::Error, command: &str) -> Result<T> {
    let Answer::Undecided(request) = Answer::of(&error) else {
        return Err(error);
    };
    eprintln!(
        "Waiting for the owner to decide request {request}. Run `vendetta secret {command}` \
         again with `--request {request}` to pick up the decision."
    );
    std::process::exit(PENDING_EXIT);
}

/// `NAME=REF`, its name checked.
fn binding(entry: &str, flag: &str) -> Result<(String, SecretRef)> {
    let Some((name, reference)) = entry.split_once('=') else {
        bail!("{flag} takes NAME=REF, such as GH_TOKEN=pass://Agents/GitHub PAT");
    };
    if !valid_name(name) {
        bail!("{flag}: {name:?} is not a variable name (letters, digits, and _)");
    }
    Ok((name.to_owned(), parse(reference)?))
}

fn parse(reference: &str) -> Result<SecretRef> {
    SecretRef::parse(reference)
        .with_context(|| format!("{reference:?} is not a reference (SCHEME://VAULT/ITEM[/FIELD])"))
}

/// Each answered value in its own reference's place. The worker answers a `--request`
/// with that request's items in their order, so position means nothing: an answer for a
/// reference not named, twice, or missing one is refused and nothing runs.
fn by_reference(
    references: &[SecretRef],
    answered: Vec<wire::RevealedValue>,
) -> Result<Vec<Secret>> {
    let mut values: Vec<Option<Secret>> = references.iter().map(|_| None).collect();
    for revealed in answered {
        let Some(index) = references
            .iter()
            .position(|reference| same(reference, &revealed.reference))
        else {
            bail!(
                "The worker answered a value for a reference this command did not name; nothing ran"
            );
        };
        if values[index].is_some() {
            bail!(
                "The worker answered {} twice; nothing ran",
                references[index]
            );
        }
        values[index] = Some(Secret::from(revealed.value));
    }
    values
        .into_iter()
        .zip(references)
        .map(|(value, reference)| {
            value.with_context(|| {
                format!("The worker answered no value for {reference}; nothing ran")
            })
        })
        .collect()
}

/// Whether two references read the same field of the same item, the field defaulting as
/// a reference reads.
fn same(a: &SecretRef, b: &SecretRef) -> bool {
    a.scheme() == b.scheme()
        && a.vault() == b.vault()
        && a.item() == b.item()
        && a.field_or_default() == b.field_or_default()
}

/// The index of `reference` among `references`, added once.
fn index(references: &mut Vec<SecretRef>, reference: SecretRef) -> usize {
    match references.iter().position(|known| same(known, &reference)) {
        Some(found) => found,
        None => {
            references.push(reference);
            references.len() - 1
        }
    }
}

pub(crate) fn exec(args: ExecArgs) -> Result<()> {
    // Everything is checked before any value is asked for.
    let mut references = Vec::new();
    let mut env = Vec::new();
    for entry in &args.env {
        let (name, reference) = binding(entry, "--env")?;
        env.push((name, index(&mut references, reference)));
    }
    let mut files = Vec::new();
    for entry in &args.file {
        let (name, reference) = binding(entry, "--file")?;
        files.push((name, index(&mut references, reference)));
    }
    let stdin = match &args.stdin {
        Some(reference) => Some(index(&mut references, parse(reference)?)),
        None => None,
    };
    let app = match &args.github_app {
        Some(entry) => {
            let (name, reference) = binding(entry, "--github-app")?;
            let app_id = args.app_id.clone().unwrap_or_default();
            let repo = args.repo.clone().unwrap_or_default();
            if !crate::github_app::valid_app_id(&app_id) {
                bail!("--app-id takes the App's numeric ID");
            }
            if !crate::github_app::valid_repo(&repo) {
                bail!("--repo takes OWNER/REPO");
            }
            Some((name, index(&mut references, reference), app_id, repo))
        }
        None => None,
    };
    let mut names: Vec<&str> = env
        .iter()
        .chain(&files)
        .map(|(name, _)| name.as_str())
        .chain(app.iter().map(|(name, ..)| name.as_str()))
        .collect();
    names.sort_unstable();
    if let Some(twice) = names.windows(2).find(|pair| pair[0] == pair[1]) {
        bail!("{} is given twice", twice[0]);
    }
    if references.is_empty() {
        bail!("Name a value with --env, --stdin, --file, or --github-app");
    }
    if references.len() > MAX_REFERENCES {
        bail!("At most {MAX_REFERENCES} values per command");
    }
    let (program, rest) = args
        .command
        .split_first()
        .context("Name the command after --")?;

    let client = worker()?;
    let wait = wait_ms(args.wait);
    let params = serde_json::to_value(SecretRevealArgs {
        references: references.clone(),
        reason: args.reason.clone(),
        command: args
            .command
            .iter()
            .map(|word| word.to_string_lossy().into_owned())
            .collect(),
        wait_ms: wait,
        request: args.request.clone(),
        any_vault: args.any_vault,
    })?;
    let answer = match call(&client, wire::SECRET_REVEAL, params, wait) {
        Ok(answer) => answer,
        Err(error) => return undecided(error, "exec"),
    };
    drop(client);
    let answer: SecretRevealAnswer =
        serde_json::from_value(answer).context("The worker's answer is not secret_reveal's")?;
    let values = by_reference(&references, answer.values)?;
    // A value named twice gets its own copy each time.
    let copy = |index: usize| Secret::new(values[index].expose().to_vec());
    let mut command = Exec::new(program, rest);
    for (name, index) in env {
        command = command.env(name, copy(index));
    }
    for (name, index) in files {
        command = command.file(name, copy(index));
    }
    if let Some(index) = stdin {
        command = command.stdin(copy(index));
    }
    if let Some((name, index, app_id, repo)) = &app {
        let api = args.github_api.as_deref().unwrap_or(crate::github_app::API);
        let token =
            crate::github_app::installation_token(values[*index].expose(), app_id, repo, api)
                .context("vendetta secret exec --github-app")?;
        command = command.env(name.clone(), token);
    }
    drop(values);
    match command.run() {
        Ok(status) => exit_with(status),
        Err(RunError::Spawn(error)) => {
            let program = program.to_string_lossy();
            eprintln!("vendetta secret exec: {program}: {error}");
            let code = if error.kind() == io::ErrorKind::NotFound {
                127
            } else {
                126
            };
            std::process::exit(code);
        }
        Err(error) => Err(error).context("vendetta secret exec"),
    }
}

/// What `--vault` names: `SCHEME://VAULT`, or a vault's name or id alone, whose provider
/// the worker finds.
fn vault_of(vault: &str) -> Result<(Option<String>, String)> {
    let Some((scheme, name)) = vault.split_once("://") else {
        if vault.is_empty() {
            bail!("--vault takes VAULT or SCHEME://VAULT");
        }
        return Ok((None, vault.to_owned()));
    };
    let named = VaultSelector::parse(&format!("{scheme}://{}", name.trim_end_matches('/')))
        .context("--vault takes VAULT or SCHEME://VAULT")?;
    let name = named
        .vault
        .context("--vault takes one vault, not every one")?;
    Ok((Some(named.scheme), name))
}

/// The value to save: the command's output with `--from`, else stdin, which must not be a
/// terminal.
fn value(args: &SaveArgs) -> Result<Secret> {
    if args.from {
        let (program, rest) = args
            .command
            .split_first()
            .context("Name the command after --from --")?;
        return Capture::new(program, rest)
            .run()
            .map_err(|error| match error {
                RunError::Exited(status) => anyhow::anyhow!(
                    "The command failed ({status}); its output is dropped and nothing was saved"
                ),
                error @ RunError::TooLarge(_) => lost(error),
                error => anyhow::Error::new(error).context("vendetta secret save --from"),
            });
    }
    let stdin = io::stdin();
    if stdin.is_terminal() {
        bail!(
            "Pipe the value in (printf %s \"$VALUE\" | vendetta secret save ...) or use --from -- COMMAND"
        );
    }
    read_secret(stdin.lock()).map_err(|error| match error {
        error @ RunError::TooLarge(_) => lost(error),
        error => anyhow::Error::new(error).context("vendetta secret save"),
    })
}

/// A value over what a vault takes, which nothing keeps.
fn lost(error: RunError) -> anyhow::Error {
    anyhow::anyhow!("{error}, more than a vault takes; the value is lost")
}

/// What let a request through, in words.
fn granted_words(granted: Option<&GrantedBy>) -> String {
    match granted {
        Some(by @ GrantedBy::Grant { .. }) => {
            format!("by {}", by.grant_words().unwrap_or_default())
        }
        Some(GrantedBy::Allow) => "by an allow entry".to_owned(),
        Some(GrantedBy::Yolo) => "by YOLO".to_owned(),
        Some(GrantedBy::Owner) => "as the owner".to_owned(),
        Some(GrantedBy::AnyVault) => "as the owner, outside agents' vaults".to_owned(),
        Some(GrantedBy::Config) => "by the config".to_owned(),
        None => String::new(),
    }
}

/// Asks for a grant ahead of `exec`, without any value: prints its state, and exits 75
/// with the request while the owner has not decided, 1 when denied or expired.
pub(crate) fn request(args: RequestArgs) -> Result<()> {
    let mut references = Vec::new();
    for reference in &args.references {
        index(&mut references, parse(reference)?);
    }
    if references.len() > MAX_REFERENCES {
        bail!("At most {MAX_REFERENCES} values per request");
    }
    let client = worker()?;
    let wait = wait_ms(args.wait);
    let params = serde_json::to_value(SecretRequestArgs {
        references,
        reason: args.reason.clone(),
        command: Vec::new(),
        wait_ms: wait,
        request: args.request.clone(),
    })?;
    let answer = match call(&client, wire::SECRET_REQUEST, params, wait) {
        Ok(answer) => answer,
        Err(error) => return undecided(error, "request"),
    };
    let asked: SecretRequestAnswer =
        serde_json::from_value(answer).context("The worker's answer is not secret_request's")?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&asked)?);
    }
    match asked.state {
        RequestState::Granted => {
            if !args.json {
                println!("Granted {}.", granted_words(asked.granted.as_ref()));
            }
            Ok(())
        }
        RequestState::Pending => {
            let request = asked.request.unwrap_or_default();
            eprintln!(
                "Waiting for the owner to decide request {request}. Run `vendetta secret \
                 request` again with `--request {request}` to pick up the decision."
            );
            std::process::exit(PENDING_EXIT);
        }
        RequestState::Denied => {
            eprintln!("The owner denied it.");
            std::process::exit(1);
        }
        RequestState::Expired => {
            eprintln!(
                "The request no longer reads: it expired undecided, or its grant was used \
                 (once) or revoked. Ask again."
            );
            std::process::exit(1);
        }
    }
}

/// A wait for a worker that restarts, while this process holds a value nothing else has.
#[derive(Default)]
struct Restart {
    until: Option<Instant>,
    said: &'static str,
}

impl Restart {
    /// Waits a little, saying once what ending the command loses; false when it is over.
    fn wait(&mut self, why: &'static str) -> bool {
        if Instant::now() >= *self.until.get_or_insert_with(|| Instant::now() + RESTART) {
            return false;
        }
        if std::mem::replace(&mut self.said, why) != why {
            eprintln!(
                "The Vendetta worker {why}. Waiting up to {} s for it with the value in \
                 hand: stopping this command loses the value.",
                RESTART.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(500));
        true
    }

    fn worker(&mut self) -> Result<Client> {
        loop {
            match worker() {
                Err(_) if self.wait(SILENT) => {}
                client => return client.map(Client::at_once),
            }
        }
    }
}

/// Saves over a connection of its own, as the command may have outlived the last one. When
/// no answer came, or none that is its last word, the worker is handed the value to keep:
/// it is never saved twice, and never lost while a worker answers. A value the worker
/// `held` is not here to hand over.
fn send(params: SecretSaveArgs, held: bool, wait: Option<u64>) -> Result<serde_json::Value> {
    let save = |client: &Client| {
        let params = serde_json::to_value(&params)?;
        call(client, wire::SECRET_SAVE, params, wait)
    };
    if held {
        let answer = worker().and_then(|client| save(&client));
        return answer.map_err(|error| match Answer::of(&error) {
            Answer::Lost => error.context(
                "The worker held the value: if it restarted, the value is lost, unless the vault \
                 has it, so search first",
            ),
            Answer::HostAway => error.context(
                "The host holds the value: search first, as the vault may have it, then run this \
                 again with the same --request",
            ),
            _ => error,
        });
    }
    let mut restart = Restart::default();
    let failed = loop {
        let client = restart.worker().context("The value is lost")?;
        let error = match save(&client) {
            Ok(answer) => return Ok(answer),
            Err(error) => error,
        };
        match Answer::of(&error) {
            Answer::Starting if restart.wait("is starting") => {}
            Answer::Lost | Answer::Stopping | Answer::Starting | Answer::HostAway => break error,
            Answer::Undecided(_) | Answer::Kept(_) => return Err(error),
            Answer::Final => return Err(error.context("The worker did not keep the value")),
        }
    };
    // From here on, a wait of its own: the save may have waited long for the owner.
    restart.until = None;
    let hold = serde_json::to_value(SecretSaveArgs {
        request: None,
        hold: true,
        ..params
    })?;
    loop {
        let held = restart
            .worker()
            .and_then(|client| call(&client, wire::SECRET_SAVE, hold.clone(), Some(0)));
        let last = match held {
            Err(error) => match Answer::of(&error) {
                // Kept, or on the card an earlier call of this save left open.
                Answer::Kept(_) | Answer::Undecided(_) => return Err(error),
                Answer::Final => Some(error),
                Answer::Lost | Answer::Stopping | Answer::Starting | Answer::HostAway => None,
            },
            Ok(_) => None,
        };
        if last.is_none() && restart.wait(SILENT) {
            continue;
        }
        return Err(last
            .unwrap_or(failed)
            .context("The value is lost, unless the vault has it: search before making another"));
    }
}

pub(crate) fn save(args: SaveArgs) -> Result<()> {
    let (scheme, vault) = vault_of(&args.vault)?;
    let wait = wait_ms(args.wait);
    // A value on stdin is made already: it goes to the worker, which keeps it if it
    // refuses the save.
    let checked = if args.from || args.request.is_some() {
        check(&args, scheme, vault, wait)?
    } else {
        Checked {
            scheme,
            vault,
            held: false,
            request: None,
        }
    };
    let field = args.field.clone();
    let fields = if checked.held {
        // The name alone, for the value the worker holds.
        field.map(|field| (field, String::new()))
    } else {
        let text = value(&args)?
            .into_string()
            .context("The value is not UTF-8 text, which no vault takes; it is lost")?;
        Some((field.unwrap_or_else(|| DEFAULT_FIELD.to_owned()), text))
    };
    let params = SecretSaveArgs {
        scheme: checked.scheme,
        vault: checked.vault,
        title: args.title,
        username: args.username,
        urls: args.urls,
        fields: fields
            .into_iter()
            .map(|(field, text)| (field, SecretValue::new(text)))
            .collect(),
        note: args.note,
        reason: args.reason,
        wait_ms: wait,
        request: checked.request,
        hold: false,
    };
    let answer = match send(params, checked.held, wait) {
        Ok(answer) => answer,
        Err(error) => {
            if let Answer::Kept(request) = Answer::of(&error) {
                eprintln!(
                    "To save the value, run `vendetta secret save` again with `--request \
                     {request}`, which runs no command and reads no stdin; --vault, --title and \
                     --field may be others."
                );
            }
            return undecided(error, "save");
        }
    };
    let saved: SecretSaveAnswer =
        serde_json::from_value(answer).context("The worker's answer is not secret_save's")?;
    println!("Saved {}", saved.reference);
    if let Some(warning) = note_warning(&saved) {
        eprintln!("{warning}");
    }
    Ok(())
}

/// What to say of a save whose note the provider failed to add.
fn note_warning(saved: &SecretSaveAnswer) -> Option<&'static str> {
    saved.note_missing.then_some(
        "Its note was not saved: the password manager took the item, then failed to add the \
         note. Add it there, or ask the owner to.",
    )
}

/// Where a save goes, as far as it is known.
struct Checked {
    scheme: Option<String>,
    vault: String,
    /// The worker holds `request`'s value.
    held: bool,
    request: Option<String>,
}

/// Everything that would refuse the save does so here, and the owner decides, before the
/// command makes a value that could be lost. Exits 75 while the owner has not decided.
fn check(
    args: &SaveArgs,
    scheme: Option<String>,
    vault: String,
    wait: Option<u64>,
) -> Result<Checked> {
    let fields = match &args.field {
        Some(field) => vec![field.clone()],
        // The request's own.
        None if args.request.is_some() => Vec::new(),
        None => vec![DEFAULT_FIELD.to_owned()],
    };
    let check = serde_json::to_value(SecretSaveCheckArgs {
        scheme,
        vault,
        title: args.title.clone(),
        username: args.username.clone(),
        urls: args.urls.clone(),
        fields,
        note: args.note.clone(),
        reason: args.reason.clone(),
        ask: args.from,
        wait_ms: wait,
        request: args.request.clone(),
    })?;
    let checked = match call(&worker()?, wire::SECRET_SAVE_CHECK, check, wait) {
        Ok(answer) => answer,
        Err(error) => return undecided(error, "save"),
    };
    let checked: SecretSaveCheckAnswer = serde_json::from_value(checked)
        .context("The worker's answer is not secret_save_check's")?;
    Ok(Checked {
        scheme: Some(checked.scheme),
        vault: checked.vault.id,
        held: checked.held,
        request: checked.request,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_without_its_note_is_told() {
        let answer = |note_missing: bool| -> SecretSaveAnswer {
            serde_json::from_value(serde_json::json!({
                "reference": "pass://Agents/CI", "granted": {"by": "owner"},
                "item": {"id": "i", "vault": {"id": "v", "name": "Agents"}, "title": "CI",
                         "kind": "login", "fields": ["password"]},
                "note_missing": note_missing,
            }))
            .unwrap()
        };
        assert!(
            note_warning(&answer(true))
                .unwrap()
                .contains("note was not saved")
        );
        assert_eq!(note_warning(&answer(false)), None);
    }

    #[test]
    fn bindings_are_checked_before_anything_is_asked() {
        let (name, reference) = binding("GH_TOKEN=pass://Agents/GitHub PAT", "--env").unwrap();
        assert_eq!(name, "GH_TOKEN");
        assert_eq!(reference.to_string(), "pass://Agents/GitHub PAT");
        for bad in [
            "GH_TOKEN",
            "1X=pass://A/B",
            "A-B=pass://A/B",
            "X=not a reference",
        ] {
            assert!(binding(bad, "--env").is_err(), "{bad} is refused");
        }
        let mut references = Vec::new();
        let first = index(&mut references, parse("pass://A/B").unwrap());
        let again = index(&mut references, parse("pass://A/B").unwrap());
        assert_eq!((first, again, references.len()), (0, 0, 1));
    }

    #[test]
    fn grants_are_named_without_values() {
        let grant = GrantedBy::grant("g-1");
        assert_eq!(granted_words(Some(&grant)), "by grant g-1");
        let grants = GrantedBy::grants(["g-1".to_owned(), "g-2".to_owned()]);
        assert_eq!(granted_words(grants.as_ref()), "by grants g-1, g-2");
        assert_eq!(granted_words(Some(&GrantedBy::Allow)), "by an allow entry");
        assert_eq!(granted_words(None), "");
    }

    #[test]
    fn values_go_by_their_own_reference_whatever_the_order() {
        let (gh, npm) = (
            parse("pass://A/GitHub").unwrap(),
            parse("pass://A/npm/token").unwrap(),
        );
        let answer = |pairs: &[(&SecretRef, &str)]| -> Vec<wire::RevealedValue> {
            pairs
                .iter()
                .map(|(reference, value)| wire::RevealedValue {
                    reference: (*reference).clone(),
                    value: SecretValue::new((*value).to_owned()),
                })
                .collect()
        };
        // Asked GitHub then npm; the worker answers in the request's order.
        let asked = [gh.clone(), npm.clone()];
        let values = by_reference(
            &asked,
            answer(&[(&npm, "made-up-npm"), (&gh, "made-up-gh")]),
        )
        .unwrap();
        assert!(values[0].expose() == b"made-up-gh" && values[1].expose() == b"made-up-npm");
        // The default field written out is the same reference.
        let written = parse("pass://A/GitHub/password").unwrap();
        let values = by_reference(&[written], answer(&[(&gh, "made-up-gh")])).unwrap();
        assert!(values[0].expose() == b"made-up-gh");
        // Another reference, one twice, or one missing: refused.
        let other = parse("pass://A/Other").unwrap();
        assert!(by_reference(&asked, answer(&[(&gh, "a"), (&other, "b")])).is_err());
        assert!(by_reference(&asked, answer(&[(&gh, "a"), (&gh, "b")])).is_err());
        assert!(by_reference(&asked, answer(&[(&gh, "a")])).is_err());
    }

    #[test]
    fn a_vault_is_a_name_alone_or_with_its_scheme() {
        let plain = |name: &str| (None, name.to_owned());
        assert_eq!(vault_of("Agents").unwrap(), plain("Agents"));
        let named = |scheme: &str, name: &str| (Some(scheme.to_owned()), name.to_owned());
        assert_eq!(vault_of("pass://Agents/").unwrap(), named("pass", "Agents"));
        assert_eq!(vault_of("pass://A%2FB").unwrap(), named("pass", "A/B"));
        for bad in ["", "pass://", "://Agents", "pass://*", "pass://A/B"] {
            assert!(vault_of(bad).is_err(), "{bad:?} is refused");
        }
    }

    #[test]
    fn waits_are_capped() {
        assert_eq!(wait_ms(None), None);
        assert_eq!(wait_ms(Some(1)), Some(1000));
        assert_eq!(wait_ms(Some(100_000)), Some(MAX_WAIT_MS));
    }
}
