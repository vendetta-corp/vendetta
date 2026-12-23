//! `vendetta share` and the parts of `vendetta people` that ask the worker
//! (`list`, `connect`, `rename`), as the apps do (docs/dev/plans/sharing.md,
//! "CLI"). Agents use them as people use their apps; only the owner changes
//! what acts with their credentials.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::time::Duration;
use vendetta_protocol_rt::Client;

/// How long a call that may reach another person's worker waits.
const SLOW: Duration = Duration::from_secs(75);

#[derive(clap::Args, Debug, Default)]
pub struct Share {
    /// `everyone`, `host` (the agents this worker starts on its own
    /// host), a person, one of your projects, or PERSON/PROJECT;
    /// `person:NAME` and `project:NAME` when a word names both.
    pub target: Option<String>,
    /// Your Claude login.
    #[arg(long)]
    pub claude: bool,
    /// Where TARGET's Claude login comes from: `own` (this worker's),
    /// `coordinator`, or `default` (the worker's `[claude] login`).
    #[arg(long, value_name = "SOURCE", value_parser = ["own", "coordinator", "default"])]
    pub claude_login: Option<String>,
    /// Your Codex (ChatGPT) login, from TARGET's Claude source.
    #[arg(long)]
    pub codex: bool,
    /// Your Antigravity (Google) login, from TARGET's Claude source.
    #[arg(long)]
    pub agy: bool,
    /// Your Git login, for the hosts you allow.
    #[arg(long)]
    pub git: bool,
    /// Transcription and reading aloud, through your worker.
    #[arg(long)]
    pub voice: bool,
    /// One of your skills, by name.
    #[arg(long, value_name = "NAME")]
    pub skill: Vec<String>,
    /// One of your MCP servers, by name: every tool it lists, later ones too.
    #[arg(long, value_name = "NAME")]
    pub mcp: Vec<String>,
    /// One tool of one of your MCP servers: SERVER/TOOL.
    #[arg(long, value_name = "SERVER/TOOL")]
    pub tool: Vec<String>,
    /// A whole vault: SCHEME://VAULT, by name or id.
    #[arg(long, value_name = "REF")]
    pub vault: Vec<String>,
    /// One item: SCHEME://VAULT/ITEM, by name or id.
    #[arg(long, value_name = "REF")]
    pub item: Vec<String>,
    /// With `host`: the owner's own agents do not get these, on every host:
    /// `skill:NAME`, `mcp:NAME`, `tool:SERVER/TOOL`.
    #[arg(long, value_name = "WHAT")]
    pub skip: Vec<String>,
    /// With `host`: they get these again.
    #[arg(long, value_name = "WHAT")]
    pub unskip: Vec<String>,
    /// Stop sharing what the flags name (or, with --with, the project).
    #[arg(long)]
    pub off: bool,
    /// Share the project TARGET with this person, whole.
    #[arg(long, value_name = "PERSON")]
    pub with: Option<String>,
    /// Leave PERSON/PROJECT, shared with you.
    #[arg(long)]
    pub leave: bool,
    /// Shares given and received, as JSON.
    #[arg(long)]
    pub list: bool,
    /// Print the target's list as JSON.
    #[arg(long)]
    pub json: bool,
}

impl Share {
    /// Each item flag as `what`, in order.
    fn items(&self) -> Vec<String> {
        let mut items = Vec::new();
        if self.claude {
            items.push("claude".to_owned());
        }
        if self.codex {
            items.push("codex".to_owned());
        }
        if self.agy {
            items.push("agy".to_owned());
        }
        if self.git {
            items.push("git".to_owned());
        }
        if self.voice {
            items.push("voice".to_owned());
        }
        items.extend(self.skill.iter().map(|name| format!("skill:{name}")));
        items.extend(self.mcp.iter().map(|name| format!("mcp:{name}")));
        items.extend(self.tool.iter().map(|tool| format!("tool:{tool}")));
        items.extend(self.vault.iter().map(|vault| format!("vault:{vault}")));
        items.extend(self.item.iter().map(|item| format!("item:{item}")));
        items
    }
}

fn worker() -> Result<Client> {
    vendetta_protocol_rt::worker("cli")
}

