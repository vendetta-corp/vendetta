//! Formatting, badges, state colors, summary lines, and status labels for tree and history rows.
use super::{App, ENDED_ROW, MANAGER, MASTER_GROUP, MEMBER, Row, Teams, deletes_in};
use crate::dialog::{BLUE, GREEN, MUTED, PEACH, RED, YELLOW};
use crate::graphics::LargeIcon;
use crate::keys::Action;
use crate::terminal::Pane;
use ratatui::prelude::*;
use std::collections::{HashMap, HashSet};
use vendetta_protocol::deletion::Kind;
use vendetta_protocol::{State, agent::Agent};
use vendetta_ui_common::icons::{Icon, IconSet};
use vendetta_ui_common::team;

/// A provider's glyph in its colour, as the chooser draws it: the harness's
/// declared icon, or the generic agent icon for an id the worker did not list.
pub(crate) trait Badge {
    fn badge(&self, provider: &str) -> (String, Color);
}

impl Badge for IconSet {
    fn badge(&self, provider: &str) -> (String, Color) {
        let harness = crate::harnesses::get(provider);
        let (glyph, vendetta_ui_common::icons::Rgb(red, green, blue)) =
            self.harness(harness.as_ref());
        (glyph.to_owned(), Color::Rgb(red, green, blue))
    }
}

pub(in crate::ui) fn team_lead(teams: &Teams, key: &str) -> Option<Span<'static>> {
    teams.managers.contains(key).then(|| {
        Span::styled(
            format!("{} ", team::MANAGER_TAG),
            Style::default().fg(MANAGER).bold(),
        )
    })
}

/// The member tag after a conversation's name in a confirmation, which
/// lists every agent on its own.
pub(in crate::ui) fn team_trail(teams: &Teams, key: &str) -> Option<Span<'static>> {
    teams
        .member_tag(key)
        .map(|tag| Span::styled(format!(" {tag}"), Style::default().fg(MEMBER)))
}

/// The agents a row stands for: those in its panes, then those outside tmux.
pub(in crate::ui) fn row_agents<'a>(
    row: &'a Row,
    panes: &'a [Pane],
    unplaced: &'a [Agent],
) -> impl Iterator<Item = &'a vendetta_protocol::agent::Agent> + 'a {
    row.members
        .iter()
        .flat_map(|i| panes[*i].agents.iter())
        .chain(row.agents.iter().map(|i| &unplaced[*i]))
}

pub(in crate::ui) fn states<'a>(
    row: &'a Row,
    panes: &'a [Pane],
    unplaced: &'a [Agent],
) -> impl Iterator<Item = State> + 'a {
    row_agents(row, panes, unplaced).map(|a| a.state)
}

/// What the chooser shows of an agent's state: its own, or Team working for
/// an idle manager with an agent beneath it still working.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    Approval,
    Input,
    Running,
    TeamWorking,
    Limited,
    Idle,
    Unknown,
}

impl Shown {
    pub(crate) fn of(state: State, team_working: bool) -> Self {
        match state {
            State::Idle if team_working => Self::TeamWorking,
            State::Approval => Self::Approval,
            State::Input => Self::Input,
            State::Running => Self::Running,
            State::Limited => Self::Limited,
            State::Idle => Self::Idle,
            State::Unknown => Self::Unknown,
        }
    }

