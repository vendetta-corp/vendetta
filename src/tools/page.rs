//! The MCP gateway in the apps (plugins/tools/AGENTS.md, docs/dev/plugin-ui-tools.md):
//! pages the worker publishes as plugin `vendetta` and answers itself, the
//! owner's alone, from what the tools plugin reported (names, states, tool
//! names; never a definition or a token):
//!
//! - `mcp-gateway`, in Settings: the servers on this worker (Claude's own and
//!   those added here, Add and Remove), the other workers' gateways, and who
//!   gets what;
//! - `tools-TARGET`, a picker per target (`tools-_everyone`, `tools-_host`,
//!   `tools-PERSON`, `tools-_project-NAME`, and `tools-_machines` listing the
//!   container projects): every tool of every server, grouped by worker and
//!   server, with search and an All switch per server.
//!
//! Opening any of them has the tools plugin list every server once, and ask
//! the other workers for theirs (`browsing`).
use crate::people::sharing::{Entry, Store, To, What, resolve::resolve_in, store};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

/// The settings page and its contribution.
pub const PAGE: &str = "mcp-gateway";
/// The pickers' page prefix, built on request.
pub const PREFIX: &str = "tools-";
/// How long an opened page counts as open, for building it again and for browsing.
const OPEN_FOR: Duration = Duration::from_secs(10 * 60);
/// Pickers kept built at once.
const MAX_OPEN: usize = 24;

static OPENED: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());

/// Whether `page` is one of these.
pub fn ours(page: &str) -> bool {
    page == PAGE || page.starts_with(PREFIX)
}

/// A device opened `page`: built from now on, and the plugin browses.
pub fn opened(page: &str) {
    let mut opened = OPENED.lock().unwrap();
    opened.insert(page.to_owned(), Instant::now());
    opened.retain(|_, at| at.elapsed() < OPEN_FOR);
    while opened.len() > MAX_OPEN {
        let oldest = opened
            .iter()
            .min_by_key(|(_, at)| **at)
            .map(|(page, _)| page.clone());
        if let Some(page) = oldest {
            opened.remove(&page);
        }
    }
}

/// Whether any of these pages is open: the plugin lists everything.
pub fn browsing() -> bool {
    OPENED
        .lock()
        .unwrap()
        .values()
        .any(|at| at.elapsed() < OPEN_FOR)
}

fn plugin_running() -> bool {
    super::status()["plugin"] == "running"
}

/// The contributions: Settings' MCP gateway, and a Tools row per person in People.
pub fn contributions() -> Vec<Value> {
    if crate::people::person::is_person() {
        return Vec::new();
    }
    vec![
        json!({"id": PAGE, "slot": "settings", "label": "MCP gateway",
               "icon": {"symbol": "server"}, "order": 20, "on": {"page": PAGE}}),
        json!({"id": "tools", "slot": "people", "label": "Tools",
               "icon": {"symbol": "server"}, "order": 20, "on": {"page": "tools"}}),
    ]
}

/// The pages to publish now: the gateway's, and each picker opened lately.
pub fn pages() -> Vec<(String, Value)> {
    if crate::people::person::is_person() {
        return Vec::new();
    }
    let input = Input::now();
    let mut pages = vec![(PAGE.to_owned(), gateway(&input))];
    let opened: Vec<String> = OPENED
        .lock()
        .unwrap()
        .iter()
        .filter(|(page, at)| page.starts_with(PREFIX) && at.elapsed() < OPEN_FOR)
        .map(|(page, _)| page.clone())
        .collect();
    for page in opened {
        if let Ok(built) = picker(&input, &page) {
            pages.push((page, built));
        }
    }
    pages
}

/// A node key from free text: short, or hashed.
fn key(prefix: &str, text: &str) -> String {
    if text.len() <= 120 && !text.contains(char::is_control) {
        format!("{prefix}:{text}")
    } else {
        let digest = Sha256::digest(text.as_bytes());
        format!(
            "{prefix}:{}",
            digest
                .iter()
                .take(8)
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        )
    }
}

#[derive(Default)]
struct Builder {
    nodes: Map<String, Value>,
}

impl Builder {
    fn add(&mut self, key: &str, node: Value) -> String {
        self.nodes.insert(key.to_owned(), node);
        key.to_owned()
    }
}

/// A server of this worker's, as the plugin reported it.
pub(crate) struct Local {
    pub name: String,
    pub state: String,
    pub reason: Option<String>,
    pub transport: String,
    pub source: String,
    pub tools: Option<Vec<String>>,
}

