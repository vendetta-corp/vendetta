//! `vendetta secret request`, `exec`, and `save`: a grant asked for ahead
//! (`secret_request`), values from the worker (`secret_reveal`) handed to a command by
//! `vendetta-secret-exec`, and a new item from stdin or a command's output (`secret_save`).
//! None prints a value.

use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::{self, IsTerminal},
    time::Duration,
};
use vendetta_protocol::{
    Client,
    secrets::{
        self as wire, DEFAULT_FIELD, DEFAULT_WAIT_MS, GrantedBy, MAX_REFERENCES, MAX_WAIT_MS,
        RequestState, SecretRef, SecretRequestAnswer, SecretRequestArgs, SecretRevealAnswer,
        SecretRevealArgs, SecretSaveAnswer, SecretSaveArgs, SecretValue, StatusAnswer,
    },
};
use vendetta_secret_exec::{
    Capture, Error as RunError, Exec, Secret, exit_with, read_secret, valid_name,
};

/// What a call the owner has not decided exits with (EX_TEMPFAIL); it prints the request.
pub(crate) const PENDING_EXIT: i32 = 75;

/// How much longer than its wait a call may take before the CLI gives up on the worker.
const SLACK: Duration = Duration::from_secs(60);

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
    #[arg(long)]
    json: bool,
}

#[derive(clap::Args)]
pub struct SaveArgs {
    /// The vault: its name or id, or SCHEME://VAULT when more than one manager runs.
    #[arg(long)]
    vault: String,
    #[arg(long)]
    title: String,
    /// The field the value goes in.
    #[arg(long, default_value = DEFAULT_FIELD)]
    field: String,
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
    /// Pick up the decision on a request an earlier run printed; reads no value and runs
    /// no command, as the worker holds the value.
    #[arg(long, value_name = "ID")]
    request: Option<String>,
    /// Take the value from COMMAND's output, never shown, in place of stdin.
    #[arg(long, requires = "command")]
    from: bool,
    /// With --from: the command and its arguments, after `--`.
    #[arg(last = true, requires = "from", value_name = "COMMAND")]
    command: Vec<OsString>,
}

pub(crate) fn worker() -> Result<Client> {
    Client::connect(&vendetta_protocol::socket_path()?, "cli")
        .context("The Vendetta worker is not running; start it with `vendetta notify start`")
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

/// The request an undecided call names: `secrets_pending: request ID`.
fn pending_request(error: &anyhow::Error) -> Option<String> {
    let text = format!("{error:#}");
    let (_, rest) = text.split_once("secrets_pending")?;
    let id = rest
        .trim_start_matches(':')
        .trim()
        .strip_prefix("request")?
        .trim();
    let id: String = id
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    (!id.is_empty()).then_some(id)
}

/// Exits 75 with the request when the owner has not decided; else the error.
pub(crate) fn undecided(error: anyhow::Error, command: &str) -> Result<()> {
    let Some(request) = pending_request(&error) else {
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

/// The scheme and vault `--vault` names: `SCHEME://VAULT`, or a vault of the one running
/// manager.
fn vault_of(client: &Client, vault: &str) -> Result<(String, String)> {
    if let Some((scheme, name)) = vault.split_once("://") {
        let name = name.trim_end_matches('/');
        if scheme.is_empty() || name.is_empty() || name.contains('/') {
            bail!("--vault takes VAULT or SCHEME://VAULT");
        }
        let name = name.replace("%2F", "/").replace("%25", "%");
        return Ok((scheme.to_owned(), name));
    }
    let status: StatusAnswer =
        serde_json::from_value(client.call(wire::SECRET_STATUS, serde_json::json!({}))?)?;
    match &status.providers[..] {
        [] => bail!("No password manager is running"),
        [only] => Ok((only.scheme.clone(), vault.to_owned())),
        several => {
            let schemes: Vec<&str> = several
                .iter()
                .map(|provider| provider.scheme.as_str())
                .collect();
            bail!(
                "Name the vault as SCHEME://{vault}, one of: {}",
                schemes.join(", ")
            )
        }
    }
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
                RunError::Exited(status) => {
                    anyhow::anyhow!("The command failed ({status}); nothing was saved")
                }
                error => anyhow::Error::new(error).context("vendetta secret save --from"),
            });
    }
    let stdin = io::stdin();
    if stdin.is_terminal() {
        bail!(
            "Pipe the value in (printf %s \"$VALUE\" | vendetta secret save ...) or use --from -- COMMAND"
        );
    }
    read_secret(stdin.lock()).context("vendetta secret save")
}

/// What let a request through, in words.
fn granted_words(granted: Option<&GrantedBy>) -> String {
    match granted {
        Some(GrantedBy::Grant { grant }) => format!("by grant {grant}"),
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

pub(crate) fn save(args: SaveArgs) -> Result<()> {
    let client = worker()?;
    let (scheme, vault) = vault_of(&client, &args.vault)?;
    // Picking up a decision sends no value: the worker held it.
    let fields = if args.request.is_some() {
        BTreeMap::new()
    } else {
        let text = value(&args)?
            .into_string()
            .context("The value is not UTF-8 text")?;
        BTreeMap::from([(args.field.clone(), SecretValue::new(text))])
    };
    let wait = wait_ms(args.wait);
    let params = serde_json::to_value(SecretSaveArgs {
        scheme,
        vault,
        title: args.title.clone(),
        username: args.username.clone(),
        urls: args.urls.clone(),
        fields,
        note: args.note.clone(),
        reason: args.reason.clone(),
        wait_ms: wait,
        request: args.request.clone(),
    })?;
    let answer = match call(&client, wire::SECRET_SAVE, params, wait) {
        Ok(answer) => answer,
        Err(error) => return undecided(error, "save"),
    };
    let saved: SecretSaveAnswer =
        serde_json::from_value(answer).context("The worker's answer is not secret_save's")?;
    println!("Saved {}", saved.reference);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_answer_names_its_request() {
        let error = anyhow::anyhow!("secrets_pending: request req-0123abcd");
        assert_eq!(pending_request(&error).as_deref(), Some("req-0123abcd"));
        let wrapped = anyhow::anyhow!("secrets_pending: request r9f").context("secret_reveal");
        assert_eq!(pending_request(&wrapped).as_deref(), Some("r9f"));
        assert_eq!(pending_request(&anyhow::anyhow!("secrets_denied")), None);
        assert_eq!(pending_request(&anyhow::anyhow!("secrets_pending")), None);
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
        let grant = GrantedBy::Grant {
            grant: "g-1".to_owned(),
        };
        assert_eq!(granted_words(Some(&grant)), "by grant g-1");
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
    fn waits_are_capped() {
        assert_eq!(wait_ms(None), None);
        assert_eq!(wait_ms(Some(1)), Some(1000));
        assert_eq!(wait_ms(Some(100_000)), Some(MAX_WAIT_MS));
    }
}
