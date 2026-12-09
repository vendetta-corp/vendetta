//! What People changes, as the apps' People and Sharing do, through the
//! worker's control methods: on the selected row, Actions (`a`) lists what
//! it takes: add a person, connect a device, update, their own Master,
//! rename, remove (its plan first, then their name typed), share a project
//! or stop sharing it, leave a project shared with you, and Sharing: the
//! row's Claude, Codex, Antigravity, Git, and Voice switches, Claude's login, and its skills,
//! MCP servers (or the MCP gateway's tools page), and passwords. Add follows
//! its job to the Connect card, which has a QR code and copies through OSC 52;
//! a broken address has its fix's steps to open or copy. Each call runs off
//! the UI thread; the overview's reader shows what it changed.
use super::Row;
use crate::dialog::{self, BLUE, FG, MUTED};
use crate::keys::{Action, Keys};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    prelude::*,
    widgets::{Paragraph, Wrap},
};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::mpsc;
use vendetta_app_wire::{
    Connect, JobState, OverviewPerson, PeopleOverview, SearchItem, SharingItem, SharingKind,
    SourceItem, SourceState,
};

/// A menu entry's effect.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Act {
    Add,
    Connect(String),
    Update(String),
    /// Their own Master on or off.
    Master(String, bool),
    Rename(String),
    Remove(String),
    /// Share one of your projects with this person.
    ShareWith(String),
    /// Share this project of yours with someone.
    ShareProject(String),
    /// Stop sharing: the share, the project, and who with.
    Unshare(String, String, String),
    /// Leave a project shared with you: the share, the project, its owner.
    Leave(String, String, String),
    /// The row's Sharing: its target and title.
    Sharing(String, String),
    /// A broken address's fix: its steps to open or copy.
    Fix(String),
    /// A plugin's page: the Secrets page.
    Page(String, String),
}

/// A fix step's effect.
#[derive(Clone, Debug, PartialEq)]
enum FixDo {
    Open(String),
    /// What to copy, and what it is.
    Copy(String, String),
}

/// A Sharing menu entry's effect.
#[derive(Clone, Debug, PartialEq)]
enum Switch {
    /// Turn `what` on, or off by the item's own `what`.
    Set(String, bool),
    /// An inherited item: set elsewhere, not here.
    Locked(String),
    Login,
    Sources(&'static str),
    /// Passwords' single items, by a search.
    Search,
    /// The MCP gateway's tools page for this target.
    Tools(String),
}

/// A picked person or project to share.
#[derive(Clone, Debug, PartialEq)]
enum Share {
    /// Share `project` with `person`.
    Go { project: String, person: String },
    /// A project not in a sandbox: move it into one first, from its folder.
    Sandbox { project: String, folder: String },
    /// The move, on this host (none) or a configured host.
    Create {
        project: String,
        folder: String,
        host: Option<String>,
    },
}

/// What a typed line is for.
#[derive(Clone, Debug, PartialEq)]
enum Typing {
    Add,
    Rename {
        name: String,
        before: String,
    },
    /// Their name typed confirms the plan.
    Remove {
        name: String,
        display: String,
        plan: String,
    },
    Search {
        to: String,
    },
}

struct Prompt {
    title: String,
    /// What it does, above the field.
    text: String,
    typed: String,
    typing: Typing,
}

/// A worker's refusal without its leading reason code (`sharing_unknown: `).
fn sentence(message: &str) -> &str {
    match message.split_once(": ") {
        Some((code, rest))
            if !code.is_empty() && code.chars().all(|c| c.is_ascii_lowercase() || c == '_') =>
        {
            rest
        }
        _ => message,
    }
}

/// What a call's reply does.
#[derive(Clone, Debug, PartialEq)]
enum After {
    /// A toast once done.
    Done(String),
    /// The Connect card, titled with the person's name.
    Connect(String),
    RemovePlan {
        name: String,
        display: String,
    },
    Sources {
        to: String,
        kind: &'static str,
    },
    /// A sources list's switch: read the list again, or for searched items
    /// flip the one switched.
    Reread {
        to: String,
        kind: &'static str,
        what: String,
    },
    /// A Sharing switch: refused, it flips back.
    Switched {
        what: String,
    },
    /// A sandbox move refused as no git repository offers to make one.
    Sandbox {
        project: String,
        folder: String,
        host: Option<String>,
    },
    /// The hosts a sandbox can run on, for a move.
    Hosts {
        project: String,
        folder: String,
    },
    /// An add started: follow its job.
    Added {
        name: String,
        display: String,
    },
    /// Single passwords found for `query`, as it is typed.
    Found {
        query: String,
    },
}

/// The open sources picker.
struct Sources {
    to: String,
    kind: &'static str,
    items: Vec<SourceItem>,
    selected: usize,
}

/// A question before an action: its words, the call, and its reply.
struct Confirm {
    title: String,
    text: String,
    method: &'static str,
    params: Value,
    after: After,
}

#[derive(Default)]
pub(super) struct Acting {
    socket: Option<PathBuf>,
    menu: Option<dialog::Menu<Act>>,
    /// The Sharing menu, and its target.
    sharing: Option<(String, dialog::Menu<Switch>)>,
    login: Option<(String, dialog::Menu<&'static str>)>,
    share: Option<dialog::Menu<Share>>,
    prompt: Option<Prompt>,
    confirm: Option<Confirm>,
    sources: Option<Sources>,
    connect: Option<(String, Connect)>,
    fix: Option<dialog::Menu<FixDo>>,
    /// An add's job, its person, and their name, until it ends.
    following: Option<(String, String, String)>,
    /// Single passwords found for the search typed, and the selected one.
    found: Vec<SourceItem>,
    found_at: usize,
    /// A plugin page to open in place of People.
    pub page: Option<(String, String)>,
    /// The MCP gateway is there: MCP servers are picked on its tools page.
    pub tools: bool,
    /// The Secrets page's plugin and page, when a plugin offers it.
    pub secrets: Option<(String, String)>,
    /// The last outcome, and whether it failed.
    pub notice: Option<(String, bool)>,
    replies: Option<mpsc::Receiver<(After, Result<Value, String>)>>,
    sender: Option<mpsc::Sender<(After, Result<Value, String>)>>,
    /// Calls being answered.
    out: usize,
    /// Calls made with no worker, for tests.
    #[cfg(test)]
    pub sent: Vec<(String, Value)>,
    /// What was copied, for tests.
    #[cfg(test)]
    pub copied: Vec<String>,
}

/// The MCP gateway's tools page for a Sharing target: Everyone, a person, or
/// one of my projects; a person's project has none.
fn tools_page(to: &str) -> Option<String> {
    if to == "everyone" {
        return Some("tools-_everyone".into());
    }
    if let Some(person) = to.strip_prefix("person:") {
        return Some(format!("tools-{person}"));
    }
    to.strip_prefix("project:")
        .filter(|project| !project.contains('/'))
        .map(|project| format!("tools-_project-{project}"))
}

/// A QR code of `text` as terminal block art, two modules a row.
fn qr_lines(text: &str) -> Vec<String> {
    qrcode::QrCode::new(text.as_bytes())
        .map(|code| {
            code.render::<qrcode::render::unicode::Dense1x2>()
                .dark_color(qrcode::render::unicode::Dense1x2::Light)
                .light_color(qrcode::render::unicode::Dense1x2::Dark)
                .quiet_zone(true)
                .build()
                .lines()
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// A login name from a typed name, as the apps make one.
pub(crate) fn person_name(typed: &str) -> String {
    let mut out = String::new();
    for c in typed.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à'..='å' => 'a',
            'è'..='ë' => 'e',
            'ì'..='ï' => 'i',
            'ò'..='ö' => 'o',
            'ù'..='ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            c => c,
        };
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_start_matches(|c: char| !c.is_ascii_lowercase());
    let out: String = out.chars().take(32).collect();
    out.trim_end_matches('-').to_owned()
}

/// A display name's problem, as the worker checks it.
fn name_problem(name: &str) -> Option<&'static str> {
    let name = name.trim();
    let count = name.chars().count();
    if count == 0 || count > 40 || name.chars().any(|c| c == '"' || c.is_control()) {
        Some("A name is 1 to 40 characters with no quote.")
    } else {
        None
    }
}

/// A row's Sharing target and title, where it has one this worker sets.
fn target(overview: &PeopleOverview, row: &Row) -> Option<(String, String)> {
    match row {
        Row::Everyone => Some(("everyone".into(), "Everyone".into())),
        Row::Host => Some(("host".into(), "Your agents here".into())),
        Row::Person(index) => {
            let person = overview.people.get(*index)?;
            Some((
                format!("person:{}", person.name),
                person.display_name.clone(),
            ))
        }
        Row::Mine(project) => Some((format!("project:{project}"), project.clone())),
        Row::PersonProject(index, project) => {
            let person = overview.people.get(*index)?;
            Some((
                format!("project:{}/{project}", person.name),
                format!("{project} · {}", person.display_name),
            ))
        }
        _ => None,
    }
}

/// The Sharing list a target shows.
fn items<'a>(overview: &'a PeopleOverview, row: &Row) -> &'a [SharingItem] {
    let empty: &[SharingItem] = &[];
    match row {
        Row::Everyone => overview.everyone.as_ref().map_or(empty, |e| &e.sharing),
        Row::Host => overview.host.as_ref().map_or(empty, |h| &h.sharing),
        Row::Person(index) => overview
            .people
            .get(*index)
            .and_then(|p| p.sharing.as_deref())
            .unwrap_or(empty),
        Row::Mine(project) => overview.projects.get(project).map_or(empty, Vec::as_slice),
        Row::PersonProject(index, project) => overview
            .people
            .get(*index)
            .and_then(|p| p.project_sharing.as_ref())
            .and_then(|lists| lists.get(project))
            .map_or(empty, Vec::as_slice),
        _ => empty,
    }
}

fn source_title(source: vendetta_app_wire::LoginSource) -> &'static str {
    match source {
        vendetta_app_wire::LoginSource::Own => "This worker",
        vendetta_app_wire::LoginSource::Coordinator => "Coordinator",
    }
}