fn locals() -> Vec<Local> {
    super::shared::reported("mcp")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            Some(Local {
                name: item["name"].as_str()?.to_owned(),
                state: item["state"].as_str().unwrap_or("ok").to_owned(),
                reason: item["reason"].as_str().map(str::to_owned),
                transport: item["transport"].as_str().unwrap_or("stdio").to_owned(),
                source: item["source"].as_str().unwrap_or_default().to_owned(),
                tools: item["tools"].as_array().map(|tools| {
                    tools
                        .iter()
                        .filter_map(|tool| tool.as_str().map(str::to_owned))
                        .collect()
                }),
            })
        })
        .collect()
}

/// Another worker's gateway, as the plugin last reached it.
pub(crate) struct Remote {
    pub provider: String,
    pub online: bool,
    pub servers: Vec<(String, Vec<String>)>,
    pub skills: Vec<(String, String)>,
}

fn remotes() -> Vec<Remote> {
    let mut remotes: Vec<Remote> = super::shared::fleet()
        .into_iter()
        .filter_map(|entry| {
            Some(Remote {
                provider: entry["provider"].as_str()?.to_owned(),
                online: entry["online"] == true,
                servers: entry["servers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|server| {
                        Some((
                            server["name"].as_str()?.to_owned(),
                            server["tools"]
                                .as_array()?
                                .iter()
                                .filter_map(|tool| tool.as_str().map(str::to_owned))
                                .collect(),
                        ))
                    })
                    .collect(),
                skills: entry["skills"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|skill| {
                        Some((
                            skill["name"].as_str()?.to_owned(),
                            skill["description"].as_str().unwrap_or_default().to_owned(),
                        ))
                    })
                    .collect(),
            })
        })
        .collect();
    // The coordinator's last, workers by name.
    remotes.sort_by_key(|remote| (remote.provider == "coordinator", remote.provider.clone()));
    remotes
}

/// What the pages are built from, read once per build.
pub(crate) struct Input {
    pub running: bool,
    pub enrolled: bool,
    pub locals: Vec<Local>,
    pub remotes: Vec<Remote>,
    /// Each target's page, title, and `To`.
    pub targets: Vec<(String, String, To)>,
    pub projects: Vec<String>,
    /// This worker's skills as the plugin reported them.
    pub skills: Vec<Value>,
    pub store: Store,
}

impl Input {
    /// As the worker holds it now.
    pub fn now() -> Self {
        Self {
            running: plugin_running(),
            enrolled: crate::worker::coordinator::enrolled(),
            locals: locals(),
            remotes: remotes(),
            targets: targets(),
            projects: crate::people::sharing::admin_projects(),
            skills: super::shared::reported("skills").unwrap_or_default(),
            store: store::read(&crate::people::sharing::admin_state()).unwrap_or_default(),
        }
    }
}

fn provider_title(provider: &str) -> String {
    if provider == "coordinator" {
        "Coordinator".to_owned()
    } else {
        provider.to_owned()
    }
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// Every target a picker is for: its page, title, and `To`.
fn targets() -> Vec<(String, String, To)> {
    let mut targets = vec![
        (
            format!("{PREFIX}_everyone"),
            "Everyone".to_owned(),
            To::Everyone,
        ),
        (
            format!("{PREFIX}_host"),
            "This worker's agents".to_owned(),
            To::Host,
        ),
    ];
    let state = crate::people::sharing::admin_state();
    if let Ok(registry) = crate::people::members::registry::Store::peek(&state) {
        for instance in registry.instances {
            let title = instance
                .display_name
                .clone()
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| instance.name.clone());
            targets.push((
                format!("{PREFIX}{}", instance.name),
                title,
                To::Person(instance.name),
            ));
        }
    }
    for project in crate::people::sharing::admin_projects() {
        targets.push((
            format!("{PREFIX}_project-{project}"),
            project.clone(),
            To::Project {
                owner: None,
                name: project,
            },
        ));
    }
    targets
}

/// What `to` gets now: its skills, servers whole, and tools one by one.
fn picks(store: &Store, to: &To) -> (BTreeSet<String>, BTreeSet<String>, BTreeSet<String>) {
    let (mut skills, mut servers, mut tools) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for item in resolve_in(store, to) {
        match item.what {
            What::Skill(name) => {
                skills.insert(name);
            }
            What::Mcp(name) => {
                servers.insert(name);
            }
            What::Tool { server, tool } => {
                tools.insert(format!("{server}/{tool}"));
            }
            _ => {}
        }
    }
    (skills, servers, tools)
}

/// How many tools `to` gets, counting a server picked whole as its tools now.
fn tool_count(
    servers: &BTreeSet<String>,
    tools: &BTreeSet<String>,
    locals: &[Local],
    remotes: &[Remote],
) -> usize {
    let mut count = 0;
    for server in servers {
        count += match super::shared::remote(server) {
            Some((name, provider)) => remotes
                .iter()
                .find(|remote| remote.provider == provider)
                .and_then(|remote| remote.servers.iter().find(|(server, _)| server == name))
                .map_or(0, |(_, tools)| tools.len()),
            None => locals
                .iter()
                .find(|local| &local.name == server)
                .and_then(|local| local.tools.as_ref())
                .map_or(0, Vec::len),
        };
    }
    count
        + tools
            .iter()
            .filter(|pick| {
                pick.split_once('/')
                    .is_none_or(|(server, _)| !servers.contains(server))
            })
            .count()
}

