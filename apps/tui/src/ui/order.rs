//! Pins and the steady order: the list order the worker computes and every
//! client shows as given (`docs/protocol.md`, List order), and pinning from
//! the tree.

use super::*;
use vendetta_list_order::Band as KitBand;
use vendetta_protocol::rpc::teams::{GetListOrder, ListOrder, Pins, SetPin};

/// The owner's pins, as `pins` reads them, and the worker's list order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Order {
    /// Pinned conversations, in the order pinned.
    pub(super) agents: Vec<String>,
    /// Pinned projects by name, in the owner's pin order.
    pub(super) projects: Vec<String>,
    /// The worker's list order.
    pub(super) list: ListOrder,
}

impl Order {
    /// Takes `pins`'s reply; one that does not read changes nothing.
    pub(super) fn read_pins(&mut self, reply: &serde_json::Value) {
        if let Ok(pins) = serde_json::from_value::<Pins>(reply.clone()) {
            self.set_pins(pins);
        }
    }

    pub(super) fn set_pins(&mut self, pins: Pins) {
        self.agents = pins.agents;
        self.projects = pins.projects;
    }

    /// Takes `list_order`'s reply; one that does not read changes nothing.
    pub(super) fn read_list(&mut self, reply: &serde_json::Value) {
        if let Ok(list) = serde_json::from_value::<ListOrder>(reply.clone()) {
            self.list = list;
        }
    }

    pub(super) fn agent_pinned(&self, key: &str) -> bool {
        self.agents.iter().any(|pinned| pinned == key)
    }

    pub(super) fn project_pin(&self, name: &str) -> Option<usize> {
        self.projects.iter().position(|pinned| pinned == name)
    }

    /// Where a project's section is in the list.
    fn section(&self, name: &str) -> Option<usize> {
        self.list
            .sections
            .iter()
            .position(|section| section.project == name)
    }

    /// Where the list has a row of `keys` beneath a row of `parent`'s (at
    /// the top, with none), by its place in the whole list; else any row of
    /// theirs.
    fn rank(&self, parent: &[String], keys: &[String]) -> Option<usize> {
        let mut at = 0;
        let mut anywhere = None;
        for section in &self.list.sections {
            let mut above: Vec<&str> = Vec::new();
            for row in &section.rows {
                above.truncate(row.depth as usize);
                if keys.contains(&row.key) {
                    let under = match above.last() {
                        Some(manager) => parent.iter().any(|key| key == manager),
                        None => parent.is_empty(),
                    };
                    if under {
                        return Some(at);
                    }
                    anywhere.get_or_insert(at);
                }
                above.push(&row.key);
                at += 1;
            }
        }
        anywhere
    }

    /// Shows a pin at once, before the worker's list comes: pins it, and
    /// moves a pinned agent's rows first among their siblings and a pinned
    /// project's section after the other pinned ones.
    pub(super) fn pin_now(&mut self, pin: &SetPin) {
        match (&pin.agent, &pin.project) {
            (Some(key), _) => {
                self.agents.retain(|pinned| pinned != key);
                if !pin.pinned {
                    return;
                }
                self.agents.push(key.clone());
                for section in &mut self.list.sections {
                    let rows = &section.rows;
                    let Some(at) = rows.iter().position(|row| &row.key == key) else {
                        continue;
                    };
                    let places: Vec<(u32, ())> = rows.iter().map(|row| (row.depth, ())).collect();
                    let moving: Vec<&str> = vendetta_list_order::siblings(&places, at)
                        .into_iter()
                        .map(|i| rows[i].key.as_str())
                        .filter(|sibling| sibling != key)
                        .collect();
                    let moving: Vec<&str> = std::iter::once(key.as_str()).chain(moving).collect();
                    let depths: Vec<u32> = rows.iter().map(|row| row.depth).collect();
                    let keys: Vec<&str> = rows.iter().map(|row| row.key.as_str()).collect();
                    let order = vendetta_list_order::moved(&depths, &keys, &moving);
                    section.rows = order.iter().map(|&i| section.rows[i].clone()).collect();
                }
            }
            (None, Some(project)) => {
                self.projects.retain(|pinned| pinned != project);
                if !pin.pinned {
                    return;
                }
                let at = match &pin.before {
                    Some(before) => self.project_pin(before).unwrap_or(self.projects.len()),
                    None => self.projects.len(),
                };
                self.projects.insert(at, project.clone());
                let Some(from) = self.section(project) else {
                    return;
                };
                let section = self.list.sections.remove(from);
                let to = self
                    .list
                    .sections
                    .iter()
                    .position(|other| {
                        other.project != vendetta_protocol::CHATS
                            && self.project_pin(&other.project).is_none_or(|pin| pin > at)
                    })
                    .unwrap_or(self.list.sections.len());
                self.list.sections.insert(to, section);
            }
            (None, None) => {}
        }
    }
}