/// A refusal as the CLI says it: exit 1, or 2 when the outcome is uncertain.
fn refused(error: &anyhow::Error) -> ! {
    vendetta_protocol_rt::print_error(error);
    std::process::exit(if vendetta_protocol_rt::uncertain(error) {
        2
    } else {
        1
    });
}

/// TARGET as the store names it. A bare word is a person or one of your
/// projects; one naming both is refused.
pub fn target(word: &str, overview: &Value) -> Result<String> {
    if word == "everyone"
        || word == "host"
        || word.starts_with("person:")
        || word.starts_with("project:")
    {
        return Ok(word.to_owned());
    }
    if word.contains('/') {
        return Ok(format!("project:{word}"));
    }
    let person = overview["people"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|person| person["name"] == word);
    let project = overview["me"]["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|project| project["name"] == word);
    match (person, project) {
        (true, true) => bail!("sharing_ambiguous: say person:{word} or project:{word}"),
        (true, false) => Ok(format!("person:{word}")),
        (false, true) => Ok(format!("project:{word}")),
        (false, false) => bail!("sharing_unknown: no person or project called {word}"),
    }
}

/// The resolved list the overview holds for `to`.
pub(crate) fn list_of<'a>(overview: &'a Value, to: &str) -> Option<&'a Value> {
    if to == "everyone" || to == "host" {
        return overview.get(to).map(|list| &list["sharing"]);
    }
    let people = overview["people"].as_array().into_iter().flatten();
    if let Some(name) = to.strip_prefix("person:") {
        if let Some(admin) = overview.get("admin").filter(|admin| !admin.is_null()) {
            return (admin["name"] == name || overview["me"]["name"] == name)
                .then(|| &admin["sharing"]);
        }
        return people
            .into_iter()
            .find(|person| person["name"] == name)
            .map(|person| &person["sharing"]);
    }
    let project = to.strip_prefix("project:")?;
    match project.split_once('/') {
        Some((owner, name)) => {
            if let Some(admin) = overview.get("admin").filter(|admin| !admin.is_null()) {
                return (overview["me"]["name"] == owner)
                    .then(|| admin["project_sharing"].get(name))
                    .flatten();
            }
            people
                .into_iter()
                .find(|person| person["name"] == owner)
                .and_then(|person| person["project_sharing"].get(name))
        }
        None => overview["projects"].get(project).or_else(|| {
            // On a person's worker, one of their own.
            overview
                .get("admin")
                .and_then(|admin| admin["project_sharing"].get(project))
        }),
    }
}