/// The settings page.
pub(crate) fn gateway(input: &Input) -> Value {
    let mut page = Builder::default();
    let (locals, remotes, running) = (&input.locals, &input.remotes, input.running);
    let tools: usize = locals
        .iter()
        .filter_map(|local| local.tools.as_ref().map(Vec::len))
        .sum();
    let subtitle = if !running {
        "The tools plugin is off".to_owned()
    } else if locals.is_empty() {
        "No MCP servers yet".to_owned()
    } else {
        format!(
            "{} · {}",
            plural(locals.len(), "server", "servers"),
            plural(tools, "tool", "tools")
        )
    };
    let mut top = vec![page.add(
        "head",
        json!({"kind": "header", "title": "MCP gateway", "subtitle": subtitle}),
    )];
    if !running {
        let empty = page.add(
            "off:empty",
            json!({"kind": "empty", "title": "The tools plugin is off",
                   "text": "Add [plugins.tools] to config.toml to share your MCP servers and skills."}),
        );
        top.push(page.add(
            "off",
            json!({"kind": "section", "title": "Servers", "children": [empty]}),
        ));
        page.add(
            "top",
            json!({"kind": "stack", "axis": "column", "children": top}),
        );
        return json!({"title": "MCP gateway", "root": "top", "nodes": page.nodes});
    }
    // This worker's servers.
    let mut servers = Vec::new();
    for local in locals {
        let count = local.tools.as_ref().map(Vec::len);
        // Its state, and what to do about it in a few words.
        let (status, tone, hint) = match local.state.as_str() {
            "failed"
                if local
                    .reason
                    .as_deref()
                    .is_some_and(|r| r.starts_with("Needs sign-in")) =>
            {
                (
                    "Needs sign-in",
                    "ask",
                    Some("Sign in to it in your Claude (/mcp)"),
                )
            }
            "failed" => (
                "Couldn't start",
                "alarm",
                Some("The tools plugin's log says why"),
            ),
            "refused" if local.source == "added" => (
                "Waiting for its token",
                "ask",
                Some("Confirm its token in Settings → Secrets"),
            ),
            "refused" => (
                "Can't be shared",
                "muted",
                Some("It uses the old SSE transport"),
            ),
            _ if count.is_none() => ("Not listed yet", "muted", None),
            _ => ("Ready", "ok", None),
        };
        let mut detail = vec![match local.transport.as_str() {
            "http" => "HTTP".to_owned(),
            "sse" => "SSE".to_owned(),
            _ => "Command".to_owned(),
        }];
        if let Some(count) = count {
            detail.push(plural(count, "tool", "tools"));
        }
        detail.push(if local.source == "added" {
            "added here".to_owned()
        } else {
            "from your Claude".to_owned()
        });
        if let Some(hint) = hint {
            detail.push(hint.to_owned());
        }
        let detail = detail.join(" · ");
        let mut row = json!({"kind": "toggle_row", "title": local.name, "detail": detail,
            "status": status, "tone": tone});
        if local.source == "added" {
            row["actions"] = json!([{"label": "Remove",
                "on": {"action": "remove_server", "args": {"name": local.name}},
                "ask": {"title": format!("Remove {}?", local.name),
                        "text": "Projects and people that take its tools lose them. Its token stays in your password manager.",
                        "choices": [{"label": "Remove", "style": "destructive",
                                     "on": {"action": "remove_server", "args": {"name": local.name}}}]}}]);
        }
        servers.push(page.add(&key("server", &local.name), row));
    }
    if servers.is_empty() {
        servers.push(page.add(
            "servers:empty",
            json!({"kind": "empty", "title": "No MCP servers yet",
                   "text": "Servers in your Claude's config show here, and those you add."}),
        ));
    }
    servers.push(page.add(
        "servers:add",
        json!({"kind": "button", "label": "Add a server", "icon": "plus", "style": "secondary",
            "on": {"action": "add_server", "args": {}},
            "ask": {"title": "Add an MCP server",
                    "text": "An HTTP server, such as another MCP gateway. Its token stays in your password manager.",
                    "note": "Confirm the token's item in Settings → Secrets, then the server is ready.",
                    "fields": [
                        {"id": "name", "label": "Name", "placeholder": "homelab"},
                        {"id": "url", "label": "URL", "placeholder": "https://gateway.example/mcp"},
                        {"id": "token", "label": "Token in your password manager", "placeholder": "pass://Vault/Item"}],
                    "choices": [{"label": "Add", "style": "primary",
                                 "on": {"action": "add_server", "args": {}}}]}}),
    ));
    servers.push(page.add(
        "servers:note",
        json!({"kind": "text", "style": "caption",
               "text": "Each project and person sees one MCP server, vendetta, with only the tools you pick for them. Servers run here, as you."}),
    ));
    top.push(page.add(
        "servers",
        json!({"kind": "section", "title": "On this worker", "children": servers}),
    ));
    // Other workers' gateways.
    if input.enrolled {
        let mut rows = Vec::new();
        for remote in remotes {
            let tools: usize = remote.servers.iter().map(|(_, tools)| tools.len()).sum();
            rows.push(page.add(
                &key("remote", &remote.provider),
                json!({"kind": "toggle_row", "title": provider_title(&remote.provider),
                    "detail": format!("{} · {}", plural(remote.servers.len(), "server", "servers"),
                                      plural(tools, "tool", "tools")),
                    "status": if remote.online { "Online" } else { "Offline" },
                    "tone": if remote.online { "ok" } else { "muted" }}),
            ));
        }
        if rows.is_empty() {
            rows.push(page.add(
                "remote:empty",
                json!({"kind": "empty", "title": "Nothing from other workers yet",
                       "text": "Other workers' servers show here once they run the tools plugin."}),
            ));
        }
        top.push(page.add(
            "remote",
            json!({"kind": "section", "title": "Other workers", "children": rows}),
        ));
    }
    // Who gets what.
    let mut rows = Vec::new();
    for (id, title, to) in &input.targets {
        let (skills, servers, tools) = picks(&input.store, to);
        let count = tool_count(&servers, &tools, locals, remotes);
        let mut parts = Vec::new();
        if count > 0 {
            parts.push(plural(count, "tool", "tools"));
        }
        if !skills.is_empty() {
            parts.push(plural(skills.len(), "skill", "skills"));
        }
        let text = if parts.is_empty() {
            "Nothing picked".to_owned()
        } else {
            parts.join(" · ")
        };
        rows.push(page.add(
            &key("who", id),
            json!({"kind": "row", "icon": {"symbol": match to {
                    To::Everyone => "team", To::Host => "server", To::Person(_) => "person", _ => "box" }},
                "title": title, "text": text, "on": {"page": id}}),
        ));
    }
    top.push(page.add(
        "who",
        json!({"kind": "section", "title": "Who gets what", "children": rows}),
    ));
    page.add(
        "top",
        json!({"kind": "stack", "axis": "column", "children": top}),
    );
    json!({"title": "MCP gateway", "root": "top", "nodes": page.nodes})
}