    /// Its icon: the team glyph for Team working.
    pub(crate) fn icon(self, icons: &IconSet) -> &'static str {
        match self {
            Self::Approval => icons.state(State::Approval),
            Self::Input => icons.state(State::Input),
            Self::Running => icons.state(State::Running),
            Self::TeamWorking => icons.get(Icon::Manager),
            Self::Limited => icons.state(State::Limited),
            Self::Idle => icons.state(State::Idle),
            Self::Unknown => icons.state(State::Unknown),
        }
    }

    /// Its colour, as the HUD colours states; Team working in the running one.
    pub(crate) fn color(self) -> Color {
        match self {
            Self::Running | Self::TeamWorking => GREEN,
            Self::Input => YELLOW,
            Self::Approval => RED,
            Self::Limited => PEACH,
            Self::Idle => BLUE,
            Self::Unknown => MUTED,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Approval => State::Approval.label(),
            Self::Input => State::Input.label(),
            Self::Running => State::Running.label(),
            Self::TeamWorking => "TEAM WORKING",
            Self::Limited => State::Limited.label(),
            Self::Idle => State::Idle.label(),
            Self::Unknown => State::Unknown.label(),
        }
    }
}

/// The states a project's counts list, most urgent first.
pub(in crate::ui) const STATES: [Shown; 7] = [
    Shown::Approval,
    Shown::Input,
    Shown::Running,
    Shown::TeamWorking,
    Shown::Limited,
    Shown::Idle,
    Shown::Unknown,
];

/// Large provider icons drawn through Kitty graphics, by provider id.
pub(crate) type LargeIcons = HashMap<String, LargeIcon>;

pub(in crate::ui) fn provider_span(
    provider: &str,
    icons: &IconSet,
    large: &LargeIcons,
) -> Span<'static> {
    large.get(provider).map(LargeIcon::span).unwrap_or_else(|| {
        let (badge, color) = icons.badge(provider);
        Span::styled(format!("{badge} "), color)
    })
}

/// The providers of `agents`, each once: the worker's harnesses in its order,
/// then any it did not list, as they come.
pub(crate) fn providers_of<'a>(agents: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut present: Vec<String> = Vec::new();
    for provider in agents {
        if !present.iter().any(|known| known == provider) {
            present.push(provider.to_owned());
        }
    }
    let listed = crate::harnesses::ids();
    let (known, unknown): (Vec<String>, Vec<String>) =
        present.into_iter().partition(|id| listed.contains(id));
    let mut ordered: Vec<String> = listed.into_iter().filter(|id| known.contains(id)).collect();
    ordered.extend(unknown);
    ordered
}

/// How a confirmation names a process: by PID, or a sandbox agent by its
/// sandbox, since the chooser's handle for it is no PID.
pub(in crate::ui) fn process_label(pid: u32, process_key: Option<&str>) -> String {
    if !crate::sandboxes_ui::is_handle(pid) {
        return format!("PID {pid}");
    }
    match process_key.and_then(crate::sandboxes_ui::sandbox_of) {
        Some((name, None)) => format!("in sandbox {name}"),
        Some((name, Some(person))) => format!("in {person}'s sandbox {name}"),
        None => "in a sandbox".into(),
    }
}

/// Why the preview's terminal key does nothing on a sandbox agent.
pub(in crate::ui) fn sandbox_typing(keys: &crate::keys::Keys) -> String {
    format!(
        "Typing in the preview is not in sandboxes yet; {} opens the agent.",
        keys.label(Action::Confirm)
    )
}

/// A sandbox's badge.
pub(in crate::ui) use crate::dialog::SANDBOX;

/// The icon a sandbox agent shows in place of its state while its sandbox
/// cannot be reached: stopped, or unreachable (its link or runtime down).
pub(in crate::ui) fn sandbox_state(sandbox: &crate::sandboxes_ui::SandboxAgent) -> Option<Icon> {
    match sandbox.state {
        vendetta_protocol::SandboxState::Running => None,
        vendetta_protocol::SandboxState::Stopped | vendetta_protocol::SandboxState::Updating => {
            Some(Icon::Stopped)
        }
        vendetta_protocol::SandboxState::Unreachable
        | vendetta_protocol::SandboxState::Unavailable => Some(Icon::Unreachable),
    }
}

/// A share's marks.
pub(in crate::ui) use crate::dialog::MANAGER as SHARED;