/// A list as lines: each title, its detail, and where it comes from.
pub fn describe(items: &Value) -> String {
    let mut out = String::new();
    let items = items.as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        out.push_str("Nothing shared.\n");
    }
    for item in items {
        let mut line = item["title"].as_str().unwrap_or_default().to_owned();
        if let Some(detail) = item["detail"].as_str().filter(|detail| !detail.is_empty()) {
            line.push_str(&format!(" · {detail}"));
        }
        let sources: Vec<&str> = item["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if !sources.is_empty() {
            line.push_str(&format!("  (from {})", sources.join(", ")));
        }
        match item["state"].as_str() {
            Some("ok") | None => {}
            Some(state) => line.push_str(&format!("  [{state}]")),
        }
        match item["login"]["uses"].as_str() {
            Some("coordinator") => line.push_str(", from the coordinator"),
            Some(_) if item["login"]["here"].is_null() => {
                line.push_str(", from this worker (default)")
            }
            Some(_) => line.push_str(", from this worker"),
            None => {}
        }
        if let Some(restart) = item["restart"].as_array().filter(|r| !r.is_empty()) {
            let names: Vec<&str> = restart.iter().filter_map(Value::as_str).collect();
            line.push_str(&format!("  applies when {} restarts", names.join(", ")));
        }
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// `vendetta share …`.
pub fn share(args: Share) -> Result<()> {
    let client = worker()?;
    if args.list {
        let shares = client
            .call("shares", json!({}))
            .unwrap_or_else(|e| refused(&e));
        println!("{}", serde_json::to_string_pretty(&shares)?);
        return Ok(());
    }
    let word = args
        .target
        .clone()
        .context("Name what to share: everyone, a person, or a project")?;
    if args.leave {
        let (person, project) = word
            .split_once('/')
            .context("--leave takes PERSON/PROJECT")?;
        let shares = client.call("shares", json!({}))?;
        let id = shares["received"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|share| share["person"] == person && share["project"] == project)
            .and_then(|share| share["id"].as_str())
            .with_context(|| format!("share_none: {person} shares no {project} with you"))?
            .to_owned();
        let said = client
            .call("leave_share", json!({ "id": id }))
            .unwrap_or_else(|e| refused(&e));
        println!("{}", serde_json::to_string_pretty(&said)?);
        return Ok(());
    }
    if let Some(person) = &args.with {
        anyhow::ensure!(
            args.items().is_empty(),
            "--with shares the whole project; it takes no item flags"
        );
        let project = word.trim_start_matches("project:");
        let said = if args.off {
            let shares = client.call("shares", json!({}))?;
            let id = shares["given"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|share| share["person"] == person.as_str() && share["project"] == project)
                .and_then(|share| share["id"].as_str())
                .with_context(|| format!("share_none: {project} is not shared with {person}"))?
                .to_owned();
            client.call("unshare", json!({ "id": id }))
        } else {
            client.call("share", json!({"project": project, "person": person}))
        };
        let said = said.unwrap_or_else(|e| refused(&e));
        println!("{}", serde_json::to_string_pretty(&said)?);
        return Ok(());
    }
    if !args.skip.is_empty() || !args.unskip.is_empty() {
        anyhow::ensure!(
            word == "host" && args.items().is_empty() && !args.off,
            "--skip and --unskip are for `vendetta share host`, alone"
        );
        let said = client
            .call("skip_set", json!({"add": args.skip, "remove": args.unskip}))
            .unwrap_or_else(|e| refused(&e));
        let skip: Vec<&str> = said["skip"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if skip.is_empty() {
            println!("Your own agents get everything in the library");
        } else {
            println!("Your own agents skip: {}", skip.join(", "));
        }
        return Ok(());
    }
    let overview = client
        .call_timeout("people_overview", json!({}), SLOW)
        .unwrap_or_else(|e| refused(&e));
    let to = target(&word, &overview).unwrap_or_else(|e| refused(&e));
    if let Some(login) = &args.claude_login {
        anyhow::ensure!(
            args.items().is_empty() && !args.off,
            "--claude-login takes no other flags"
        );
        let said = client
            .call_timeout(
                "sharing_set",
                json!({"to": to, "what": "claude", "login": login}),
                SLOW,
            )
            .unwrap_or_else(|e| refused(&e));
        println!(
            "Claude for {to} now comes from {}",
            match said["login"].as_str() {
                Some("own") => "this worker",
                Some("coordinator") => "the coordinator",
                _ => "the worker's default",
            }
        );
        return Ok(());
    }
    let items = args.items();
    if items.is_empty() {
        let list = list_of(&overview, &to).cloned().unwrap_or(json!([]));
        if args.json {
            println!("{}", serde_json::to_string_pretty(&list)?);
        } else {
            print!("{}", describe(&list));
        }
        return Ok(());
    }
    let tools = items.iter().any(|what| {
        ["skill:", "mcp:", "tool:"]
            .iter()
            .any(|kind| what.starts_with(kind))
    });
    // Each in order, stopping at the first refusal, saying what was done.
    for what in items {
        match client.call_timeout(
            "sharing_set",
            json!({"to": to, "what": what, "on": !args.off}),
            SLOW,
        ) {
            Ok(said) => {
                println!(
                    "{} {} for {}",
                    if args.off {
                        "Stopped sharing"
                    } else {
                        "Shared"
                    },
                    said["entry"]["what"].as_str().unwrap_or(&what),
                    to,
                );
            }
            Err(error) => refused(&error),
        }
    }
    if tools {
        served(&client, SERVED)?;
    }
    Ok(())
}

/// How long `vendetta share` waits for the tools plugin to serve a change.
const SERVED: Duration = Duration::from_secs(30);

/// Returns once the tools plugin serves every target's skills and tools as
/// picked now, so an agent started next has them; says so when the plugin
/// does not run, and which targets it could not serve.
fn served(client: &Client, limit: Duration) -> Result<()> {
    use vendetta_protocol::rpc::ui::{PluginState, ToolsState};
    let deadline = std::time::Instant::now() + limit;
    loop {
        let status: ToolsState = serde_json::from_value(client.call("tools_status", json!({}))?)?;
        if status.plugin != PluginState::Running {
            println!(
                "The tools plugin is not running: skills and MCP tools reach agents once \
                 [plugins.tools] runs (`vendetta tools status`)."
            );
            return Ok(());
        }
        if status.pending.is_empty() {
            for target in status
                .targets
                .iter()
                .filter(|target| target.state == "error")
            {
                eprintln!(
                    "{}: {}",
                    target.id,
                    target.error.as_deref().unwrap_or("not served")
                );
            }
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            bail!(
                "tools_pending: the tools plugin does not serve this to {} yet; see `vendetta tools status`",
                status.pending.join(", ")
            );
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// What makes a person's address live, `fix` as the overview gives it: each
/// step, with where to do it or what to add, then what works until then.
fn fix_lines(fix: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    for step in fix["steps"].as_array().into_iter().flatten() {
        let said = ["label", "detail", "url"].map(|field| step[field].as_str());
        let said: Vec<&str> = said.into_iter().flatten().collect();
        lines.push(format!("- {}", said.join(": ")));
        let copy = step["copy"].as_str().into_iter().flat_map(str::lines);
        lines.extend(copy.map(|line| format!("    {line}")));
    }
    lines.extend(fix["note"].as_str().map(str::to_owned));
    lines
}

/// `vendetta people list [--json]`: one block per person.
pub(crate) fn people_list(json_output: bool) -> Result<()> {
    let overview = worker()?
        .call_timeout("people_overview", json!({}), SLOW)
        .unwrap_or_else(|e| refused(&e));
    if json_output {
        println!("{}", serde_json::to_string_pretty(&overview)?);
        return Ok(());
    }
    if let Some(everyone) = overview.get("everyone").filter(|e| !e.is_null()) {
        println!("Everyone");
        let line = everyone["line"].as_str().unwrap_or_default();
        println!(
            "  {}",
            if line.is_empty() {
                "Nothing shared"
            } else {
                line
            }
        );
    }
    for person in overview["people"].as_array().into_iter().flatten() {
        println!();
        println!(
            "{} ({}) · {}",
            person["display_name"].as_str().unwrap_or_default(),
            person["name"].as_str().unwrap_or_default(),
            person["status"]
                .as_str()
                .unwrap_or_default()
                .replace('_', " ")
        );
        if let Some(address) = person["address"]["url"].as_str() {
            let note = match person["address"]["state"].as_str() {
                Some("fix") => " · not live yet",
                Some("offline") => " · offline",
                _ => "",
            };
            println!("  {address}{note}");
        }
        for line in fix_lines(&person["fix"]) {
            println!("    {line}");
        }
        if let Some(line) = person["line"].as_str().filter(|line| !line.is_empty()) {
            println!("  {line}");
        }
        if person["outdated"] == true {
            println!(
                "  Runs an older Vendetta: vendetta people update {}",
                person["name"].as_str().unwrap_or_default()
            );
        }
        if person["master"] == false {
            println!("  Their own Master: off");
        }
        if let Some(account) = person["account"].as_str() {
            println!("  {account}");
        }
        if let Some(setup) = person["setup"].as_object() {
            println!(
                "  Setting up: {} ({})",
                setup
                    .get("step")
                    .and_then(Value::as_str)
                    .unwrap_or("starting"),
                setup
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            );
        }
    }
    if let Some(admin) = overview.get("admin").filter(|admin| !admin.is_null()) {
        println!(
            "From {}",
            admin["display_name"].as_str().unwrap_or_default()
        );
        print!("{}", describe(&admin["sharing"]));
    }
    Ok(())
}

/// `vendetta people connect NAME`: their address, a new code, a QR code in
/// the terminal, and the invite to copy.
pub fn people_connect(name: &str) -> Result<()> {
    let said = worker()?
        .call_timeout("people_connect", json!({ "name": name }), SLOW)
        .unwrap_or_else(|e| refused(&e));
    println!("Address: {}", said["url"].as_str().unwrap_or_default());
    println!("Code: {}", said["code"].as_str().unwrap_or_default());
    if let Some(qr) = said["qr"].as_str()
        && let Ok(code) = qrcode::QrCode::new(qr.as_bytes())
    {
        let image = code
            .render::<qrcode::render::unicode::Dense1x2>()
            .quiet_zone(true)
            .build();
        println!("{image}");
    }
    if let Some(fallback) = said["fallback_url"].as_str() {
        println!("Until their address is live: {fallback}");
    }
    println!("{}", said["invite"].as_str().unwrap_or_default());
    Ok(())
}

/// `vendetta people rename NAME DISPLAY`.
pub fn people_rename(name: &str, display_name: &str) -> Result<()> {
    let said = worker()?
        .call(
            "people_rename",
            json!({"name": name, "display_name": display_name}),
        )
        .unwrap_or_else(|e| refused(&e));
    println!(
        "{}",
        renamed(name, display_name, said["display_name"].as_str())
    );
    Ok(())
}

/// What a rename says: `shown` is what lists call them now.
fn renamed(name: &str, asked: &str, shown: Option<&str>) -> String {
    match shown {
        Some(shown) if shown != asked => {
            format!("{name} is shown as {shown}: someone else is called {asked} too")
        }
        _ => format!("{name} is now shown as {asked}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rename_to_a_name_in_use_says_what_lists_show() {
        assert_eq!(
            renamed("ana2", "Bea", Some("Bea")),
            "ana2 is now shown as Bea"
        );
        assert_eq!(
            renamed("ana2", "Ana", Some("ana2")),
            "ana2 is shown as ana2: someone else is called Ana too"
        );
    }

    fn fixture() -> Value {
        let text = include_str!("../../../../../fixtures/kit/people_overview.json");
        serde_json::from_str::<Value>(text).unwrap()
    }

    #[test]
    fn an_address_not_live_yet_says_each_step_that_fixes_it() {
        let fix = json!({"title": "Fix Boris's address", "note": "Until then, the port.", "steps": [
            {"label": "Define it", "detail": "In the console", "url": "https://example.com/new"},
            {"label": "Or every name at once", "copy": "{\n  \"a\": 1\n}"},
        ]});
        assert_eq!(
            fix_lines(&fix),
            [
                "- Define it: In the console: https://example.com/new",
                "- Or every name at once",
                "    {",
                "      \"a\": 1",
                "    }",
                "Until then, the port.",
            ]
        );
        assert!(fix_lines(&Value::Null).is_empty());
    }

    #[test]
    fn a_word_is_a_person_or_a_project_and_never_both() {
        let overview = fixture()["overview"].clone();
        assert_eq!(target("ana", &overview).unwrap(), "person:ana");
        assert_eq!(target("vendetta", &overview).unwrap(), "project:vendetta");
        assert_eq!(
            target("ana/pinebox", &overview).unwrap(),
            "project:ana/pinebox"
        );
        assert_eq!(target("everyone", &overview).unwrap(), "everyone");
        assert_eq!(target("host", &overview).unwrap(), "host");
        let mut both = overview.clone();
        both["me"]["projects"][0]["name"] = json!("ana");
        assert!(
            target("ana", &both)
                .unwrap_err()
                .to_string()
                .starts_with("sharing_ambiguous: say person:ana or project:ana")
        );
        assert_eq!(target("person:ana", &both).unwrap(), "person:ana");
        assert!(target("nobody", &overview).is_err());
    }

    #[test]
    fn each_target_shows_its_list_with_sources() {
        let fixture = fixture();
        let overview = &fixture["overview"];
        let pinebox = list_of(overview, "project:ana/pinebox").unwrap();
        let text = describe(pinebox);
        assert!(
            text.contains("gateway · Acts as you  (from project)"),
            "{text}"
        );
        assert!(text.contains("writing-plans · Plans for multi-step work  (from everyone)"));
        assert_eq!(
            list_of(overview, "everyone")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(list_of(overview, "project:vendetta").is_some());
        // On Ana's worker: what Georgi gives her.
        let theirs = &fixture["person_view"];
        assert!(list_of(theirs, "person:ana").is_some());
        assert!(list_of(theirs, "project:ana/pinebox").is_some());
    }

    #[test]
    fn flags_become_items_in_order() {
        let share = Share {
            claude: true,
            codex: true,
            agy: true,
            skill: vec!["a".into()],
            tool: vec!["web/search".into()],
            vault: vec!["pass://Team".into()],
            ..Default::default()
        };
        assert_eq!(
            share.items(),
            [
                "claude",
                "codex",
                "agy",
                "skill:a",
                "tool:web/search",
                "vault:pass://Team"
            ]
        );
    }
}