/// One gateway's part of a picker: its provider (empty for this worker's),
/// its title, whether it answers, and its servers' tools.
type Group = (String, String, bool, Vec<(String, Vec<String>)>);

/// A target's picker, or the container projects' list.
pub(crate) fn picker(input: &Input, page_id: &str) -> Result<Value> {
    let mut page = Builder::default();
    if page_id == format!("{PREFIX}_machines") {
        let mut rows = Vec::new();
        for project in &input.projects {
            rows.push(page.add(
                &key("project", project),
                json!({"kind": "row", "icon": {"symbol": "box"}, "title": project,
                       "on": {"page": format!("{PREFIX}_project-{project}")}}),
            ));
        }
        if rows.is_empty() {
            rows.push(page.add(
                "projects:empty",
                json!({"kind": "empty", "title": "No container projects"}),
            ));
        }
        page.add(
            "head",
            json!({"kind": "header", "title": "Tools for your projects"}),
        );
        page.add(
            "projects",
            json!({"kind": "section", "title": "Container projects", "children": rows}),
        );
        page.add(
            "top",
            json!({"kind": "stack", "axis": "column", "children": ["head", "projects"]}),
        );
        return Ok(json!({"title": "Tools", "root": "top", "nodes": page.nodes}));
    }
    let (_, title, to) = input
        .targets
        .iter()
        .find(|(id, _, _)| id == page_id)
        .with_context(|| format!("No picker {page_id}"))?;
    let (skills, servers, tools) = picks(&input.store, to);
    let target = to.to_string();
    let (locals, remotes) = (&input.locals, &input.remotes);
    let mut groups: Vec<Group> = vec![(
        String::new(),
        "This worker".to_owned(),
        true,
        locals
            .iter()
            .filter(|local| local.state != "refused")
            .map(|local| (local.name.clone(), local.tools.clone().unwrap_or_default()))
            .collect(),
    )];
    for remote in remotes {
        groups.push((
            remote.provider.clone(),
            provider_title(&remote.provider),
            remote.online,
            remote.servers.clone(),
        ));
    }
    let mut total = 0;
    let mut sections = Vec::new();
    for (provider, provider_name, online, group) in &groups {
        let mut children = Vec::new();
        for (server, server_tools) in group {
            total += server_tools.len();
            let pick_name = if provider.is_empty() {
                server.clone()
            } else {
                format!("{server}@{provider}")
            };
            let whole = servers.contains(&pick_name);
            let mut rows = vec![page.add(
                &key("all", &pick_name),
                json!({"kind": "toggle_row", "title": format!("All tools of {server}"),
                    "detail": "New tools it adds come too",
                    "value": whole,
                    "search": [server, provider_name],
                    "on": {"action": "toggle", "args": {"to": target, "what": format!("mcp:{pick_name}")}}}),
            )];
            for tool in server_tools {
                let what = format!("{pick_name}/{tool}");
                let picked = tools.contains(&what);
                let mut row = json!({"kind": "toggle_row", "title": tool,
                    "value": whole || picked,
                    "search": [tool, server, provider_name],
                    "on": {"action": "toggle", "args": {"to": target, "what": format!("tool:{what}")}}});
                if whole {
                    row["locked"] = json!(true);
                    row["status"] = json!(format!("With all of {server}"));
                }
                rows.push(page.add(&key("tool", &what), row));
            }
            if server_tools.is_empty() {
                rows.push(page.add(
                    &key("none", &pick_name),
                    json!({"kind": "text", "style": "caption",
                           "text": "Its tools show once it has been listed.",
                           "search": [server, provider_name]}),
                ));
            }
            let mut section_title = server.clone();
            if !online {
                section_title.push_str(" · offline");
            }
            children.push(page.add(
                &key("server", &pick_name),
                json!({"kind": "section", "title": section_title, "children": rows}),
            ));
        }
        if children.is_empty() {
            continue;
        }
        sections.push(page.add(
            &key(
                "provider",
                if provider.is_empty() {
                    "_here"
                } else {
                    provider
                },
            ),
            json!({"kind": "section", "title": provider_name, "children": children}),
        ));
    }
    // Skills, this worker's and the others'.
    let mut skill_rows = Vec::new();
    for item in &input.skills {
        let Some(name) = item["name"].as_str() else {
            continue;
        };
        let refused = item["state"] == "refused";
        let mut row = json!({"kind": "toggle_row", "title": name,
            "detail": item["description"].as_str().unwrap_or_default(),
            "value": skills.contains(name), "search": [name, "skill"],
            "on": {"action": "toggle", "args": {"to": target, "what": format!("skill:{name}")}}});
        if refused {
            row["locked"] = json!(true);
            row["status"] = json!("Can't be shared");
            row["detail"] = item["reason"].clone();
        }
        skill_rows.push(page.add(&key("skill", name), row));
    }
    for remote in remotes {
        for (name, description) in &remote.skills {
            let pick = format!("{name}@{}", remote.provider);
            skill_rows.push(page.add(
                &key("skill", &pick),
                json!({"kind": "toggle_row", "title": name,
                    "detail": format!("{} · {description}", provider_title(&remote.provider)),
                    "value": skills.contains(&pick), "search": [name, "skill", remote.provider],
                    "on": {"action": "toggle", "args": {"to": target, "what": format!("skill:{pick}")}}}),
            ));
        }
    }
    let picked = tool_count(&servers, &tools, locals, remotes);
    let subtitle = if total == 0 {
        "No tools listed yet".to_owned()
    } else {
        format!("{picked} of {total} tools")
    };
    let mut top = vec![page.add(
        "head",
        json!({"kind": "header", "title": format!("Tools for {title}"), "subtitle": subtitle,
               "search": true, "search_label": "Search tools"}),
    )];
    if sections.is_empty() {
        top.push(page.add(
            "empty",
            json!({"kind": "empty", "title": "No MCP servers yet",
                   "text": "Add one on the MCP gateway page in Settings."}),
        ));
    }
    top.extend(sections);
    if !skill_rows.is_empty() {
        top.push(page.add(
            "skills",
            json!({"kind": "section", "title": "Skills", "children": skill_rows}),
        ));
    }
    page.add(
        "top",
        json!({"kind": "stack", "axis": "column", "children": top}),
    );
    Ok(json!({"title": format!("Tools for {title}"), "root": "top", "nodes": page.nodes}))
}

