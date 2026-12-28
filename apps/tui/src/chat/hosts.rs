//! What Chats can connect to: the coordinator, this computer, and the
//! coordinator's other computers, as this computer's worker lists them; and
//! the picker over them.
use super::{ChatAction, ChatView, Dialog, Outcome, Start, session::Link};
use anyhow::{Context, Result, bail};
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};
use vendetta_protocol_rt::Client;

/// The coordinator's name for `--host`, and its [`Host::id`].
pub(crate) const COORDINATOR: &str = "coordinator";

/// This computer, as a [`Chosen`] keeps it: its id changes with its coordinator.
pub(crate) const HERE: &str = "this computer";

/// Where the chooser remembers what was picked last, in `chooser.json`.
const REMEMBERED: &str = "chats_host";

/// What the owner chose Chats to connect to.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Chosen {
    /// [`COORDINATOR`], [`HERE`], a worker's id, or what `--host` was given.
    pub id: String,
    pub name: String,
}

impl Chosen {
    /// What `--host` names, for this run only.
    pub(crate) fn named(name: String) -> Self {
        let id = name.clone();
        Self { id, name }
    }

    /// The one picked last, on any run.
    pub(crate) fn remembered() -> Option<Self> {
        serde_json::from_value(crate::ui::remembered_value(REMEMBERED)).ok()
    }

    pub(crate) fn remember(&self) {
        crate::ui::remember_value(REMEMBERED, json!(self));
    }

    pub(super) fn here(&self) -> bool {
        self.id == HERE
    }

    /// As a sentence names it.
    fn place(&self) -> String {
        if self.id.eq_ignore_ascii_case(COORDINATOR) {
            "the coordinator".into()
        } else {
            crate::dialog::one_line(&self.name).into_owned()
        }
    }
}