/// The share marks of what `sandboxes` lists: `⇄` when another person shares
/// any of it, and the given-share glyph with how many people see it.
pub(in crate::ui) fn share_spans<'a>(
    sandboxes: impl IntoIterator<Item = &'a crate::sandboxes_ui::SandboxAgent>,
    icons: &IconSet,
) -> Vec<Span<'static>> {
    let (mut received, mut people) = (false, std::collections::BTreeSet::new());
    for sandbox in sandboxes {
        received |= sandbox.shared.is_some();
        people.extend(sandbox.shares.iter().cloned());
    }
    let mut spans = Vec::new();
    if received {
        spans.push(Span::styled(
            format!("{} ", icons.get(Icon::Received)),
            SHARED,
        ));
    }
    if !people.is_empty() {
        spans.push(Span::styled(
            format!("{}{} ", icons.get(Icon::Given), people.len()),
            SHARED,
        ));
    }
    spans
}

/// An agent's state icon, dimmed to its sandbox's state when that is down.
pub(in crate::ui) fn state_span(
    agent: &vendetta_protocol::agent::Agent,
    icons: &IconSet,
    teams: &Teams,
    count: &str,
) -> Span<'static> {
    match teams.sandboxes.get(&agent.pid).and_then(sandbox_state) {
        Some(icon) => Span::styled(format!("{}{count} ", icons.get(icon)), MUTED),
        None => {
            let shown = teams.shown(agent);
            Span::styled(format!("{}{count} ", shown.icon(icons)), shown.color())
        }
    }
}

pub(in crate::ui) fn summary(
    row: &Row,
    panes: &[Pane],
    unplaced: &[Agent],
    teams: &Teams,
    icons: &IconSet,
    large: &LargeIcons,
) -> Line<'static> {
    let sandboxes = &teams.sandboxes;
    let sandbox_badge = row
        .agents
        .iter()
        .any(|i| sandboxes.contains_key(&unplaced[*i].pid))
        .then(|| Span::styled(format!("{} ", icons.get(Icon::Sandbox)), SANDBOX));
    let shares = share_spans(
        row.agents
            .iter()
            .filter_map(|i| sandboxes.get(&unplaced[*i].pid)),
        icons,
    );
    if row.kind == Kind::Session {
        // Members follow tab/pane order. Keep multiple agents in a pane stable
        // across process-table refreshes instead of grouping by provider/state.
        let mut spans = Vec::new();
        for &index in &row.members {
            let mut agents: Vec<_> = panes[index].agents.iter().collect();
            agents.sort_by_key(|agent| agent.pid);
            spans.extend(agents.into_iter().map(|agent| {
                let shown = teams.shown(agent);
                Span::styled(format!("{} ", shown.icon(icons)), shown.color())
            }));
        }
        spans.extend(
            row.agents
                .iter()
                .map(|i| state_span(&unplaced[*i], icons, teams, "")),
        );
        // The project runs agents in its sandbox; one that is not running says so.
        let container = (row.key != MASTER_GROUP)
            .then(|| teams.sandbox_project(&row.label))
            .flatten();
        spans.extend(sandbox_badge.or_else(|| {
            container.map(|_| Span::styled(format!("{} ", icons.get(Icon::Sandbox)), SANDBOX))
        }));
        if let Some(state) = container.and_then(|project| project.state_label()) {
            spans.push(Span::styled(format!("{state} "), MUTED));
        }
        spans.extend(shares);
        return Line::from(spans);
    }
    let mut spans = Vec::new();
    let providers = providers_of(row_agents(row, panes, unplaced).map(|a| a.provider.as_str()));
    for provider in &providers {
        let agents: Vec<_> = row_agents(row, panes, unplaced)
            .filter(|a| a.provider.as_str() == provider)
            .collect();
        spans.push(provider_span(provider, icons, large));
        spans.extend(sandbox_badge.clone());
        spans.extend(shares.iter().cloned());
        // A sandbox agent whose sandbox is down shows that, not its last state.
        let (down, agents): (Vec<_>, Vec<_>) = agents
            .into_iter()
            .partition(|a| sandboxes.get(&a.pid).and_then(sandbox_state).is_some());
        spans.extend(down.iter().map(|agent| state_span(agent, icons, teams, "")));
        for state in STATES {
            let count = agents.iter().filter(|a| teams.shown(a) == state).count();
            if count == 0 {
                continue;
            }
            let count = if count > 1 {
                format!(" {count}")
            } else {
                String::new()
            };
            spans.push(Span::styled(
                format!("{}{count} ", state.icon(icons)),
                state.color(),
            ));
        }
    }
    Line::from(spans)
}