/// One action of these pages, as the owner: a switch, or adding or removing
/// a server. The caller was checked as the owner already.
pub fn act(
    control: &mut crate::control::methods::Control,
    action: &str,
    args: &Value,
    fields: &Value,
) -> Result<Value> {
    match action {
        "toggle" => {
            let to = args["to"].as_str().context("toggle names to")?;
            let what = args["what"].as_str().context("toggle names what")?;
            let entry = Entry::parse(to, what)?;
            let store = store::read(&crate::people::sharing::admin_state())?;
            let on = !store.has(&entry);
            crate::people::sharing::route(
                control,
                "sharing_set",
                &json!({"to": to, "what": what, "on": on}),
            )?
            .context("sharing_set")?;
            Ok(json!({}))
        }
        "add_server" => {
            let field = |id: &str| fields[id].as_str().map(str::trim).unwrap_or_default();
            let (name, url, token) = (field("name"), field("url"), field("token"));
            add_server(&crate::secrets::config_path(), name, url, token)?;
            Ok(json!({"notice": format!("Added {name}. Confirm its token in Settings → Secrets.")}))
        }
        "remove_server" => {
            let name = args["name"]
                .as_str()
                .context("remove_server names a server")?;
            remove_server(&crate::secrets::config_path(), name)?;
            Ok(json!({"notice": format!("Removed {name}.")}))
        }
        _ => bail!("ui_unknown: no action {action}"),
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Writes `path` whole through a temporary file beside it, its mode kept.
fn write(path: &Path, text: &str) -> Result<()> {
    let temporary = path.with_extension("toml.tools");
    std::fs::write(&temporary, text).with_context(|| format!("Write {}", temporary.display()))?;
    if let Ok(meta) = std::fs::metadata(path) {
        std::fs::set_permissions(&temporary, meta.permissions())?;
    }
    std::fs::rename(&temporary, path).with_context(|| format!("Write {}", path.display()))
}

/// Appends `[plugins.tools.upstreams.NAME]` to the config, the rest kept as
/// written; the worker's config reload restarts the tools plugin.
pub fn add_server(path: &Path, name: &str, url: &str, token: &str) -> Result<()> {
    ensure!(
        valid_name(name),
        "A server's name is lowercase letters, digits, - and _"
    );
    ensure!(
        url.starts_with("https://")
            || url.starts_with("http://127.0.0.1")
            || url.starts_with("http://localhost"),
        "A server's URL is https:// (or http:// to this computer)"
    );
    ensure!(
        url.len() <= 1000 && !url.contains(char::is_whitespace),
        "That URL can't be used"
    );
    if !token.is_empty() {
        vendetta_protocol::secrets::SecretRef::parse(token)
            .context("The token is an item of your password manager: pass://Vault/Item")?;
    }
    let raw = match std::fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        other => other.with_context(|| format!("Read {}", path.display()))?,
    };
    let table: toml::Table = toml::from_str(&raw).context("Parse the config")?;
    let exists = table
        .get("plugins")
        .and_then(|plugins| plugins.get("tools"))
        .and_then(|tools| tools.get("upstreams"))
        .and_then(|upstreams| upstreams.get(name))
        .is_some();
    ensure!(!exists, "A server called {name} is there already");
    ensure!(
        super::shared::reported("mcp")
            .unwrap_or_default()
            .iter()
            .all(|item| item["name"] != name),
        "Your Claude has a server called {name}: pick another name"
    );
    let mut text = raw;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("\n[plugins.tools.upstreams.{name}]\n"));
    text.push_str(&format!("url = {}\n", toml::Value::String(url.to_owned())));
    if !token.is_empty() {
        text.push_str(&format!(
            "token = {{ secret = {} }}\n",
            toml::Value::String(token.to_owned())
        ));
    }
    let _: toml::Table = toml::from_str(&text).context("The result does not parse")?;
    write(path, &text)
}