impl From<&Host> for Chosen {
    fn from(host: &Host) -> Self {
        Self {
            id: if host.here { HERE } else { &host.id }.into(),
            name: if host.here { HERE } else { &host.name }.into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Host {
    /// [`COORDINATOR`], or the worker's id; empty for a computer with no coordinator.
    pub id: String,
    pub name: String,
    /// Its app's endpoint, when it runs one.
    pub url: Option<String>,
    /// This computer, reached at its own app.
    pub here: bool,
    pub linked: bool,
    /// Linked by a Vendetta too old for calls to go there.
    pub needs_update: bool,
}

impl Host {
    /// As a sentence names it.
    pub(crate) fn place(&self) -> String {
        if self.here {
            "this computer".into()
        } else if self.id == COORDINATOR {
            "the coordinator".into()
        } else {
            crate::dialog::one_line(&self.name).into_owned()
        }
    }

    pub(crate) fn no_app(&self) -> Option<String> {
        (!self.here && self.url.is_none())
            .then(|| format!("There is no app to connect to on {}.", self.place()))
    }
}

/// The coordinator first, then this computer, then the others by name.
pub(crate) fn known(control: &Client) -> Result<Vec<Host>> {
    let status = control.call("coordinator_status", json!({}))?;
    let own = status["worker_id"].as_str().unwrap_or_default();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let url = |value: &Value| value["app_url"].as_str().map(str::to_owned);
    let mut hosts = Vec::new();
    // A worker just started reads "off" until its link's first try, though it
    // knows the coordinator's app already.
    if status["state"].as_str().is_some_and(|state| state != "off") || status["app_url"].is_string()
    {
        hosts.push(Host {
            id: COORDINATOR.into(),
            name: "Coordinator".into(),
            url: url(&status),
            here: false,
            linked: status["state"] == "linked",
            needs_update: false,
        });
    }
    hosts.push(Host {
        id: own.to_owned(),
        name: text(&status["worker_name"]),
        url: None,
        here: true,
        linked: true,
        needs_update: false,
    });
    let listed = control.call("list_workers", json!({}))?;
    let mut others: Vec<Host> = listed["workers"]
        .as_array()
        .into_iter()
        .flatten()
        // A run lives as long as its job, and serves no app.
        .filter(|worker| worker["id"] != own && worker["run"].is_null())
        .map(|worker| Host {
            id: text(&worker["id"]),
            name: text(&worker["name"]),
            url: url(worker),
            here: false,
            linked: worker["state"] == "linked",
            needs_update: worker["state"] == "needs_update",
        })
        .collect();
    others.sort_by_key(|host| host.name.to_lowercase());
    hosts.extend(others);
    Ok(hosts)
}

/// Where Chats goes when nothing was chosen: the coordinator, when it runs an
/// app, or this computer.
pub(crate) fn default_of(hosts: &[Host]) -> Option<&Host> {
    (hosts
        .iter()
        .find(|host| host.id == COORDINATOR && host.url.is_some()))
    .or_else(|| hosts.iter().find(|host| host.here))
}

/// The one chosen, by its id or its name in any case.
pub(crate) fn find(hosts: &[Host], chosen: &Chosen) -> Result<Host> {
    let wanted = &chosen.id;
    if chosen.here()
        && let Some(here) = hosts.iter().find(|host| host.here)
    {
        return Ok(here.clone());
    }
    let by = |of: fn(&Host) -> &String| {
        hosts
            .iter()
            .find(|host| !of(host).is_empty() && of(host).eq_ignore_ascii_case(wanted))
    };
    if let Some(host) = by(|host| &host.id).or_else(|| by(|host| &host.name)) {
        return Ok(host.clone());
    }
    if hosts.iter().all(|host| host.here) {
        bail!("This computer has no coordinator, so Chats knows no other computer.");
    }
    if chosen.name != *wanted {
        bail!("{} is no longer one of your computers.", chosen.place());
    }
    bail!("No computer is named {wanted}.");
}

/// [`known`], asked of this computer's worker. Blocking.
pub(crate) fn read() -> Result<Vec<Host>, String> {
    // Tests never ask the worker of whoever runs them.
    if cfg!(test) {
        return Err(NO_WORKER.into());
    }
    let read = || -> Result<Vec<Host>> {
        let socket = vendetta_protocol_rt::socket_path()?;
        let control = Client::connect(&socket, "chooser").context(NO_WORKER)?;
        known(&control)
    };
    read().map_err(|error| format!("{error:#}"))
}

pub(crate) const NO_WORKER: &str = "This computer's worker, which knows the other computers, is not running; start it with `vendetta notify start`";

/// The open picker.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Picker {
    /// None while they are read.
    pub hosts: Option<Result<Vec<Host>, String>>,
    pub at: usize,
    /// Why it opened by itself, or why the last pick can't be.
    pub why: Option<String>,
    /// It opened by itself, as the chosen one can't be reached.
    pub offered: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Picked {
    Stay,
    Close,
    Connect(Host),
}

impl Picker {
    pub(crate) fn key(&mut self, key: KeyEvent) -> Picked {
        if key.code == KeyCode::Esc {
            return Picked::Close;
        }
        let Some(Ok(hosts)) = &self.hosts else {
            return Picked::Stay;
        };
        let last = hosts.len().saturating_sub(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => self.at = (self.at + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                self.at = self.at.saturating_sub(1)
            }
            KeyCode::Enter => return self.pick(self.at),
            KeyCode::Char(c) if crate::keys::plain(&key) => {
                if let Some(digit @ 1..) = c.to_digit(10) {
                    return self.pick(digit as usize - 1);
                }
            }
            _ => {}
        }
        Picked::Stay
    }

    fn pick(&mut self, at: usize) -> Picked {
        let Some(Ok(hosts)) = &self.hosts else {
            return Picked::Stay;
        };
        let Some(host) = hosts.get(at) else {
            return Picked::Stay;
        };
        self.at = at;
        if let Some(why) = host.no_app() {
            self.why = Some(why);
            return Picked::Stay;
        }
        Picked::Connect(host.clone())
    }

    /// The picker's words; `now` is the place Chats is connected to.
    pub(crate) fn body(&self, now: &str) -> String {
        let mut out = String::new();
        if let Some(why) = &self.why {
            out.push_str(&format!("{why}\n\n"));
        }
        let hosts = match &self.hosts {
            None => return out + "Reading the computers…\n\nEsc close",
            Some(Err(error)) => return out + error + "\n\nEsc close",
            Some(Ok(hosts)) => hosts,
        };
        for (i, host) in hosts.iter().enumerate() {
            let mut line = format!("{} {}. ", if i == self.at { "›" } else { " " }, i + 1);
            line.push_str(&match host.place() {
                place if host.here && !host.name.is_empty() => {
                    format!("{} ({place})", crate::dialog::one_line(&host.name))
                }
                place => place,
            });
            if host.place() == now {
                line.push_str(" · chosen");
            }
            if host.needs_update {
                line.push_str(" · needs the update");
            } else if !host.linked {
                line.push_str(" · unreachable");
            } else if host.no_app().is_some() {
                line.push_str(" · no app");
            }
            out.push_str(&line);
            out.push('\n');
        }
        out + "\n1-9 or Enter connect · Esc stay"
    }
}

/// What the view does with its choice.
impl ChatView {
    /// Where Chats is, or is going, when that isn't this computer.
    pub(crate) fn elsewhere(&self) -> Option<String> {
        match (&self.host, &self.chosen) {
            (Some(host), _) => (!host.here).then(|| host.place()),
            (None, Some(chosen)) if !chosen.here() && !matches!(self.start, Start::Live(_)) => {
                Some(chosen.place())
            }
            _ => None,
        }
    }

    /// Where Chats is when that is another computer: the coordinator shows
    /// this one's chats too.
    pub(crate) fn on_another_computer(&self) -> Option<String> {
        self.elsewhere().filter(|place| place != "the coordinator")
    }

    /// Where Chats is; empty while nothing was chosen and it isn't read yet
    /// where that leads.
    pub(super) fn place(&self) -> String {
        let reading = matches!(self.start, Start::Planning(_) | Start::Off(_));
        if self.chosen.is_none() && self.host.is_none() && reading && !self.left {
            return String::new();
        }
        self.elsewhere().unwrap_or_else(|| HERE.into())
    }

    /// Names what was picked before it is planned.
    pub(crate) fn heading_to(&mut self, host: Host) {
        self.host = (!host.here).then_some(host);
    }

    /// Ends the link as the owner goes to another computer; what it is kept
    /// by, or none when it holds nothing. It keeps its messages not confirmed
    /// or not sent, their files, and what is in the box.
    pub(crate) fn leave(&mut self) -> Option<Option<String>> {
        if matches!(self.start, Start::Planning(_) | Start::Off(_)) {
            // Left again before it linked again: as it was.
            if !self.left {
                return None;
            }
        } else {
            self.poll();
            self.model.leave();
            self.left = true;
        }
        self.save_drafts();
        self.dialog = None;
        // Ends the session, once what it was given is written.
        self.start = Start::Off(super::Off::new(String::new()));
        Some(self.host.as_ref().map(|host| host.id.clone()))
    }

    /// What waits here for it to be chosen again, to say as it is left.
    pub(crate) fn waiting_words(&self) -> Option<String> {
        use vendetta_kit::models::{Delivery, Sender};
        let (held, others): (Vec<_>, Vec<_>) = (self.model.chat.state.messages.values().flatten())
            .filter(|m| m.from == Sender::Owner)
            .filter(|m| matches!(m.delivery, Some(Delivery::Sending | Delivery::Failed)))
            .partition(|m| m.is_held());
        let waits = others.len();
        if waits == 0 && !held.is_empty() {
            let (messages, wait, they) = match held.len() {
                1 => ("message", "waits", "it goes"),
                _ => ("messages", "wait", "they go"),
            };
            return Some(format!(
                "{} {messages} {wait} for {}; {they} once Chats is back there.",
                held.len(),
                self.place()
            ));
        }
        let (messages, wait, them) = match waits {
            0 => return None,
            1 => ("message", "waits", "it"),
            _ => ("messages", "wait", "them"),
        };
        Some(format!(
            "{waits} {messages} {wait} for {}; closing the chooser loses {them}.",
            self.place()
        ))
    }

    /// The owner chose it again: it links anew, holding what it held.
    pub(crate) fn come_back(&mut self, chosen: Chosen) {
        self.chosen = Some(chosen);
        self.start = Start::Planning(super::planning(self.wake.clone(), self.chosen.clone()));
        (self.reached, self.offered) = (false, false);
        (self.offer, self.hosts_read) = (None, None);
    }

    /// Closes the picker, as Chats closes.
    pub(crate) fn close_picker(&mut self) {
        if matches!(self.dialog, Some(Dialog::Hosts(_))) {
            self.dialog = None;
        }
    }

    /// How the link to another computer stands.
    pub(super) fn link_words(&self) -> String {
        let place = self.place();
        match &self.model.link {
            Link::Waiting(seconds) => {
                let key = self.keys.label(ChatAction::Connect);
                let others = key.map_or(String::new(), |key| format!(" · {key} the others"));
                format!(
                    "can't reach {place}, trying again in {}s{others}",
                    seconds.ceil() as u64
                )
            }
            Link::Refused { message, .. } => message.clone(),
            _ => format!("Connecting to {place}…"),
        }
    }

    /// Opens the picker, saying `why` when it opens by itself.
    pub(super) fn pick_host(&mut self, why: Option<String>) -> Outcome {
        let wake = self.wake.clone();
        self.hosts_read = Some(crate::background(move || {
            let hosts = read();
            if let Some(wake) = wake {
                let _ = wake.try_send(());
            }
            hosts
        }));
        self.dialog = Some(Dialog::Hosts(Picker {
            offered: why.is_some(),
            why,
            ..Picker::default()
        }));
        Outcome::Stay
    }

    pub(super) fn host_picked(&mut self, picked: Picked) -> Outcome {
        match picked {
            Picked::Stay => return Outcome::Stay,
            Picked::Close => {}
            // Connected there already.
            Picked::Connect(host) if self.model.online() && host.place() == self.place() => {}
            Picked::Connect(host) => {
                self.dialog = None;
                return Outcome::Connect(host);
            }
        }
        self.dialog = None;
        Outcome::Stay
    }

    /// Takes the picker's computers, and whether the chosen one answers; true
    /// when something changed to draw.
    pub(super) fn poll_hosts(&mut self) -> bool {
        let mut changed = false;
        if let Some(read) = self
            .hosts_read
            .as_ref()
            .and_then(|read| read.try_recv().ok())
        {
            self.hosts_read = None;
            let now = self.place();
            if let Some(Dialog::Hosts(picker)) = &mut self.dialog {
                if let Ok(hosts) = &read {
                    picker.at = hosts.iter().position(|h| h.place() == now).unwrap_or(0);
                }
                picker.hosts = Some(read);
                changed = true;
            }
        }
        // This computer's own app being off is said, and nothing else offered.
        if self.elsewhere().is_none() || self.reached {
            return changed;
        }
        if self.model.online() {
            self.reached = true;
            self.offer = None;
            // What it offered is no longer needed: Enter would leave.
            if matches!(&self.dialog, Some(Dialog::Hosts(picker)) if picker.offered) {
                self.dialog = None;
            }
            return true;
        }
        let why = match (&self.start, &self.model.link) {
            (Start::Off(off), _) => Some(off.why.clone()),
            (_, Link::Refused { message, .. }) => Some(message.clone()),
            (_, Link::Waiting(_)) => Some(String::new()),
            _ => None,
        };
        if let Some(why) = why
            && !std::mem::replace(&mut self.offered, true)
        {
            let words = format!("Can't connect to {}. {why}", self.place());
            self.offer = Some(words.trim_end().to_owned());
            changed = true;
        }
        changed
    }

    /// Shows the others, once Chats itself is on screen, nothing else asks,
    /// and no text is being typed, whose keys would pick one.
    pub(super) fn offer_hosts(&mut self) {
        if self.dialog.is_none()
            && self.chat_menu.is_none()
            && !self.typing()
            && let Some(why) = self.offer.take()
        {
            self.pick_host(Some(why));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A linked computer, `box`, with two others.
    pub(crate) fn fleet(worker: &crate::server::fake::Worker) {
        worker
            .reply(
                "coordinator_status",
                json!({"state": "linked", "app_url": "wss://hub.example/v1",
                       "worker_id": "w1", "worker_name": "box"}),
            )
            .reply(
                "list_workers",
                json!({"workers": [
                    {"id": "w3", "name": "Pi", "state": "linked", "app_url": "wss://pi.example/v1"},
                    {"id": "w1", "name": "box", "state": "linked", "app_url": "wss://box.example/v1"},
                    {"id": "w2", "name": "attic", "state": "unreachable"},
                    {"id": "w5", "name": "barn", "state": "needs_update"},
                    {"id": "w4", "name": "job", "state": "linked", "run": "github"}
                ]}),
            );
    }

    pub(crate) fn hosts_of(script: impl FnOnce(&crate::server::fake::Worker)) -> Vec<Host> {
        let folder = crate::test_support::tempdir().unwrap();
        let worker = crate::server::fake::Worker::serve(&folder.path().join("tmux"));
        script(&worker);
        known(&Client::over(worker.connect(), "chooser").unwrap()).unwrap()
    }

    #[test]
    fn the_coordinator_comes_first_then_this_computer_then_the_others() {
        let hosts = hosts_of(fleet);
        let places: Vec<String> = hosts.iter().map(Host::place).collect();
        assert_eq!(
            places,
            ["the coordinator", "this computer", "attic", "barn", "Pi"],
            "a run is not offered"
        );
        for (wanted, id) in [
            ("Coordinator", COORDINATOR),
            ("BOX", "w1"),
            ("pi", "w3"),
            ("w2", "w2"),
        ] {
            assert_eq!(
                find(&hosts, &Chosen::named(wanted.into())).unwrap().id,
                id,
                "{wanted}"
            );
        }
        let unknown = find(&hosts, &Chosen::named("shed".into()))
            .unwrap_err()
            .to_string();
        assert_eq!(unknown, "No computer is named shed.");
        // With no coordinator there is only this computer.
        let alone = hosts_of(|worker| {
            worker
                .reply("coordinator_status", json!({"state": "off"}))
                .reply("list_workers", json!({"workers": []}));
        });
        assert_eq!(alone.len(), 1);
        assert!(alone[0].here);
        let none = find(&alone, &Chosen::named(COORDINATOR.into()))
            .unwrap_err()
            .to_string();
        assert!(none.contains("no coordinator"), "{none}");
    }

    #[test]
    fn the_picker_marks_the_chosen_one_and_refuses_one_with_no_app() {
        let mut picker = Picker {
            hosts: Some(Ok(hosts_of(fleet))),
            ..Picker::default()
        };
        let body = picker.body("this computer");
        assert!(body.contains("› 1. the coordinator\n"), "{body}");
        assert!(body.contains("2. box (this computer) · chosen\n"), "{body}");
        assert!(body.contains("3. attic · unreachable\n"), "{body}");
        assert!(body.contains("4. barn · needs the update\n"), "{body}");
        assert_eq!(picker.key(KeyCode::Char('3').into()), Picked::Stay);
        assert!(picker.body("").contains("no app to connect to on attic"));
        let Picked::Connect(pi) = picker.key(KeyCode::Char('5').into()) else {
            panic!("not picked");
        };
        assert_eq!(pi.id, "w3");
        assert_eq!(picker.key(KeyCode::Char('9').into()), Picked::Stay);
        assert_eq!(picker.key(KeyCode::Esc.into()), Picked::Close);
    }
}