pub(in crate::ui) fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect()
}

pub(in crate::ui) fn titles<'a>(
    agents: impl Iterator<Item = &'a vendetta_protocol::agent::Agent>,
) -> String {
    let mut seen = HashSet::new();
    agents
        .map(|a| a.title.as_str())
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// `text` in `columns`, ending in an ellipsis when cut.
pub(in crate::ui) fn fit(text: &str, columns: u16) -> String {
    crate::dialog::head(text, usize::from(columns))
}

impl App {
    pub(super) fn label_parts<'a>(&self, row: &Row, label: &'a str) -> (&'a str, &'a str, &'a str) {
        let mut places = Vec::new();
        if let Some(p) = row.pane.and_then(|index| self.panes.get(index)) {
            places.push(format!("{} / ", p.project()));
            if row.kind == Kind::Window {
                places.push(format!("{}: ", p.window_index));
            }
        }
        if let Some(&index) = row.agents.first() {
            places.push(format!(
                "{} / ",
                self.unplaced_project(&self.unplaced[index])
            ));
        }
        if row.archive.is_some()
            && let Some((index, _)) = label.split_once(": ")
            && index.chars().all(|ch| ch.is_ascii_digit())
        {
            places.push(format!("{index}: "));
        }
        let place = places
            .iter()
            .find(|place| label.starts_with(place.as_str()))
            .map_or(0, String::len);
        let (place, rest) = label.split_at(place);
        let active = format!(" {}", self.icons.get(Icon::Active));
        match rest.strip_suffix(active.as_str()) {
            Some(name) => (place, name, &rest[name.len()..]),
            None => (place, rest, ""),
        }
    }

    /// A row's `place`, `name`, and `tail` in `cells`, with its team's tags
    /// around the name: the name gives way before the tags, the tail before
    /// the name, and the place keeps at most half the row.
    pub(super) fn tagged(
        &self,
        (place, name, tail): (&str, &str, &str),
        manager: bool,
        member: Option<&str>,
        cells: usize,
        style: Style,
    ) -> Vec<Span<'static>> {
        let place = if team::width(place) > cells / 2 {
            team::head(place, cells / 2)
        } else {
            place.to_owned()
        };
        let rest = cells.saturating_sub(team::width(&place));
        let whole = team::fit(
            name,
            manager,
            self.icons.get(Icon::Manager),
            member,
            usize::MAX,
        );
        let tail_room = if whole.width() + team::width(tail) <= rest {
            team::width(tail)
        } else {
            team::width(tail).min(rest / 3)
        };
        let fitted = team::fit(
            name,
            manager,
            self.icons.get(Icon::Manager),
            member,
            rest - tail_room,
        );
        let tail = team::head(tail, rest.saturating_sub(fitted.width()));
        let mut spans = Vec::new();
        if !place.is_empty() {
            spans.push(Span::styled(place, style));
        }
        if !fitted.manager.is_empty() {
            spans.push(Span::styled(
                fitted.manager,
                Style::default().fg(MANAGER).bold(),
            ));
        }
        spans.push(Span::styled(fitted.name, style));
        if !fitted.member.is_empty() {
            spans.push(Span::styled(fitted.member, Style::default().fg(MEMBER)));
        }
        if !tail.is_empty() {
            spans.push(Span::styled(tail, style));
        }
        spans
    }

    /// The folder and branch of a row's one agent; none for a row of several.
    pub(super) fn row_folder_branch(&self, row: &Row) -> Option<(String, String)> {
        let mut agents = row_agents(row, &self.panes, &self.unplaced);
        let agent = agents.next()?;
        if agents.next().is_some() {
            return None;
        }
        Some((agent.cwd.clone(), self.teams.agent_branch(agent).to_owned()))
    }

    /// Whether a row's conversation, or any of a tab's, is in `set`: the
    /// muted, kept, or ephemeral ones.
    pub(super) fn row_in(&self, row: &Row, set: &HashSet<String>) -> bool {
        if let Some(entry) = row.archive.and_then(|index| self.history.get(index)) {
            return self.entry_in(entry, set);
        }
        if let Some(key) = row.key.strip_prefix(ENDED_ROW) {
            return set.contains(key);
        }
        row.kind != Kind::Session
            && row_agents(row, &self.panes, &self.unplaced)
                .any(|agent| self.teams.key(agent).is_some_and(|key| set.contains(key)))
    }

    pub(super) fn entry_in(
        &self,
        entry: &vendetta_protocol::history::Entry,
        set: &HashSet<String>,
    ) -> bool {
        set.contains(&self.conversation(entry))
    }

    /// When auto-delete deletes an exited conversation, as "deletes in 2d".
    pub(super) fn deletes_in(&self, entry: &vendetta_protocol::history::Entry) -> Option<String> {
        if !entry.exited {
            return None;
        }
        let at = *self.teams.deletes.get(&self.conversation(entry))?;
        Some(deletes_in(at, chrono::Utc::now().timestamp_millis()))
    }

    /// A live agent a Stop has not ended, as "stopping 0:07", or "force stop
    /// with S" once it may be.
    pub(super) fn stopping_for(&self, entry: &vendetta_protocol::history::Entry) -> Option<String> {
        if entry.exited {
            return None;
        }
        let at = *self.teams.stopping.get(&self.conversation(entry))?;
        let control =
            vendetta_kit::stop::stop_control(Some(at), chrono::Utc::now().timestamp_millis());
        Some(match control.action.as_deref() {
            Some("force_stop") => format!(
                "did not stop: {} force stops",
                self.config.keys.label(Action::Stop)
            ),
            _ => control.label.to_lowercase(),
        })
    }

    /// A live agent on an older harness build than a launch starts now, as
    /// "Claude 2.1.330 · update available".
    pub(super) fn update_for(&self, entry: &vendetta_protocol::history::Entry) -> Option<String> {
        if entry.exited {
            return None;
        }
        self.update_label(&self.conversation(entry), &entry.provider)
    }

    /// The conversation `key`'s update label, while its agent runs an older build.
    pub(super) fn update_label(&self, key: &str, provider: &str) -> Option<String> {
        let build = self.teams.builds.get(key)?;
        Some(vendetta_kit::restart::update_label(
            &crate::harnesses::name(provider),
            build.running.as_deref(),
        ))
    }

    /// The selection's update label: one live agent on an older build.
    pub(super) fn selected_update(&self) -> Option<String> {
        match self.selected_team_agents().as_slice() {
            [agent] => self.update_label(&agent.key, &agent.provider),
            _ => None,
        }
    }

    /// How long a live agent's status has gone unreported, as "status stale
    /// for 3h".
    pub(super) fn stale_for(&self, entry: &vendetta_protocol::history::Entry) -> Option<String> {
        if entry.exited {
            return None;
        }
        let at = *self.teams.stale.get(&self.conversation(entry))?;
        let words = vendetta_kit::words::stale_for(at, chrono::Utc::now().timestamp_millis());
        Some(words.replacen("Status", "status", 1))
    }
}