/// Removes `[plugins.tools.upstreams.NAME]`, the rest kept as written.
pub fn remove_server(path: &Path, name: &str) -> Result<()> {
    let raw = std::fs::read_to_string(path).with_context(|| format!("Read {}", path.display()))?;
    let lines: Vec<&str> = raw.split_inclusive('\n').collect();
    let header = |line: &str| {
        let line = line.trim();
        line.starts_with('[')
            && line
                .split('#')
                .next()
                .is_some_and(|l| l.trim_end().ends_with(']'))
    };
    let named = |line: &str| {
        line.trim().split('#').next().is_some_and(|l| {
            l.trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .split('.')
                .map(|part| part.trim().trim_matches('"'))
                .collect::<Vec<_>>()
                == ["plugins", "tools", "upstreams", name]
        })
    };
    let start = lines
        .iter()
        .position(|line| header(line) && named(line))
        .context("That server was not added here: remove it from config.toml")?;
    let end = lines[start + 1..]
        .iter()
        .position(|line| header(line))
        .map_or(lines.len(), |at| start + 1 + at);
    let mut text: String = lines[..start].concat();
    // The blank line this table was added after goes with it.
    if text.ends_with("\n\n") {
        text.pop();
    }
    text.push_str(&lines[end..].concat());
    let _: toml::Table = toml::from_str(&text).context("The result does not parse")?;
    write(path, &text)
}