/// Where Claude's login comes from, as the menu names it: the source named
/// here, else the worker's default.
fn login_title(login: &vendetta_app_wire::SharingLogin) -> String {
    match login.here {
        Some(source) => source_title(source).to_owned(),
        None => format!("Default ({})", source_title(login.default)),
    }
}

impl Acting {
    pub(super) fn new(socket: Option<PathBuf>) -> Self {
        let (sender, replies) = mpsc::channel();
        Self {
            socket,
            sender: Some(sender),
            replies: Some(replies),
            ..Self::default()
        }
    }

    /// Whether a dialog takes the keys.
    pub(super) fn open(&self) -> bool {
        self.menu.is_some()
            || self.sharing.is_some()
            || self.login.is_some()
            || self.share.is_some()
            || self.prompt.is_some()
            || self.confirm.is_some()
            || self.sources.is_some()
            || self.connect.is_some()
            || self.fix.is_some()
    }

    /// Puts `text` on the terminal's clipboard and says so.
    fn copy(&mut self, text: &str, what: &str) {
        #[cfg(not(test))]
        crate::clipboard::copy(text);
        #[cfg(test)]
        self.copied.push(text.to_owned());
        self.notice = Some((format!("{what} copied"), false));
    }

    /// An add's job, as the overview lists it: its step while it runs, the
    /// Connect card once done.
    pub(super) fn follow(&mut self, overview: &PeopleOverview) {
        let Some((id, name, display)) = self.following.clone() else {
            return;
        };
        let Some(job) = overview.jobs.iter().find(|job| job.id == id) else {
            return;
        };
        match job.state {
            JobState::Running => {
                let step = job.clone().labelled().step_label;
                self.notice = Some((format!("Setting up {display}: {step}"), false));
            }
            JobState::Failed => {
                self.following = None;
                let why = job
                    .error
                    .as_deref()
                    .and_then(|e| e.lines().next())
                    .unwrap_or("");
                self.notice = Some((
                    format!("Setting up {display} failed. {why}")
                        .trim_end()
                        .to_owned(),
                    true,
                ));
            }
            JobState::Done => {
                self.following = None;
                self.notice = Some((format!("{display} is ready"), false));
                self.call(
                    "people_connect",
                    json!({"name": name}),
                    After::Connect(display),
                );
            }
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.out > 0
    }

    /// Calls a control method off the UI thread.
    fn call(&mut self, method: &str, params: Value, after: After) {
        self.out += 1;
        let Some(socket) = self.socket.clone() else {
            #[cfg(test)]
            self.sent.push((method.to_owned(), params));
            #[cfg(test)]
            {
                let _ = after;
            }
            return;
        };
        let Some(sender) = self.sender.clone() else {
            return;
        };
        let method = method.to_owned();
        std::thread::spawn(move || {
            let reply = crate::server::dedicated(&socket)
                .and_then(|server| server.call(&method, params))
                .map_err(|e| format!("{e:#}"));
            let _ = sender.send((after, reply));
        });
    }

    /// Takes the replies in; whether one came.
    pub(super) fn poll(&mut self) -> bool {
        let replies: Vec<_> = self
            .replies
            .as_ref()
            .map(|r| r.try_iter().collect())
            .unwrap_or_default();
        let any = !replies.is_empty();
        for (after, reply) in replies {
            self.answer(after, reply);
        }
        any
    }

    /// A reply to a call.
    fn answer(&mut self, after: After, reply: Result<Value, String>) {
        self.out = self.out.saturating_sub(1);
        let value = match reply {
            Ok(value) => value,
            Err(message) => {
                // A move refused as no git repository offers to make one.
                if let After::Sandbox {
                    project,
                    folder,
                    host,
                } = &after
                    && message.contains("not_git")
                {
                    let mut params = json!({"from": {"existing": folder}, "make_git": true});
                    if let Some(host) = host {
                        params["host"] = json!(host);
                    }
                    self.confirm = Some(Confirm {
                        title: format!("Make {project} a git repository?"),
                        text: "A sandbox runs a git repository. Vendetta makes this folder one, with its files as the first commit, then moves it.".into(),
                        method: "sandbox_project_create",
                        params,
                        after: After::Done(format!("{project} moves into its sandbox")),
                    });
                    return;
                }
                if let After::Switched { what } = &after
                    && let Some((_, menu)) = &mut self.sharing
                    && let Some(item) = menu
                        .items
                        .iter_mut()
                        .find(|i| matches!(&i.value, Switch::Set(w, _) if w == what))
                {
                    item.checked = !item.checked;
                    if let Switch::Set(_, on) = &mut item.value {
                        *on = !*on;
                    }
                }
                // A search typed on goes on; a stale one's refusal says nothing.
                if let After::Found { query } = &after
                    && !self.searching(query)
                {
                    return;
                }
                // Hosts unread, the move goes on this host.
                if let After::Hosts { project, folder } = after {
                    self.create(project, folder, None);
                    return;
                }
                self.notice = Some((sentence(&message).to_owned(), true));
                return;
            }
        };
        match after {
            After::Switched { .. } => {}
            After::Added { name, display } => {
                let id = value["job"]["id"].as_str().unwrap_or_default().to_owned();
                self.notice = Some((format!("Setting up {display}"), false));
                if !id.is_empty() {
                    self.following = Some((id, name, display));
                }
            }
            After::Found { query } => {
                if self.searching(&query) {
                    let found: Vec<SearchItem> =
                        serde_json::from_value(value["items"].clone()).unwrap_or_default();
                    self.found = found
                        .into_iter()
                        .map(|item| SourceItem {
                            what: item.what,
                            title: item.title,
                            detail: item.detail,
                            state: SourceState::Ok,
                            reason: None,
                            on: item.on,
                            sources: Vec::new(),
                        })
                        .collect();
                    self.found_at = self.found_at.min(self.found.len().saturating_sub(1));
                }
            }
            After::Hosts { project, folder } => {
                let hosts: Vec<String> = value["hosts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|host| host["name"].as_str().map(str::to_owned))
                    .collect();
                if hosts.is_empty() {
                    self.create(project, folder, None);
                } else {
                    let mut items = vec![dialog::Item::new(
                        '1',
                        "This host",
                        Share::Create {
                            project: project.clone(),
                            folder: folder.clone(),
                            host: None,
                        },
                    )];
                    for (n, host) in hosts.into_iter().enumerate().take(8) {
                        items.push(dialog::Item::new(
                            char::from(b'2' + n as u8),
                            host.clone(),
                            Share::Create {
                                project: project.clone(),
                                folder: folder.clone(),
                                host: Some(host),
                            },
                        ));
                    }
                    self.share = Some(dialog::Menu::new(format!("Where {project} runs"), items));
                }
            }
            After::Done(text) => {
                if !text.is_empty() {
                    self.notice = Some((text, false));
                }
            }
            After::Reread {
                kind: "item", what, ..
            } => {
                if let Some(item) = self
                    .sources
                    .as_mut()
                    .and_then(|s| s.items.iter_mut().find(|i| i.what == what))
                {
                    item.on = !item.on;
                }
                if let Some(item) = self.found.iter_mut().find(|i| i.what == what) {
                    item.on = !item.on;
                }
            }
            After::Reread { .. } => self.reread(),
            After::Sandbox { project, .. } => {
                self.notice = Some((format!("{project} moves into its sandbox"), false))
            }
            After::Connect(name) => match serde_json::from_value::<Connect>(value) {
                Ok(connect) => self.connect = Some((name, connect)),
                Err(_) => {
                    self.notice = Some((
                        "Vendetta sent a code this chooser cannot read.".into(),
                        true,
                    ))
                }
            },
            After::RemovePlan { name, display } => {
                let plan = value["plan"].as_str().unwrap_or_default().to_owned();
                if plan.is_empty() {
                    self.notice = Some((
                        "Vendetta sent a plan this chooser cannot read. Nothing was removed."
                            .into(),
                        true,
                    ));
                    return;
                }
                let lines: Vec<&str> = value["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                self.prompt = Some(Prompt {
                    title: format!("Remove {display}?"),
                    text: format!("{}\n\nType {display} to remove them.", lines.join("\n")),
                    typed: String::new(),
                    typing: Typing::Remove {
                        name,
                        display,
                        plan,
                    },
                });
            }
            After::Sources { to, kind } => {
                let items: Vec<SourceItem> =
                    serde_json::from_value(value["items"].clone()).unwrap_or_default();
                let selected = self
                    .sources
                    .as_ref()
                    .filter(|s| s.to == to && s.kind == kind)
                    .map_or(0, |s| crate::select::within(s.selected, items.len()));
                self.sources = Some(Sources {
                    to,
                    kind,
                    items,
                    selected,
                });
            }
        }
    }

    /// Actions on `row`, for `a`.
    pub(super) fn open_menu(&mut self, overview: &PeopleOverview, row: &Row) {
        let admin = overview.me.admin && overview.admin.is_none();
        let mut items = Vec::new();
        let person = |index: &usize| overview.people.get(*index);
        match row {
            Row::Person(index) if admin => {
                if let Some(p) = person(index) {
                    let name = p.name.clone();
                    items.push(dialog::Item::new(
                        'c',
                        "Connect a device",
                        Act::Connect(name.clone()),
                    ));
                    if p.outdated == Some(true) {
                        items.push(dialog::Item::new('u', "Update", Act::Update(name.clone())));
                    }
                    if let Some(on) = p.master {
                        items.push(
                            dialog::Item::new(
                                'm',
                                "Their own Master",
                                Act::Master(name.clone(), !on),
                            )
                            .checked(on),
                        );
                    }
                    if p.fix.is_some() {
                        items.push(dialog::Item::new(
                            'f',
                            "Fix their address…",
                            Act::Fix(name.clone()),
                        ));
                    }
                    items.push(dialog::Item::new('r', "Rename…", Act::Rename(name.clone())));
                    items.push(dialog::Item::new(
                        's',
                        format!("Share a project with {}…", p.display_name),
                        Act::ShareWith(name.clone()),
                    ));
                    items.push(dialog::Item::new(
                        'e',
                        "Sharing…",
                        Act::Sharing(format!("person:{name}"), p.display_name.clone()),
                    ));
                    items.push(
                        dialog::Item::new(
                            'x',
                            format!("Remove {}…", p.display_name),
                            Act::Remove(name),
                        )
                        .danger(),
                    );
                }
            }
            Row::Mine(project) if admin => {
                items.push(dialog::Item::new(
                    's',
                    "Share with someone…",
                    Act::ShareProject(project.clone()),
                ));
                let shared = overview
                    .me
                    .projects
                    .iter()
                    .find(|p| &p.name == project)
                    .map(|p| p.shared_with.clone())
                    .unwrap_or_default();
                for (n, with) in shared.iter().enumerate().take(9) {
                    items.push(
                        dialog::Item::new(
                            char::from(b'1' + n as u8),
                            format!("Stop sharing with {}…", with.display_name),
                            Act::Unshare(
                                with.share.clone(),
                                project.clone(),
                                with.display_name.clone(),
                            ),
                        )
                        .danger(),
                    );
                }
            }
            Row::PersonProject(index, project) => {
                if let Some(p) = person(index)
                    && let Some(shared) = p
                        .projects
                        .iter()
                        .find(|pp| &pp.name == project && pp.shared_with_me == Some(true))
                    && let Some(share) = &shared.share
                {
                    items.push(
                        dialog::Item::new(
                            'v',
                            format!("Leave {project}…"),
                            Act::Leave(share.clone(), project.clone(), p.display_name.clone()),
                        )
                        .danger(),
                    );
                }
            }
            _ => {}
        }
        if admin
            && !matches!(row, Row::Person(_))
            && let Some((to, title)) = target(overview, row)
        {
            items.push(dialog::Item::new('e', "Sharing…", Act::Sharing(to, title)));
        }
        if admin {
            items.push(dialog::Item::new('n', "Add person…", Act::Add));
            if let Some((plugin, page)) = &self.secrets {
                items.push(dialog::Item::new(
                    't',
                    "Secrets…",
                    Act::Page(plugin.clone(), page.clone()),
                ));
            }
        }
        if items.is_empty() {
            self.notice = Some((
                "Nothing to change here: the admin's worker shares it.".into(),
                true,
            ));
            return;
        }
        self.menu = Some(dialog::Menu::new("Actions", items));
    }

    fn act(&mut self, act: Act, overview: &PeopleOverview, row: &Row) {
        let display = |name: &str| {
            overview
                .people
                .iter()
                .find(|p| p.name == name)
                .map_or(name.to_owned(), |p| p.display_name.clone())
        };
        match act {
            Act::Add => {
                self.prompt = Some(Prompt {
                    title: "Add person".into(),
                    text: "Their name, as you call them. They get a worker of their own; you share what they use.".into(),
                    typed: String::new(),
                    typing: Typing::Add,
                })
            }
            Act::Connect(name) => {
                let title = display(&name);
                self.call("people_connect", json!({"name": name}), After::Connect(title))
            }
            Act::Update(name) => self.call(
                "people_update",
                json!({"name": name}),
                After::Done(format!("Updating {}", display(&name))),
            ),
            Act::Master(name, on) => {
                let done = After::Done(format!(
                    "{} {} their own Master",
                    display(&name),
                    if on { "gets" } else { "no longer has" }
                ));
                let params = json!({"name": name, "on": on});
                if on {
                    self.call("people_master", params, done);
                } else {
                    let person: Option<&OverviewPerson> =
                        overview.people.iter().find(|p| p.name == name);
                    self.confirm = Some(Confirm {
                        title: format!("Turn off {}'s own Master?", display(&name)),
                        text: person
                            .and_then(|p| p.master_off_confirm.clone())
                            .unwrap_or_default(),
                        method: "people_master",
                        params,
                        after: done,
                    });
                }
            }
            Act::Rename(name) => {
                let before = display(&name);
                self.prompt = Some(Prompt {
                    title: format!("Rename {before}"),
                    text: "The name People and their chats show.".into(),
                    typed: before.clone(),
                    typing: Typing::Rename { name, before },
                });
            }
            Act::Remove(name) => self.call(
                "people_remove_plan",
                json!({"name": name}),
                After::RemovePlan {
                    display: display(&name),
                    name,
                },
            ),
            Act::ShareWith(person) => {
                let mut items = Vec::new();
                for project in &overview.me.projects {
                    if project.shared_with.iter().any(|w| w.person == person) {
                        continue;
                    }
                    let (label, share) = if project.sandbox {
                        (
                            project.name.clone(),
                            Share::Go {
                                project: project.name.clone(),
                                person: person.clone(),
                            },
                        )
                    } else if let Some(folder) = &project.folder {
                        (
                            format!("{} (moves into a sandbox first)", project.name),
                            Share::Sandbox {
                                project: project.name.clone(),
                                folder: folder.clone(),
                            },
                        )
                    } else {
                        continue;
                    };
                    let key = char::from(b'1' + (items.len() % 9) as u8);
                    items.push(dialog::Item::new(key, label, share));
                }
                if items.is_empty() {
                    self.notice = Some((format!("Every project is shared with {}.", display(&person)), true));
                } else {
                    self.share = Some(dialog::Menu::new(
                        format!("Share with {}", display(&person)),
                        items,
                    ));
                }
            }
            Act::ShareProject(project) => {
                let shared: Vec<String> = overview
                    .me
                    .projects
                    .iter()
                    .find(|p| p.name == project)
                    .map(|p| p.shared_with.iter().map(|w| w.person.clone()).collect())
                    .unwrap_or_default();
                let items: Vec<_> = overview
                    .people
                    .iter()
                    .filter(|p| !shared.contains(&p.name))
                    .enumerate()
                    .map(|(n, p)| {
                        dialog::Item::new(
                            char::from(b'1' + (n % 9) as u8),
                            p.display_name.clone(),
                            Share::Go {
                                project: project.clone(),
                                person: p.name.clone(),
                            },
                        )
                    })
                    .collect();
                if items.is_empty() {
                    self.notice = Some((format!("{project} is shared with everyone here."), true));
                } else {
                    self.share = Some(dialog::Menu::new(format!("Share {project} with"), items));
                }
            }
            Act::Unshare(share, project, with) => {
                self.confirm = Some(Confirm {
                    title: format!("Stop sharing {project} with {with}?"),
                    text: "Its chats go from their devices at once. A turn they started runs on.".into(),
                    method: "unshare",
                    params: json!({"id": share}),
                    after: After::Done(format!("{project} is no longer shared with {with}")),
                })
            }
            Act::Leave(share, project, owner) => {
                self.confirm = Some(Confirm {
                    title: format!("Leave {project}?"),
                    text: format!("Its chats go from your devices. {owner} can share it again."),
                    method: "leave_share",
                    params: json!({"id": share}),
                    after: After::Done(format!("Left {owner}'s {project}")),
                })
            }
            Act::Sharing(to, title) => self.open_sharing(overview, row, to, title),
            Act::Fix(name) => {
                let Some(fix) = overview
                    .people
                    .iter()
                    .find(|p| p.name == name)
                    .and_then(|p| p.fix.as_ref())
                else {
                    return;
                };
                let mut items = Vec::new();
                for step in &fix.steps {
                    let key = |items: &Vec<_>| char::from(b'1' + (items.len() % 9) as u8);
                    if let Some(url) = &step.url {
                        let item = dialog::Item::new(
                            key(&items),
                            format!("Open: {}", step.label),
                            FixDo::Open(url.clone()),
                        );
                        items.push(item);
                    }
                    if let Some(copy) = &step.copy {
                        let item = dialog::Item::new(
                            key(&items),
                            format!("Copy: {}", step.label),
                            FixDo::Copy(copy.clone(), step.label.clone()),
                        );
                        items.push(item);
                    }
                }
                if items.is_empty() {
                    self.notice = Some((fix.title.clone(), true));
                } else {
                    self.fix = Some(dialog::Menu::new(fix.title.clone(), items));
                }
            }
            Act::Page(plugin, page) => self.page = Some((plugin, page)),
        }
    }

    /// Whether `query` is what the open search has typed.
    fn searching(&self, query: &str) -> bool {
        self.prompt
            .as_ref()
            .is_some_and(|p| matches!(p.typing, Typing::Search { .. }) && p.typed.trim() == query)
    }

    /// Searches single passwords for what the search has typed, as it is typed.
    fn search(&mut self) {
        let Some(Prompt {
            typed,
            typing: Typing::Search { to },
            ..
        }) = &self.prompt
        else {
            return;
        };
        let query = typed.trim().to_owned();
        self.found_at = 0;
        if query.is_empty() {
            self.found.clear();
            return;
        }
        let to = to.clone();
        self.call(
            "sharing_search",
            json!({"query": query, "to": to}),
            After::Found { query },
        );
    }

    /// Moves a project's folder into a sandbox on `host` (none: this host).
    fn create(&mut self, project: String, folder: String, host: Option<String>) {
        let mut params = json!({"from": {"existing": folder}});
        if let Some(host) = &host {
            params["host"] = json!(host);
        }
        self.call(
            "sandbox_project_create",
            params,
            After::Sandbox {
                project,
                folder,
                host,
            },
        );
    }

    fn open_sharing(&mut self, overview: &PeopleOverview, row: &Row, to: String, title: String) {
        let list = items(overview, row);
        let available = overview.available.as_ref();
        let mut menu = Vec::new();
        let basics = [
            (
                SharingKind::Claude,
                "claude",
                "Claude",
                'c',
                available.is_none_or(|a| a.claude),
            ),
            // Your own agents here always have your Codex and Google logins.
            (
                SharingKind::Codex,
                "codex",
                "Codex login",
                'x',
                to != "host" && available.is_none_or(|a| a.claude),
            ),
            (
                SharingKind::Agy,
                "agy",
                "Antigravity login",
                'a',
                to != "host" && available.is_none_or(|a| a.claude),
            ),
            (
                SharingKind::Git,
                "git",
                "Git",
                'g',
                available.is_none_or(|a| a.git),
            ),
            (
                SharingKind::Voice,
                "voice",
                "Voice",
                'v',
                available.is_none_or(|a| a.voice),
            ),
        ];
        for (kind, what, label, key, offered) in basics {
            let item = list.iter().find(|i| i.kind == kind);
            if !offered && item.is_none() {
                continue;
            }
            let entry = match item {
                Some(item) if item.always => continue,
                Some(item) if !item.here => {
                    let from = super::from(item, None).unwrap_or_default();
                    dialog::Item::new(key, format!("{label} · {from}"), Switch::Locked(from))
                        .checked(true)
                }
                Some(item) => dialog::Item::new(key, label, Switch::Set(item.what.clone(), false))
                    .checked(true),
                None => dialog::Item::new(key, label, Switch::Set(what.into(), true)),
            };
            menu.push(entry);
        }
        if let Some(login) = list
            .iter()
            .filter(|i| i.kind == SharingKind::Claude && (i.here || i.always))
            .find_map(|i| i.login.as_ref())
            .filter(|login| login.choose)
        {
            menu.push(dialog::Item::new(
                'o',
                format!("Claude login: {}…", login_title(login)),
                Switch::Login,
            ));
        }
        if available.is_none_or(|a| a.skills) {
            menu.push(dialog::Item::new('s', "Skills…", Switch::Sources("skill")));
            match tools_page(&to).filter(|_| self.tools) {
                Some(page) => menu.push(dialog::Item::new('m', "MCP tools…", Switch::Tools(page))),
                None => menu.push(dialog::Item::new(
                    'm',
                    "MCP servers…",
                    Switch::Sources("mcp"),
                )),
            }
        }
        if available.is_none_or(|a| a.passwords) {
            menu.push(dialog::Item::new(
                'p',
                "Password vaults…",
                Switch::Sources("vault"),
            ));
            menu.push(dialog::Item::new('i', "Single passwords…", Switch::Search));
        }
        self.sharing = Some((to, dialog::Menu::new(format!("Sharing · {title}"), menu)));
    }

    #[cfg(test)]
    fn open_sharing_for_test(&mut self, overview: &PeopleOverview, row: &Row) {
        if let Some((to, title)) = target(overview, row) {
            self.open_sharing(overview, row, to, title);
        }
    }

    fn switch(&mut self, to: String, switch: Switch) {
        match switch {
            Switch::Set(what, on) => self.call(
                "sharing_set",
                json!({"to": to, "what": what, "on": on}),
                After::Switched { what },
            ),
            Switch::Locked(from) => {
                self.notice = Some((format!("{from}: change it there."), true));
                self.sharing = None;
            }
            Switch::Login => {
                self.sharing = None;
                self.login = Some((
                    to,
                    dialog::Menu::new(
                        "Claude login from",
                        vec![
                            dialog::Item::new('o', "This worker", "own"),
                            dialog::Item::new('c', "Coordinator", "coordinator"),
                            dialog::Item::new('d', "Default", "default"),
                        ],
                    ),
                ));
            }
            Switch::Sources(kind) => {
                self.sharing = None;
                self.call(
                    "sharing_sources",
                    json!({"kind": kind, "to": to}),
                    After::Sources { to, kind },
                );
            }
            Switch::Search => {
                self.sharing = None;
                self.found.clear();
                self.found_at = 0;
                self.prompt = Some(Prompt {
                    title: "Single passwords".into(),
                    text: "Find items by title as you type; never a value.".into(),
                    typed: String::new(),
                    typing: Typing::Search { to },
                });
            }
            Switch::Tools(page) => {
                self.sharing = None;
                self.page = Some(("vendetta".into(), page));
            }
        }
    }

    /// A key while a dialog is open.
    pub(super) fn key(
        &mut self,
        key: KeyEvent,
        keys: &Keys,
        overview: Option<&PeopleOverview>,
        row: Option<&Row>,
    ) {
        self.notice = None;
        if let Some((_, connect)) = &self.connect
            && let KeyCode::Char(c @ ('c' | 'i')) = key.code
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            let (text, what) = if c == 'c' {
                (connect.url.clone(), "Address")
            } else {
                (connect.invite.clone(), "Invite")
            };
            self.copy(&text, what);
            return;
        }
        if self.connect.is_some() {
            if matches!(
                keys.action(key),
                Some(Action::Cancel | Action::Confirm | Action::Quit)
            ) || key.code == KeyCode::Esc
            {
                self.connect = None;
            }
            return;
        }
        if self.confirm.is_some() {
            match keys.action(key) {
                Some(Action::Confirm) => {
                    let confirm = self.confirm.take().unwrap();
                    self.call(confirm.method, confirm.params, confirm.after);
                }
                Some(Action::Cancel | Action::Quit | Action::Abort) => self.confirm = None,
                _ if key.code == KeyCode::Esc => self.confirm = None,
                _ => {}
            }
            return;
        }
        if self.prompt.is_some() {
            self.prompt_key(key);
            return;
        }
        if let Some(sources) = &mut self.sources {
            let count = sources.items.len();
            match key.code {
                KeyCode::Esc => self.sources = None,
                KeyCode::Down | KeyCode::Char('j') if count > 0 => {
                    sources.selected = crate::select::down(sources.selected, count)
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    sources.selected = sources.selected.saturating_sub(1)
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if let Some(item) = sources.items.get(sources.selected).cloned() {
                        let (to, kind) = (sources.to.clone(), sources.kind);
                        if item.state != SourceState::Ok {
                            self.notice = Some((
                                item.reason.unwrap_or_else(|| "It can't be shared.".into()),
                                true,
                            ));
                        } else {
                            self.call(
                                "sharing_set",
                                json!({"to": to, "what": item.what, "on": !item.on}),
                                After::Reread {
                                    to,
                                    kind,
                                    what: item.what,
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some(menu) = &mut self.fix {
            match menu.key(key, keys) {
                dialog::Pick::Chosen(FixDo::Open(url)) => {
                    if crate::chat::actions::opens_here()
                        && crate::chat::actions::open(&url).is_ok()
                    {
                        self.notice = Some(("Opened in your browser".into(), false));
                    } else {
                        self.copy(&url, "Its link");
                    }
                }
                dialog::Pick::Chosen(FixDo::Copy(text, label)) => self.copy(&text, &label),
                dialog::Pick::Closed => self.fix = None,
                dialog::Pick::None => {}
            }
            return;
        }
        if let Some(menu) = &mut self.share {
            match menu.key(key, keys) {
                dialog::Pick::Chosen(Share::Go { project, person }) => {
                    self.share = None;
                    let with = overview
                        .and_then(|o| o.people.iter().find(|p| p.name == person))
                        .map_or(person.clone(), |p| p.display_name.clone());
                    self.call(
                        "share",
                        json!({"project": project, "person": person}),
                        After::Done(format!("Shared {project} with {with}")),
                    );
                }
                // Where it runs first, when there are hosts to choose from.
                dialog::Pick::Chosen(Share::Sandbox { project, folder }) => {
                    self.share = None;
                    self.call(
                        "sandbox_projects",
                        json!({}),
                        After::Hosts { project, folder },
                    );
                }
                dialog::Pick::Chosen(Share::Create {
                    project,
                    folder,
                    host,
                }) => {
                    self.share = None;
                    self.create(project, folder, host);
                }
                dialog::Pick::Closed => self.share = None,
                dialog::Pick::None => {}
            }
            return;
        }
        if let Some((to, menu)) = &mut self.login {
            match menu.key(key, keys) {
                dialog::Pick::Chosen(login) => {
                    let to = to.clone();
                    self.login = None;
                    self.call(
                        "sharing_set",
                        json!({"to": to, "what": "claude", "login": login}),
                        After::Done(String::new()),
                    );
                }
                dialog::Pick::Closed => self.login = None,
                dialog::Pick::None => {}
            }
            return;
        }
        if let Some((to, menu)) = &mut self.sharing {
            match menu.key(key, keys) {
                dialog::Pick::Chosen(switch) => {
                    let to = to.clone();
                    // A switch flips at once, as the apps' does; the reader
                    // shows the list as it is after.
                    if let Switch::Set(_, _) = &switch {
                        let at = menu.selected;
                        if let Some(item) = menu.items.iter_mut().find(|i| i.value == switch) {
                            item.checked = !item.checked;
                            // Pressed again, it sends the other way.
                            if let Switch::Set(_, on) = &mut item.value {
                                *on = !*on;
                            }
                        }
                        menu.selected = at;
                    }
                    self.switch(to, switch);
                }
                dialog::Pick::Closed => self.sharing = None,
                dialog::Pick::None => {}
            }
            return;
        }
        if let Some(menu) = &mut self.menu {
            match menu.key(key, keys) {
                dialog::Pick::Chosen(act) => {
                    self.menu = None;
                    if let (Some(overview), Some(row)) = (overview, row) {
                        self.act(act, overview, row);
                    }
                }
                dialog::Pick::Closed => self.menu = None,
                dialog::Pick::None => {}
            }
        }
    }

    fn prompt_key(&mut self, key: KeyEvent) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let search = matches!(prompt.typing, Typing::Search { .. });
        match key.code {
            KeyCode::Esc => {
                self.prompt = None;
                self.found.clear();
                return;
            }
            KeyCode::Backspace => {
                prompt.typed.pop();
                self.search();
                return;
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                prompt.typed.clear();
                self.search();
                return;
            }
            KeyCode::Char(c) if plain => {
                prompt.typed.push(c);
                self.search();
                return;
            }
            KeyCode::Down if search => {
                self.found_at = crate::select::down(self.found_at, self.found.len());
                return;
            }
            KeyCode::Up if search => {
                self.found_at = self.found_at.saturating_sub(1);
                return;
            }
            KeyCode::Enter => {}
            _ => return,
        }
        let typed = prompt.typed.trim().to_owned();
        match prompt.typing.clone() {
            Typing::Add => {
                let name = person_name(&typed);
                if name.is_empty() || name_problem(&typed).is_some() {
                    self.notice =
                        Some(("A name is 1 to 40 characters with a letter.".into(), true));
                    return;
                }
                self.prompt = None;
                self.call(
                    "people_add",
                    json!({"name": name.clone(), "display_name": typed}),
                    After::Added {
                        name,
                        display: typed,
                    },
                );
            }
            Typing::Rename { name, before } => {
                if let Some(problem) = name_problem(&typed) {
                    self.notice = Some((problem.into(), true));
                    return;
                }
                self.prompt = None;
                if typed != before {
                    self.call(
                        "people_rename",
                        json!({"name": name, "display_name": typed}),
                        After::Done(format!("{before} is now {typed}")),
                    );
                }
            }
            Typing::Remove {
                name,
                display,
                plan,
            } => {
                if typed != display && typed != name {
                    self.notice = Some((format!("Type {display} to remove them."), true));
                    return;
                }
                self.prompt = None;
                self.call(
                    "people_remove",
                    json!({"plan": plan}),
                    After::Done(format!("Removing {display}")),
                );
            }
            // Enter switches the selected item found.
            Typing::Search { to } => {
                let Some(item) = self.found.get(self.found_at).cloned() else {
                    return;
                };
                if item.state != SourceState::Ok {
                    self.notice = Some((
                        item.reason.unwrap_or_else(|| "It can't be shared.".into()),
                        true,
                    ));
                    return;
                }
                self.call(
                    "sharing_set",
                    json!({"to": to, "what": item.what, "on": !item.on}),
                    After::Reread {
                        to,
                        kind: "item",
                        what: item.what,
                    },
                );
            }
        }
    }

    /// Reads the open sources list again.
    fn reread(&mut self) {
        if let Some(sources) = &self.sources
            && sources.kind != "item"
        {
            let (to, kind) = (sources.to.clone(), sources.kind);
            self.call(
                "sharing_sources",
                json!({"kind": kind, "to": to}),
                After::Sources { to, kind },
            );
        }
    }

    pub(super) fn draw(&self, frame: &mut Frame, keys: &Keys) {
        if let Some(menu) = &self.menu {
            menu.draw(frame, keys);
        }
        if let Some((_, menu)) = &self.sharing {
            menu.draw(frame, keys);
        }
        if let Some((_, menu)) = &self.login {
            menu.draw(frame, keys);
        }
        if let Some(menu) = &self.share {
            menu.draw(frame, keys);
        }
        if let Some(menu) = &self.fix {
            menu.draw(frame, keys);
        }
        if let Some(sources) = &self.sources {
            let title = match sources.kind {
                "skill" => "Skills",
                "mcp" => "MCP servers",
                "vault" => "Password vaults",
                _ => "Single passwords",
            };
            let mut lines: Vec<Line> = sources
                .items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let mark = if item.on { "● " } else { "○ " };
                    let note = match item.state {
                        SourceState::Ok => String::new(),
                        _ => format!(
                            "  {}",
                            item.reason
                                .clone()
                                .unwrap_or_else(|| "can't be shared".into())
                        ),
                    };
                    let style = if index == sources.selected {
                        Style::default().fg(BLUE).bold()
                    } else if item.state == SourceState::Ok {
                        Style::default().fg(FG)
                    } else {
                        Style::default().fg(MUTED)
                    };
                    Line::styled(format!("{mark}{}{note}", item.title), style)
                })
                .collect();
            if lines.is_empty() {
                lines.push(Line::styled("None to share.", Style::default().fg(MUTED)));
            }
            lines.push(Line::default());
            lines.push(Line::styled(
                "↑↓ move · Enter or Space switch · Esc close",
                Style::default().fg(MUTED),
            ));
            let height = (lines.len() as u16 + 2).min(frame.area().height);
            let inner = dialog::modal(frame, title, 64, height);
            frame.render_widget(Paragraph::new(lines), inner);
        }
        if let Some(prompt) = &self.prompt {
            let mut lines = vec![Line::styled(
                prompt.text.clone(),
                Style::default().fg(MUTED),
            )];
            lines.push(Line::default());
            lines.push(Line::styled(
                format!("{}▏", prompt.typed),
                Style::default().fg(FG),
            ));
            let search = matches!(prompt.typing, Typing::Search { .. });
            if search && !prompt.typed.trim().is_empty() {
                lines.push(Line::default());
                if self.found.is_empty() {
                    lines.push(Line::styled("None found yet.", Style::default().fg(MUTED)));
                }
                for (index, item) in self.found.iter().enumerate().take(12) {
                    let mark = if item.on { "● " } else { "○ " };
                    let style = if index == self.found_at {
                        Style::default().fg(BLUE).bold()
                    } else if item.state == SourceState::Ok {
                        Style::default().fg(FG)
                    } else {
                        Style::default().fg(MUTED)
                    };
                    lines.push(Line::styled(format!("{mark}{}", item.title), style));
                }
            }
            lines.push(Line::default());
            lines.push(Line::styled(
                if search {
                    "↑↓ move · Enter switch · Esc close"
                } else {
                    "Enter go · Esc cancel"
                },
                Style::default().fg(MUTED),
            ));
            let width = dialog::width_for(frame.area().width, 72);
            let height = (Paragraph::new(lines.clone())
                .wrap(Wrap { trim: false })
                .line_count(width.saturating_sub(4)) as u16
                + 2)
            .min(frame.area().height);
            let inner = dialog::modal(frame, &prompt.title, width, height);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        }
        if let Some(confirm) = &self.confirm {
            dialog::confirm(frame, keys, &confirm.title, &confirm.text, 0);
        }
        if let Some((name, connect)) = &self.connect {
            let mut lines = vec![
                dialog::fact("Address", 9, connect.url.clone()),
                dialog::fact(
                    "Code",
                    9,
                    Line::styled(connect.code.clone(), Style::default().fg(BLUE).bold()),
                ),
            ];
            if let Some(fallback) = &connect.fallback_url {
                lines.push(dialog::fact("Or", 9, fallback.clone()));
            }
            lines.push(Line::default());
            lines.push(Line::styled(
                connect.invite.clone(),
                Style::default().fg(FG),
            ));
            // The QR code, when the screen has room for it.
            let qr = qr_lines(&connect.qr);
            let room = frame.area().height.saturating_sub(16) as usize;
            let wide = qr.first().map_or(0, |l| l.chars().count()) + 4;
            if !qr.is_empty() && qr.len() <= room && wide <= frame.area().width as usize {
                lines.push(Line::default());
                let ink = Style::default().fg(Color::White).bg(Color::Black);
                lines.extend(qr.into_iter().map(|line| Line::styled(line, ink)));
            } else if !qr.is_empty() {
                lines.push(Line::default());
                lines.push(Line::styled(
                    "A taller window shows its QR code.",
                    Style::default().fg(MUTED),
                ));
            }
            lines.push(Line::default());
            lines.push(Line::styled(
                "c copy address · i copy invite · Esc close",
                Style::default().fg(MUTED),
            ));
            let width = dialog::width_for(frame.area().width, 80);
            let height = (Paragraph::new(lines.clone())
                .wrap(Wrap { trim: false })
                .line_count(width.saturating_sub(4)) as u16
                + 2)
            .min(frame.area().height);
            let inner = dialog::modal(frame, &format!("Connect {name}'s device"), width, height);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_menu_letter_is_a_key_menus_move_or_close_with() {
        let t = Test::new();
        let keys = Keys::default();
        let mut rows = vec![Row::Everyone, Row::Host, Row::Mine("vendetta".into())];
        rows.extend((0..t.overview.people.len()).map(Row::Person));
        rows.push(Row::PersonProject(0, "pinebox".into()));
        for row in rows {
            let mut acting = Acting::new(None);
            acting.secrets = Some(("vendetta".into(), "secrets".into()));
            acting.open_menu(&t.overview, &row);
            let mut letters: Vec<char> = acting
                .menu
                .iter()
                .flat_map(|m| m.items.iter().map(|i| i.key))
                .collect();
            acting.open_sharing_for_test(&t.overview, &row);
            letters.extend(
                acting
                    .sharing
                    .iter()
                    .flat_map(|(_, m)| m.items.iter().map(|i| i.key)),
            );
            for c in letters {
                assert!(
                    keys.action(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()))
                        .is_none_or(|a| !matches!(
                            a,
                            Action::Down
                                | Action::Up
                                | Action::NextProject
                                | Action::PreviousProject
                                | Action::First
                                | Action::Last
                                | Action::Confirm
                                | Action::Expand
                                | Action::Cancel
                                | Action::Collapse
                                | Action::Quit
                                | Action::Abort
                        )),
                    "{c} on {row:?}"
                );
            }
        }
    }

    fn fixture() -> Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/kit/people_overview.json"
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn overview() -> PeopleOverview {
        serde_json::from_value(fixture()["overview"].clone()).unwrap()
    }

    struct Test {
        acting: Acting,
        overview: PeopleOverview,
        keys: Keys,
    }

    impl Test {
        fn new() -> Self {
            Self {
                acting: Acting::new(None),
                overview: overview(),
                keys: Keys::default(),
            }
        }

        fn row(&self, row: &Row) -> Vec<String> {
            let mut acting = Acting::new(None);
            acting.open_menu(&self.overview, row);
            acting
                .menu
                .map(|m| m.items.into_iter().map(|i| i.label).collect())
                .unwrap_or_default()
        }

        fn open(&mut self, row: &Row) {
            self.acting.open_menu(&self.overview, row);
        }

        fn press(&mut self, code: KeyCode, row: &Row) {
            self.acting.key(
                KeyEvent::new(code, KeyModifiers::empty()),
                &self.keys,
                Some(&self.overview),
                Some(row),
            );
        }

        fn typed(&mut self, text: &str, row: &Row) {
            if let Some(prompt) = &mut self.acting.prompt {
                prompt.typed.clear();
            }
            for c in text.chars() {
                self.press(KeyCode::Char(c), row);
            }
            self.press(KeyCode::Enter, row);
        }

        fn last(&self) -> (String, Value) {
            self.acting.sent.last().cloned().expect("a call")
        }
    }

    fn index(overview: &PeopleOverview, name: &str) -> usize {
        overview.people.iter().position(|p| p.name == name).unwrap()
    }

    #[test]
    fn a_persons_actions_are_the_apps_and_each_calls_the_worker() {
        let mut t = Test::new();
        let ana = Row::Person(index(&t.overview, "ana"));
        let cleo = Row::Person(index(&t.overview, "cleo"));
        let labels = t.row(&ana);
        for label in [
            "Connect a device",
            "Their own Master",
            "Rename…",
            "Share a project with Ana…",
            "Sharing…",
            "Remove Ana…",
            "Add person…",
        ] {
            assert!(labels.iter().any(|l| l == label), "{label} in {labels:?}");
        }
        // Only someone behind gets Update.
        assert!(!labels.iter().any(|l| l == "Update"));
        assert!(t.row(&cleo).iter().any(|l| l == "Update"));

        // Connect a device: the worker's code, shown.
        t.open(&ana);
        t.press(KeyCode::Char('c'), &ana);
        assert_eq!(t.last(), ("people_connect".into(), json!({"name": "ana"})));
        t.acting.answer(
            After::Connect("ana".into()),
            Ok(fixture()["connect"]["ana"].clone()),
        );
        assert_eq!(t.acting.connect.as_ref().unwrap().1.code, "K7Q-2MX");
        t.press(KeyCode::Esc, &ana);
        assert!(!t.acting.open());

        // Their own Master off asks first.
        t.open(&ana);
        t.press(KeyCode::Char('m'), &ana);
        assert!(
            t.acting
                .confirm
                .as_ref()
                .unwrap()
                .title
                .contains("Turn off Ana's own Master")
        );
        let calls = t.acting.sent.len();
        t.press(KeyCode::Enter, &ana);
        assert_eq!(t.acting.sent.len(), calls + 1);
        assert_eq!(
            t.last(),
            ("people_master".into(), json!({"name": "ana", "on": false}))
        );

        // Rename.
        t.open(&ana);
        t.press(KeyCode::Char('r'), &ana);
        t.typed("Ana B", &ana);
        assert_eq!(
            t.last(),
            (
                "people_rename".into(),
                json!({"name": "ana", "display_name": "Ana B"})
            )
        );

        // Remove: the plan, then their name typed.
        t.open(&ana);
        t.press(KeyCode::Char('x'), &ana);
        assert_eq!(
            t.last(),
            ("people_remove_plan".into(), json!({"name": "ana"}))
        );
        t.acting.answer(
            After::RemovePlan {
                name: "ana".into(),
                display: "Ana".into(),
            },
            Ok(json!({"plan": "p-1", "lines": ["Stops Ana's worker", "Deletes her projects"]})),
        );
        assert!(
            t.acting
                .prompt
                .as_ref()
                .unwrap()
                .text
                .contains("Stops Ana's worker")
        );
        let calls = t.acting.sent.len();
        t.typed("Boris", &ana);
        assert_eq!(t.acting.sent.len(), calls, "the wrong name removes nothing");
        t.typed("Ana", &ana);
        assert_eq!(t.last(), ("people_remove".into(), json!({"plan": "p-1"})));
        t.acting
            .answer(After::Done("Removing Ana".into()), Ok(json!({"job": "j1"})));
        assert_eq!(t.acting.notice, Some(("Removing Ana".into(), false)));

        // Add person: a login name from the name typed.
        t.open(&ana);
        t.press(KeyCode::Char('n'), &ana);
        t.typed("Éva Nagy", &ana);
        assert_eq!(
            t.last(),
            (
                "people_add".into(),
                json!({"name": "eva-nagy", "display_name": "Éva Nagy"})
            )
        );
    }

    #[test]
    fn projects_are_shared_unshared_and_left_as_in_the_apps() {
        let mut t = Test::new();
        let ana = index(&t.overview, "ana");
        let person = Row::Person(ana);
        // Share a project with Ana: not one she has already.
        t.open(&person);
        t.press(KeyCode::Char('s'), &person);
        let offered: Vec<String> = t
            .acting
            .share
            .as_ref()
            .unwrap()
            .items
            .iter()
            .map(|i| i.label.clone())
            .collect();
        assert!(
            !offered.iter().any(|l| l.starts_with("vendetta")),
            "{offered:?}"
        );
        t.press(KeyCode::Enter, &person);
        let (method, params) = t.last();
        assert!(
            method == "share" || method == "sandbox_project_create",
            "{method} {params}"
        );
        // Stop sharing vendetta with Ana.
        let mine = Row::Mine("vendetta".into());
        t.open(&mine);
        t.press(KeyCode::Char('1'), &mine);
        assert!(
            t.acting
                .confirm
                .as_ref()
                .unwrap()
                .title
                .contains("Stop sharing vendetta with Ana")
        );
        t.press(KeyCode::Enter, &mine);
        assert_eq!(
            t.last(),
            ("unshare".into(), json!({"id": "s-vendetta-ana"}))
        );
        // Leave Ana's pinebox, shared with me.
        let pinebox = Row::PersonProject(ana, "pinebox".into());
        t.open(&pinebox);
        t.press(KeyCode::Char('v'), &pinebox);
        t.press(KeyCode::Enter, &pinebox);
        assert_eq!(
            t.last(),
            ("leave_share".into(), json!({"id": "r-ana-pinebox"}))
        );
        // Her own groceries, not shared with me, has nothing to leave.
        assert!(
            !t.row(&Row::PersonProject(ana, "groceries".into()))
                .iter()
                .any(|l| l.starts_with("Leave"))
        );
    }

    #[test]
    fn sharing_switches_logins_and_sources_set_what_the_apps_set() {
        let mut t = Test::new();
        let ana = Row::Person(index(&t.overview, "ana"));
        t.open(&ana);
        t.press(KeyCode::Char('e'), &ana);
        let labels: Vec<String> = t
            .acting
            .sharing
            .as_ref()
            .unwrap()
            .1
            .items
            .iter()
            .map(|i| i.label.clone())
            .collect();
        assert!(
            labels.iter().any(|l| l == "Claude login: This worker…"),
            "{labels:?}"
        );
        // Claude is on here: off sends its own `what`.
        t.press(KeyCode::Char('c'), &ana);
        assert_eq!(
            t.last(),
            (
                "sharing_set".into(),
                json!({"to": "person:ana", "what": "claude@own", "on": false})
            )
        );
        // Pressed again, it turns back on.
        t.press(KeyCode::Char('c'), &ana);
        assert_eq!(
            t.last(),
            (
                "sharing_set".into(),
                json!({"to": "person:ana", "what": "claude@own", "on": true})
            )
        );
        // Refused, it flips back and says why without the code: pressed
        // again, it asks for on again.
        t.acting.answer(
            After::Switched {
                what: "claude@own".into(),
            },
            Err("sharing_unknown: Claude is not yours to share now".into()),
        );
        assert_eq!(
            t.acting.notice,
            Some(("Claude is not yours to share now".into(), true))
        );
        t.press(KeyCode::Char('c'), &ana);
        assert_eq!(
            t.last(),
            (
                "sharing_set".into(),
                json!({"to": "person:ana", "what": "claude@own", "on": true})
            )
        );
        // Claude's login from the coordinator.
        t.press(KeyCode::Char('o'), &ana);
        t.press(KeyCode::Char('c'), &ana);
        assert_eq!(
            t.last(),
            (
                "sharing_set".into(),
                json!({"to": "person:ana", "what": "claude", "login": "coordinator"})
            )
        );
        // Codex and Google: grants of their own, off until given (#341).
        for (key, what) in [('x', "codex"), ('a', "agy")] {
            t.open(&ana);
            t.press(KeyCode::Char('e'), &ana);
            t.press(KeyCode::Char(key), &ana);
            assert_eq!(
                t.last(),
                (
                    "sharing_set".into(),
                    json!({"to": "person:ana", "what": what, "on": true})
                )
            );
        }
        // Skills: the list, a switch, and the list again.
        t.open(&ana);
        t.press(KeyCode::Char('e'), &ana);
        t.press(KeyCode::Char('s'), &ana);
        assert_eq!(
            t.last(),
            (
                "sharing_sources".into(),
                json!({"kind": "skill", "to": "person:ana"})
            )
        );
        t.acting.answer(
            After::Sources {
                to: "person:ana".into(),
                kind: "skill",
            },
            Ok(json!({"items": fixture()["sources"]["everyone"]["skill"]})),
        );
        t.press(KeyCode::Enter, &ana);
        assert_eq!(
            t.last(),
            (
                "sharing_set".into(),
                json!({"to": "person:ana", "what": "skill:humanizer", "on": true})
            )
        );
        t.acting.answer(
            After::Reread {
                to: "person:ana".into(),
                kind: "skill",
                what: "skill:humanizer".into(),
            },
            Ok(json!({})),
        );
        assert_eq!(
            t.last(),
            (
                "sharing_sources".into(),
                json!({"kind": "skill", "to": "person:ana"})
            )
        );
        // A refusal says why and shows in the footer.
        t.acting
            .answer(After::Done(String::new()), Err("not admin".into()));
        assert_eq!(t.acting.notice, Some(("not admin".into(), true)));
    }

    #[test]
    fn a_login_name_is_made_as_the_apps_make_one() {
        assert_eq!(person_name("Éva Nagy"), "eva-nagy");
        assert_eq!(person_name("  9 lives"), "lives");
        assert_eq!(person_name("Ana!"), "ana");
    }

    #[test]
    fn an_add_follows_its_job_to_the_connect_card_which_copies_and_has_a_qr_code() {
        let mut t = Test::new();
        let everyone = Row::Everyone;
        t.open(&everyone);
        t.press(KeyCode::Char('n'), &everyone);
        t.typed("Dana", &everyone);
        assert_eq!(t.last().0, "people_add");
        t.acting.answer(
            After::Added {
                name: "dana".into(),
                display: "Dana".into(),
            },
            Ok(json!({"job": {"id": "job-1"}})),
        );
        // While it runs, its step; once done, a new code for the card.
        t.acting.follow(&t.overview);
        let (said, failed) = t.acting.notice.clone().unwrap();
        assert!(said.starts_with("Setting up Dana: ") && !failed, "{said}");
        let mut done = t.overview.clone();
        done.jobs[0].state = JobState::Done;
        t.acting.follow(&done);
        assert_eq!(t.last(), ("people_connect".into(), json!({"name": "dana"})));
        t.acting.follow(&done);
        assert_eq!(
            t.acting
                .sent
                .iter()
                .filter(|(m, _)| m == "people_connect")
                .count(),
            1,
            "followed once"
        );
        t.acting.answer(
            After::Connect("dana".into()),
            Ok(fixture()["connect"]["ana"].clone()),
        );
        // c copies the address, i the invite.
        t.press(KeyCode::Char('c'), &everyone);
        t.press(KeyCode::Char('i'), &everyone);
        let connect = t.acting.connect.clone().unwrap().1;
        assert_eq!(t.acting.copied, vec![connect.url, connect.invite]);
        assert_eq!(t.acting.notice, Some(("Invite copied".into(), false)));
        // The QR code, light modules filled, where it fits; a word where not.
        let screen = |height| {
            crate::test_support::rows(120, height, |frame| t.acting.draw(frame, &t.keys)).concat()
        };
        let tall = screen(60);
        assert!(
            tall.contains('▀') && tall.contains("c copy address"),
            "{tall}"
        );
        assert!(!screen(24).contains('▀'));
        assert!(screen(24).contains("A taller window shows its QR code."));
        // A failed add says why.
        let mut t = Test::new();
        t.acting.answer(
            After::Added {
                name: "dana".into(),
                display: "Dana".into(),
            },
            Ok(json!({"job": {"id": "job-1"}})),
        );
        let mut failed = t.overview.clone();
        failed.jobs[0].state = JobState::Failed;
        failed.jobs[0].error = Some("systemctl failed\nmore".into());
        t.acting.follow(&failed);
        assert_eq!(
            t.acting.notice,
            Some(("Setting up Dana failed. systemctl failed".into(), true))
        );
        assert!(t.acting.sent.iter().all(|(m, _)| m != "people_connect"));
    }

    #[test]
    fn a_broken_address_has_its_fix_and_pages_open_in_place_of_people() {
        let mut t = Test::new();
        let boris = Row::Person(index(&t.overview, "boris"));
        assert!(t.row(&boris).contains(&"Fix their address…".to_string()));
        let ana = Row::Person(index(&t.overview, "ana"));
        assert!(!t.row(&ana).contains(&"Fix their address…".to_string()));
        t.open(&boris);
        t.press(KeyCode::Char('f'), &boris);
        let fix = t.acting.fix.as_ref().unwrap();
        let labels: Vec<&str> = fix.items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels.len(), 3, "{labels:?}");
        assert!(labels[0].starts_with("Open: ") && labels[2].starts_with("Copy: "));
        let FixDo::Copy(snippet, _) = fix.items[2].value.clone() else {
            panic!("a copy step")
        };
        t.press(KeyCode::Char('3'), &boris);
        assert_eq!(t.acting.copied, vec![snippet]);
        t.press(KeyCode::Esc, &boris);
        assert!(t.acting.fix.is_none());
        // With the MCP gateway, MCP tools open its page for the target.
        t.acting.tools = true;
        t.acting.open_sharing_for_test(&t.overview, &ana);
        t.press(KeyCode::Char('m'), &ana);
        assert_eq!(
            t.acting.page.take(),
            Some(("vendetta".into(), "tools-ana".into()))
        );
        assert_eq!(tools_page("everyone").as_deref(), Some("tools-_everyone"));
        assert_eq!(
            tools_page("project:vendetta").as_deref(),
            Some("tools-_project-vendetta")
        );
        assert_eq!(tools_page("project:ana/pinebox"), None);
        // Secrets, when a plugin offers it.
        t.acting.secrets = Some(("vendetta".into(), "secrets".into()));
        t.open(&ana);
        t.press(KeyCode::Char('t'), &ana);
        assert_eq!(
            t.acting.page.take(),
            Some(("vendetta".into(), "secrets".into()))
        );
    }

    #[test]
    fn a_move_into_a_sandbox_asks_where_and_passwords_are_found_as_typed() {
        let mut t = Test::new();
        let ana = Row::Person(index(&t.overview, "ana"));
        let pick_dotfiles = |t: &mut Test| {
            t.open(&ana);
            t.press(KeyCode::Char('s'), &ana);
            let key = t
                .acting
                .share
                .as_ref()
                .unwrap()
                .items
                .iter()
                .find(|i| i.label.starts_with("dotfiles"))
                .unwrap()
                .key;
            t.press(KeyCode::Char(key), &ana);
            assert_eq!(t.last(), ("sandbox_projects".into(), json!({})));
        };
        let after = After::Hosts {
            project: "dotfiles".into(),
            folder: "~/projects/dotfiles".into(),
        };
        pick_dotfiles(&mut t);
        t.acting.answer(
            after.clone(),
            Ok(json!({"projects": [], "hosts": [{"name": "lab"}]})),
        );
        assert_eq!(t.acting.share.as_ref().unwrap().items[0].label, "This host");
        t.press(KeyCode::Char('2'), &ana);
        assert_eq!(
            t.last(),
            (
                "sandbox_project_create".into(),
                json!({"from": {"existing": "~/projects/dotfiles"}, "host": "lab"})
            )
        );
        // No hosts: on this host, at once.
        pick_dotfiles(&mut t);
        t.acting
            .answer(after, Ok(json!({"projects": [], "hosts": []})));
        assert_eq!(
            t.last(),
            (
                "sandbox_project_create".into(),
                json!({"from": {"existing": "~/projects/dotfiles"}})
            )
        );
        // Single passwords: each key searches; a stale answer is dropped.
        t.acting.open_sharing_for_test(&t.overview, &ana);
        t.press(KeyCode::Char('i'), &ana);
        t.press(KeyCode::Char('g'), &ana);
        t.press(KeyCode::Char('i'), &ana);
        let searched: Vec<Value> = t
            .acting
            .sent
            .iter()
            .filter(|(m, _)| m == "sharing_search")
            .map(|(_, p)| p["query"].clone())
            .collect();
        assert_eq!(searched, vec![json!("g"), json!("gi")]);
        let found: Vec<Value> = fixture()["search"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                let mut item = item.clone();
                item["on"] = json!(false);
                item
            })
            .collect();
        t.acting.answer(
            After::Found { query: "g".into() },
            Ok(json!({"items": found[..1]})),
        );
        assert!(t.acting.found.is_empty(), "a stale answer");
        t.acting.answer(
            After::Found { query: "gi".into() },
            Ok(json!({"items": found})),
        );
        assert_eq!(t.acting.found.len(), 3);
        t.press(KeyCode::Down, &ana);
        t.press(KeyCode::Enter, &ana);
        assert_eq!(
            t.last(),
            (
                "sharing_set".into(),
                json!({"to": "person:ana", "what": "item:pass://v-agents/i-npm", "on": true})
            )
        );
        t.acting.answer(
            After::Reread {
                to: "person:ana".into(),
                kind: "item",
                what: "item:pass://v-agents/i-npm".into(),
            },
            Ok(json!({})),
        );
        assert!(t.acting.found[1].on && t.acting.prompt.is_some());
    }
}