/// A pin in flight: the worker's pins and list order after it, or why it
/// failed and what was shown before it.
pub(super) type PinOutcome =
    std::result::Result<(Pins, Option<ListOrder>, String), (String, Order)>;

/// A project's place among its peers in the steady order, after the Master
/// and Chats: the worker's list order; one the list does not hold (no agent
/// listed) among the pinned ones by its pin, else after those it holds, by
/// name.
pub(super) fn steady_projects(order: &Order, a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (order.section(a), order.section(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (listed_a, listed_b) => match (order.project_pin(a), order.project_pin(b)) {
            (Some(pin_a), Some(pin_b)) => pin_a.cmp(&pin_b),
            (Some(_), None) if listed_a.is_none() => Ordering::Less,
            (None, Some(_)) if listed_b.is_none() => Ordering::Greater,
            _ => match (listed_a, listed_b) {
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                _ => a.to_lowercase().cmp(&b.to_lowercase()),
            },
        },
    }
}

/// A row's place among its siblings in the steady order: the project file's
/// row, then schedules, then agents where the worker's list has them; one it
/// does not (a project file's agent not running, a tab with no agent) by its
/// group (pinned, declared, live, exited) among them, a tab with no agent
/// after the live ones.
#[derive(Clone, Debug)]
struct Place {
    class: u8,
    band: KitBand,
    agentless: bool,
    rank: Option<usize>,
}

/// Each place's sort key, `(class, rank, before or after it)`.
fn sort_keys(places: &[Place]) -> Vec<(u8, usize, i8)> {
    let listed: Vec<(usize, KitBand)> = places
        .iter()
        .filter_map(|place| Some((place.rank?, place.band)))
        .collect();
    let first = |keep: &dyn Fn(KitBand) -> bool| {
        listed
            .iter()
            .filter(|(_, band)| keep(*band))
            .map(|(rank, _)| *rank)
            .min()
    };
    let last = |keep: &dyn Fn(KitBand) -> bool| {
        listed
            .iter()
            .filter(|(_, band)| keep(*band))
            .map(|(rank, _)| *rank)
            .max()
    };
    places
        .iter()
        .map(|place| {
            if place.class < 2 {
                return (place.class, 0, 0);
            }
            if let Some(rank) = place.rank {
                return (2, rank, 0);
            }
            let band = if place.agentless {
                KitBand::Live
            } else {
                place.band
            };
            match (first(&|other| other > band), last(&|other| other <= band)) {
                (_, Some(rank)) if place.agentless => (2, rank, 1),
                (Some(rank), _) => (2, rank, -1),
                (None, Some(rank)) => (2, rank, 1),
                (None, None) => (2, usize::MAX, 0),
            }
        })
        .collect()
}

impl App {
    /// The conversations a row stands for: its archive's, its declared
    /// agent's, or its agents'.
    fn row_keys(&self, row: &Row) -> Vec<String> {
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return vec![self.conversation(entry)];
        }
        if let Some((_, agent)) = self.placeholder(row) {
            return agent.conversation_key.iter().cloned().collect();
        }
        if let Some(key) = row.key.strip_prefix(ENDED_ROW) {
            return vec![key.to_owned()];
        }
        if row.kind == Kind::Session {
            return Vec::new();
        }
        row_agents(row, &self.panes, &self.unplaced)
            .filter_map(|agent| self.teams.key(agent))
            .map(str::to_owned)
            .collect()
    }

    /// Whether a row's conversation, or a project row's project, is pinned.
    pub(super) fn row_pinned(&self, row: &Row) -> bool {
        if row.kind == Kind::Session {
            return self.teams.order.project_pin(&row.label).is_some();
        }
        self.row_keys(row)
            .iter()
            .any(|key| self.teams.order.agent_pinned(key))
    }

    fn place(&self, row: &Row, parent: &[String]) -> Place {
        let class = if row.key.starts_with(crate::project_file_ui::FILE_ROW_PREFIX) {
            0
        } else if row.key.starts_with("cron:") || row.key.ends_with(PAST_SCHEDULES) {
            1
        } else {
            2
        };
        if class < 2 {
            return Place {
                class,
                band: KitBand::default(),
                agentless: false,
                rank: None,
            };
        }
        let keys = self.row_keys(row);
        let placeholder = self.placeholder(row).is_some();
        Place {
            class,
            band: self.row_band(row, &keys),
            agentless: keys.is_empty() && !placeholder && row.archive.is_none(),
            rank: self.teams.order.rank(parent, &keys),
        }
    }

    /// The group a row's agent is listed in: the first that matches.
    fn row_band(&self, row: &Row, keys: &[String]) -> KitBand {
        if keys.iter().any(|key| self.teams.order.agent_pinned(key)) {
            KitBand::Pinned
        } else if self.placeholder(row).is_some()
            || keys.iter().any(|key| self.teams.declared.contains_key(key))
        {
            KitBand::Declared
        } else if row.archive.is_some() || row.key.starts_with(ENDED_ROW) {
            KitBand::Exited
        } else {
            KitBand::Live
        }
    }

    /// A project's rows in the steady order, at every level: its top rows,
    /// and each agent's members beneath it. A tab of several panes keeps its
    /// panes' order. `parent` is the row they are beneath; `keys`, its
    /// conversations, none for a project's top rows.
    pub(super) fn steady(&self, rows: Vec<Row>, parent: &str, keys: &[String]) -> Vec<Row> {
        let mut units: Vec<Vec<Row>> = Vec::new();
        for row in rows {
            match units.last_mut() {
                Some(unit) if row.parent.as_deref() != Some(parent) => unit.push(row),
                _ => units.push(vec![row]),
            }
        }
        let units: Vec<Vec<Row>> = units
            .into_iter()
            .map(|mut unit| {
                let beneath = unit.split_off(1);
                if !beneath.is_empty() {
                    let head = &unit[0];
                    let beneath = if head.members.len() > 1 && self.is_expanded(&head.key) {
                        // A tab's panes stay in order; those beneath them sort.
                        self.steady_each(beneath, &head.key)
                    } else {
                        self.steady(beneath, &head.key, &self.row_keys(head))
                    };
                    unit.extend(beneath);
                }
                unit
            })
            .collect();
        let places: Vec<Place> = units
            .iter()
            .map(|unit| self.place(&unit[0], keys))
            .collect();
        let mut sorted: Vec<((u8, usize, i8), Vec<Row>)> =
            sort_keys(&places).into_iter().zip(units).collect();
        sorted.sort_by_key(|(key, _)| *key);
        sorted.into_iter().flat_map(|(_, unit)| unit).collect()
    }

    /// `rows`, beneath `parent`, in their order, each row's own beneath it
    /// in the steady order.
    fn steady_each(&self, rows: Vec<Row>, parent: &str) -> Vec<Row> {
        let mut out = Vec::new();
        let mut unit: Vec<Row> = Vec::new();
        let flush = |unit: &mut Vec<Row>, out: &mut Vec<Row>| {
            if unit.is_empty() {
                return;
            }
            let beneath = unit.split_off(1);
            let (key, keys) = (unit[0].key.clone(), self.row_keys(&unit[0]));
            out.append(unit);
            out.extend(self.steady(beneath, &key, &keys));
        };
        for row in rows {
            if row.parent.as_deref() == Some(parent) {
                flush(&mut unit, &mut out);
            }
            unit.push(row);
        }
        flush(&mut unit, &mut out);
        out
    }

    /// The pin key: pins the selected agent or project, or unpins it.
    pub(super) fn toggle_pin(&mut self, socket: &std::path::Path) {
        if self.pinning.is_some() {
            self.error = "A pin is still under way.".into();
            return;
        }
        let history = (self.focus == Focus::History).then(|| {
            self.selected_history()
                .map(|entry| self.conversation(entry))
        });
        let Some(row) = self.rows.get(self.selected).filter(|_| history.is_none()) else {
            match history.flatten() {
                Some(key) => self.pin_agent(socket, key, None),
                None => self.error = "Select an agent or a project to pin.".into(),
            }
            return;
        };
        if row.kind == Kind::Session {
            if row.key == MASTER_GROUP || row.label == vendetta_protocol::CHATS {
                self.error = "The Master and Chats are always first.".into();
                return;
            }
            let pinned = self.teams.order.project_pin(&row.label).is_some();
            let name = row.label.clone();
            self.send_pin(
                socket,
                SetPin {
                    project: Some(name.clone()),
                    pinned: !pinned,
                    ..SetPin::default()
                },
                &name,
            );
            return;
        }
        let keys = self.row_keys(row);
        let [key] = keys.as_slice() else {
            self.error = "Select one agent to pin.".into();
            return;
        };
        let label = row.label.clone();
        self.pin_agent(socket, key.clone(), Some(label));
    }

    /// Pins the conversation `key`, or unpins it.
    fn pin_agent(&mut self, socket: &std::path::Path, key: String, label: Option<String>) {
        let pinned = self.teams.order.agent_pinned(&key);
        let name = self
            .teams
            .names
            .get(&key)
            .cloned()
            .or(label)
            .unwrap_or_else(|| "the agent".into());
        self.send_pin(
            socket,
            SetPin {
                agent: Some(key),
                pinned: !pinned,
                ..SetPin::default()
            },
            &name,
        );
    }

    fn send_pin(&mut self, socket: &std::path::Path, pin: SetPin, name: &str) {
        let on = pin.pinned;
        self.notice = if on { "Pinning…" } else { "Unpinning…" }.into();
        // Shown at once; the worker's list after it replaces this.
        let before = self.teams.order.clone();
        self.teams.order.pin_now(&pin);
        self.rebuild();
        let socket = socket.to_path_buf();
        let said = format!(
            "{} {}.",
            if on { "Pinned" } else { "Unpinned" },
            clean(name)
        );
        self.pinning = Some(crate::background(move || {
            crate::server::shared(&socket)
                .and_then(|server| {
                    let reply = server.request(&pin)?;
                    // The list it changed, which the worker reads once it answered.
                    let list = server.request(&GetListOrder {}).ok();
                    Ok((reply, list, said))
                })
                .map_err(|error| (format!("Pin failed: {error:#}"), before))
        }));
    }

    /// Takes a finished pin's outcome, if one came.
    pub(super) fn poll_pin(&mut self) {
        let Some(outcome) = self.pinning.as_ref().and_then(|r| r.try_recv().ok()) else {
            return;
        };
        self.pinning = None;
        match outcome {
            Ok((reply, list, said)) => {
                self.notice = said;
                self.changed();
                // The worker's events confirm it; show it now.
                self.teams.order.set_pins(reply);
                if let Some(list) = list {
                    self.teams.order.list = list;
                }
            }
            Err((error, before)) => {
                self.error = error;
                self.teams.order = before;
            }
        }
        self.rows_stale = true;
        self.settle_rows();
    }
}