/// Sample worlds for the apps' mocks and checks: `ready` (servers of every
/// state, two other workers, one offline, picks for Ana), `empty` (the
/// plugin running with nothing yet, not joined), and `off`.
#[cfg(test)]
pub(crate) fn samples() -> Vec<(&'static str, Value)> {
    let local = |name: &str,
                 state: &str,
                 reason: Option<&str>,
                 transport: &str,
                 source: &str,
                 tools: Option<&[&str]>| Local {
        name: name.into(),
        state: state.into(),
        reason: reason.map(Into::into),
        transport: transport.into(),
        source: source.into(),
        tools: tools.map(|tools| tools.iter().map(|tool| (*tool).into()).collect()),
    };
    let targets = vec![
        (
            format!("{PREFIX}_everyone"),
            "Everyone".to_owned(),
            To::Everyone,
        ),
        (
            format!("{PREFIX}_host"),
            "This worker's agents".to_owned(),
            To::Host,
        ),
        (
            format!("{PREFIX}ana"),
            "Ana".to_owned(),
            To::Person("ana".into()),
        ),
        (
            format!("{PREFIX}_project-vendetta"),
            "vendetta".to_owned(),
            To::Project {
                owner: None,
                name: "vendetta".into(),
            },
        ),
    ];
    let mut store = Store::default();
    for (to, what) in [
        ("person:ana", "mcp:github"),
        ("person:ana", "tool:homelab/plane_workitem"),
        ("person:ana", "tool:homelab/plane_cycle"),
        ("person:ana", "tool:bambu@arch/get_printer_status"),
        ("person:ana", "skill:notes"),
        ("host", "mcp:bambu@arch"),
        ("everyone", "skill:notes"),
    ] {
        store.add(Entry::parse(to, what).unwrap());
    }
    let ready = Input {
        running: true,
        enrolled: true,
        locals: vec![
            local(
                "github",
                "ok",
                None,
                "http",
                "user",
                Some(&[
                    "create_issue",
                    "get_file_contents",
                    "list_pull_requests",
                    "search_code",
                ]),
            ),
            local(
                "homelab",
                "ok",
                None,
                "http",
                "added",
                Some(&[
                    "karakeep_search_bookmarks",
                    "plane_cycle",
                    "plane_workitem",
                    "posthog_query",
                    "search_console_inspect_url",
                    "windmill_run_script",
                ]),
            ),
            local(
                "notion",
                "failed",
                Some("Needs sign-in on your side: sign in to it in your Claude (/mcp)"),
                "http",
                "user",
                Some(&["notion_search"]),
            ),
            local(
                "printer-cam",
                "failed",
                Some("Couldn't start on your side; the tools plugin's log says why"),
                "stdio",
                "user",
                None,
            ),
            local(
                "vault",
                "refused",
                Some(
                    "Its token isn't readable: confirm it in Settings → Secrets, then check its item",
                ),
                "http",
                "added",
                None,
            ),
            local("weather", "ok", None, "stdio", "user", None),
            local(
                "old-feed",
                "refused",
                Some("It uses the old SSE transport, which can't be shared"),
                "sse",
                "user",
                None,
            ),
        ],
        remotes: vec![
            Remote {
                provider: "arch".into(),
                online: true,
                servers: vec![(
                    "bambu".into(),
                    vec![
                        "get_printer_status".into(),
                        "camera_snapshot".into(),
                        "pause_print".into(),
                    ],
                )],
                skills: vec![(
                    "release".into(),
                    "Cut a release and publish its notes".into(),
                )],
            },
            Remote {
                provider: "coordinator".into(),
                online: false,
                servers: vec![("search".into(), vec!["web_search".into()])],
                skills: Vec::new(),
            },
        ],
        targets: targets.clone(),
        projects: vec!["pinebox".into(), "vendetta".into()],
        skills: vec![
            json!({"name": "notes", "description": "Take notes well", "state": "ok"}),
            json!({"name": "deploy", "description": "Holds a token", "state": "refused", "reason": "deploy/setup.md looks like it holds a secret"}),
        ],
        store,
    };
    let empty = Input {
        running: true,
        enrolled: false,
        locals: Vec::new(),
        remotes: Vec::new(),
        targets: targets[..2].to_vec(),
        projects: Vec::new(),
        skills: Vec::new(),
        store: Store::default(),
    };
    let off = Input {
        running: false,
        ..Input {
            store: Store::default(),
            ..empty_like(&empty)
        }
    };
    let mut out = Vec::new();
    for (name, input) in [("ready", ready), ("empty", empty), ("off", off)] {
        let mut pages = Map::new();
        pages.insert(PAGE.into(), gateway(&input));
        for (id, _, _) in &input.targets {
            pages.insert(id.clone(), picker(&input, id).unwrap());
        }
        pages.insert(
            format!("{PREFIX}_machines"),
            picker(&input, &format!("{PREFIX}_machines")).unwrap(),
        );
        out.push((name, json!({"contributions": [
            {"id": PAGE, "slot": "settings", "label": "MCP gateway", "icon": {"symbol": "server"}, "order": 20, "on": {"page": PAGE}},
            {"id": "tools", "slot": "people", "label": "Tools", "icon": {"symbol": "server"}, "order": 20, "on": {"page": "tools"}}],
            "pages": pages})));
    }
    out
}

#[cfg(test)]
fn empty_like(input: &Input) -> Input {
    Input {
        running: input.running,
        enrolled: input.enrolled,
        locals: Vec::new(),
        remotes: Vec::new(),
        targets: input.targets.clone(),
        projects: Vec::new(),
        skills: Vec::new(),
        store: Store::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The apps' mocks draw these (web/mock/fixtures/tools); refresh them
    /// with VENDETTA_UPDATE_FIXTURES=1.
    #[test]
    fn the_sample_pages_pass_the_workers_checks_and_match_the_fixtures() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/mock/fixtures/tools");
        for (connection, (name, sample)) in (7_501..).zip(samples()) {
            let plugin = format!("tools-page-test-{connection}");
            for (id, page) in sample["pages"].as_object().unwrap() {
                let mut page = page.clone();
                page["page"] = json!(id);
                vendetta_plugins::ui::set_page(connection, &plugin, &page)
                    .unwrap_or_else(|error| panic!("{name} {id}: {error:#}"));
            }
            vendetta_plugins::ui::set_contributions(
                connection,
                &plugin,
                &sample["contributions"],
                &json!([PREFIX]),
                &Value::Null,
            )
            .expect("the contributions pass");
            vendetta_plugins::ui::forget(connection);
            let path = folder.join(format!("{name}.json"));
            let text = serde_json::to_string_pretty(&sample).unwrap() + "\n";
            if std::env::var_os("VENDETTA_UPDATE_FIXTURES").is_some() {
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(&path, &text).unwrap();
            } else {
                assert_eq!(
                    std::fs::read_to_string(&path).unwrap_or_default(),
                    text,
                    "{} is stale: VENDETTA_UPDATE_FIXTURES=1",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn a_picker_shows_picks_whole_servers_and_offline_workers() {
        let ready = &samples()[0].1;
        let ana = &ready["pages"]["tools-ana"]["nodes"];
        assert_eq!(ana["head"]["subtitle"], "7 of 15 tools");
        assert_eq!(ana["all:github"]["value"], true);
        assert_eq!(ana["tool:github/search_code"]["locked"], true);
        assert_eq!(ana["tool:homelab/plane_cycle"]["value"], true);
        assert_eq!(ana["tool:homelab/posthog_query"]["value"], false);
        assert_eq!(ana["tool:bambu@arch/get_printer_status"]["value"], true);
        assert_eq!(
            ana["server:search@coordinator"]["title"],
            "search · offline"
        );
        assert_eq!(ana["skill:notes"]["value"], true);
        assert_eq!(ana["skill:deploy"]["locked"], true);
        let gateway = &ready["pages"][PAGE]["nodes"];
        assert_eq!(gateway["server:homelab"]["actions"][0]["label"], "Remove");
        assert!(gateway["server:github"]["actions"].is_null());
        assert_eq!(gateway["server:notion"]["status"], "Needs sign-in");
        assert_eq!(gateway["server:vault"]["status"], "Waiting for its token");
        assert_eq!(gateway["remote:coordinator"]["status"], "Offline");
        assert_eq!(gateway["who:tools-ana"]["text"], "7 tools · 1 skill");
    }

    #[test]
    fn a_server_added_here_goes_into_the_config_and_out_again_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let before = "# mine\n[plugins.tools]\n\n[coordinator]\nurl = \"https://c.example\"\n";
        std::fs::write(&path, before).unwrap();
        add_server(
            &path,
            "homelab",
            "https://gateway.example/mcp",
            "pass://Homelab/Gateway",
        )
        .unwrap();
        let added = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            added,
            format!(
                "{before}\n[plugins.tools.upstreams.homelab]\nurl = \"https://gateway.example/mcp\"\ntoken = {{ secret = \"pass://Homelab/Gateway\" }}\n"
            )
        );
        assert!(add_server(&path, "homelab", "https://x.example", "").is_err());
        for (name, url, token) in [
            ("Bad Name", "https://x.example", ""),
            ("x", "http://remote.example", ""),
            ("x", "https://x.example", "not a reference"),
        ] {
            assert!(
                add_server(&path, name, url, token).is_err(),
                "{name} {url} {token}"
            );
        }
        remove_server(&path, "homelab").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert!(remove_server(&path, "homelab").is_err());
    }
}
