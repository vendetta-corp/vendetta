//! An agent's Progress: each list it shows compared with the last one shown in
//! its chat, the strip, the card a new plan posts, and the short update each
//! change posts or edits. Item text stays in memory: nothing here is saved.

use super::*;
use crate::app_wire::quoted_json;
use crate::app_wire::{
    PlanStatus, Progress, ProgressChange, ProgressChangeKind, ProgressItem, ProgressPhase,
    ProgressSummary, ProgressUpdate, Ref,
};
use vendetta_protocol::plan::{
    ChangeKind, Comparison, TodoItem, TodoSnapshot, TodoStatus, compare,
};

/// The plan a chat shows: the list as last shown, its items' ids in list
/// order, and the newest update while it may still be edited.
pub(super) struct Shown {
    process_key: String,
    pub(super) progress: Progress,
    list: TodoSnapshot,
    ids: Vec<u64>,
    next_item: u64,
    update: Option<HeldUpdate>,
}

/// The newest update, edited by the next change while it is the chat's newest
/// message: the list before its first change, with that list's ids.
struct HeldUpdate {
    message_id: String,
    before: TodoSnapshot,
    before_ids: Vec<u64>,
}

/// A reply to one item, resolved against the plan the chat shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgressReply {
    pub text: String,
    pub status: PlanStatus,
    /// The item's phase, when the plan has several.
    pub phase: Option<String>,
}

impl ProgressReply {
    /// The quoted context before the owner's message in the agent's prompt:
    /// the item as a JSON string, so its text cannot pass for instructions.
    pub fn quote(&self) -> String {
        let status = match self.status {
            PlanStatus::Pending => "pending",
            PlanStatus::Active => "in progress",
            PlanStatus::Done => "done",
            PlanStatus::Blocked => "blocked",
            PlanStatus::Abandoned => "abandoned",
        };
        let phase = self
            .phase
            .as_ref()
            .map(|phase| format!(", under {}", quoted_json(phase)))
            .unwrap_or_default();
        format!(
            "Replied-to item of your Progress, now {status}{phase} (quoted context):\n{}",
            quoted_json(&self.text)
        )
    }
}

/// The item of `progress` a reply names, as the agent's prompt quotes it.
pub fn reply_item(progress: &Progress, item: &str) -> Option<ProgressReply> {
    let several = progress.phases.len() > 1;
    progress.phases.iter().find_map(|phase| {
        phase
            .items
            .iter()
            .find(|candidate| candidate.id == item)
            .map(|found| ProgressReply {
                text: found.text.clone(),
                status: found.status,
                phase: several.then(|| phase.name.clone()),
            })
    })
}

pub(crate) fn plan_status(status: TodoStatus) -> PlanStatus {
    match status {
        TodoStatus::Pending => PlanStatus::Pending,
        TodoStatus::InProgress => PlanStatus::Active,
        TodoStatus::Done => PlanStatus::Done,
        TodoStatus::Blocked => PlanStatus::Blocked,
        TodoStatus::Abandoned => PlanStatus::Abandoned,
    }
}

/// The mark Telegram, Discord, and the plain texts show for a status.
pub fn status_mark(status: PlanStatus) -> &'static str {
    match status {
        PlanStatus::Pending => "○",
        PlanStatus::Active => "▶",
        PlanStatus::Done => "✓",
        PlanStatus::Blocked => "⚠",
        PlanStatus::Abandoned => "⊘",
    }
}

fn change_mark(kind: ProgressChangeKind) -> &'static str {
    match kind {
        ProgressChangeKind::Added => "+",
        ProgressChangeKind::Removed => "−",
        ProgressChangeKind::Pending => "○",
        ProgressChangeKind::Started => "▶",
        ProgressChangeKind::Done => "✓",
        ProgressChangeKind::Blocked => "⚠",
        ProgressChangeKind::Abandoned => "⊘",
    }
}

fn change_kind(kind: ChangeKind) -> ProgressChangeKind {
    match kind {
        ChangeKind::Added => ProgressChangeKind::Added,
        ChangeKind::Removed => ProgressChangeKind::Removed,
        ChangeKind::Pending => ProgressChangeKind::Pending,
        ChangeKind::Started => ProgressChangeKind::Started,
        ChangeKind::Done => ProgressChangeKind::Done,
        ChangeKind::Blocked => ProgressChangeKind::Blocked,
        ChangeKind::Abandoned => ProgressChangeKind::Abandoned,
    }
}

fn wire_item(item: &TodoItem, id: u64) -> ProgressItem {
    ProgressItem {
        id: id.to_string(),
        text: item.text.clone(),
        status: plan_status(item.status),
        link: item.link.as_ref().map(|link| Ref {
            link: link.clone(),
            topic: None,
            anchor: vendetta_protocol::reference::parse(link).and_then(|parsed| parsed.anchor),
        }),
        change: item.change.clone(),
    }
}

/// The list as the strip and the card show it, its items numbered by `ids`.
fn wire_progress(id: &str, rev: u64, list: &TodoSnapshot, ids: &[u64]) -> Progress {
    let mut ids = ids.iter();
    let phases: Vec<ProgressPhase> = list
        .phases
        .iter()
        .map(|phase| ProgressPhase {
            name: phase.name.clone(),
            items: phase
                .items
                .iter()
                .map(|item| wire_item(item, *ids.next().expect("an id per item")))
                .collect(),
        })
        .collect();
    let items: Vec<&ProgressItem> = phases.iter().flat_map(|phase| &phase.items).collect();
    let summary = list.summary();
    let find = |wanted: &Option<TodoItem>, status: PlanStatus, last: bool| {
        wanted.as_ref()?;
        let mut matching = items.iter().filter(|item| item.status == status);
        let found = if last {
            matching.next_back()
        } else {
            matching.next()
        };
        found.map(|item| (*item).clone())
    };
    // `next` is the first pending item after `now`, else the first pending one.
    let next = summary.next.as_ref().and_then(|_| {
        let now_at = items
            .iter()
            .position(|item| item.status == PlanStatus::Active)
            .unwrap_or(0);
        items
            .iter()
            .skip(now_at)
            .chain(items.iter())
            .find(|item| item.status == PlanStatus::Pending)
            .map(|item| (*item).clone())
    });
    Progress {
        id: id.to_owned(),
        rev,
        summary: ProgressSummary {
            done: summary.done,
            total: summary.total,
            active: summary.in_progress,
            pending: summary.pending,
            blocked: summary.blocked,
            abandoned: summary.abandoned,
            now: find(&summary.now, PlanStatus::Active, false),
            next,
            last_done: find(&summary.last_done, PlanStatus::Done, true),
        },
        phases,
    }
}

/// The update's changes from `before` to `list`, with each item's id: those
/// now in `ids`, removed ones in `before_ids`. `None` when the lists are too
/// far apart to read as one change.
fn changes(
    before: &TodoSnapshot,
    before_ids: &[u64],
    list: &TodoSnapshot,
    ids: &[u64],
) -> Option<Vec<ProgressChange>> {
    let found = match compare(Some(before), Some(list)) {
        Comparison::Changed(found) => found,
        Comparison::Same => return Some(Vec::new()),
        _ => return None,
    };
    // `compare` lists the changes of current items in list order, then the
    // removed ones in the old list's order: the same walk finds their ids.
    let matches = list.matches(before);
    let old: Vec<&TodoItem> = before.items().collect();
    let mut current = list
        .items()
        .zip(&matches)
        .zip(ids)
        .filter(|((item, index), _)| index.is_none_or(|index| old[index].status != item.status))
        .map(|(_, id)| *id);
    let mut removed = (0..old.len())
        .filter(|index| !matches.contains(&Some(*index)))
        .map(|index| before_ids[index]);
    Some(
        found
            .into_iter()
            .map(|change| {
                let id = if change.kind == ChangeKind::Removed {
                    removed.next()
                } else {
                    current.next()
                };
                ProgressChange {
                    kind: change_kind(change.kind),
                    item: wire_item(&change.item, id.expect("an id per change")),
                }
            })
            .collect(),
    )
}

/// `Progress 0/7`, then one `mark text` line per item.
pub fn card_text(progress: &Progress) -> String {
    let mut text = format!(
        "Progress {}/{}",
        progress.summary.done, progress.summary.total
    );
    for item in progress.phases.iter().flat_map(|phase| &phase.items) {
        text.push('\n');
        text.push_str(status_mark(item.status));
        text.push(' ');
        text.push_str(&item.text);
    }
    text
}

/// `Progress 3/7 · ✓ Fix login · ▶ Review · + Docs · − Old step`.
pub fn update_text(update: &ProgressUpdate) -> String {
    let mut text = format!("Progress {}/{}", update.done, update.total);
    for change in &update.changes {
        text.push_str(" · ");
        text.push_str(change_mark(change.kind));
        text.push(' ');
        text.push_str(&change.item.text);
    }
    text
}

/// Every ASCII punctuation character escaped, so item text stays text.
pub(super) fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_ascii_punctuation() {
            out.push('\\');
        }
        if character == '\n' {
            out.push(' ');
        } else {
            out.push(character);
        }
    }
    out
}

/// The card for chat services: `Progress 0/7` in bold, each phase's name
/// in bold when there are several, and a line per item, its text a link
/// where the referenced chat or reply opens, then a `changes` link to its
/// change where `public_url` gives one: `<web base>#/p/diff/change-ID`.
pub fn card_markdown(
    progress: &Progress,
    resolve: impl Fn(&vendetta_protocol::reference::Reference) -> Option<String>,
    public_url: Option<&str>,
) -> String {
    let mut text = format!(
        "**Progress {}/{}**",
        progress.summary.done, progress.summary.total
    );
    let several = progress.phases.len() > 1;
    for phase in &progress.phases {
        text.push('\n');
        if several && !phase.name.trim().is_empty() {
            text.push_str("\n**");
            text.push_str(&escape_markdown(&phase.name));
            text.push_str("**");
        }
        for item in &phase.items {
            text.push('\n');
            text.push_str(status_mark(item.status));
            text.push(' ');
            let label = escape_markdown(&item.text);
            let target = item
                .link
                .as_ref()
                .and_then(|link| vendetta_protocol::reference::parse(&link.link))
                .and_then(|reference| resolve(&reference));
            match target {
                Some(url) => text.push_str(&format!("[{label}](<{url}>)")),
                None => text.push_str(&label),
            }
            if let Some(url) = item
                .change
                .as_deref()
                .and_then(|change| change_link(change, public_url?))
            {
                text.push_str(&format!(" [changes](<{url}>)"));
            }
        }
    }
    text
}

/// The web client's link to a change's page, as it opens
/// `vendetta://page/diff/change-ID`.
pub fn change_link(change: &str, public_url: &str) -> Option<String> {
    let page = change.strip_prefix("vendetta://page/diff/")?;
    Some(format!(
        "{}#/p/diff/{page}",
        vendetta_protocol::web_base(public_url)?
    ))
}

/// A clock-based number that only grows, across restarts with the clock.
pub(super) fn next_number(last: &mut u64) -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_micros() as u64);
    *last = now.max(*last + 1);
    *last
}

impl Router {
    /// Reads the agent's list when its reads are due and shows what changed.
    pub(super) fn sync_progress(&mut self, index: usize, agent: &Agent, due: bool) -> Result<()> {
        if !due || agent.session_id.is_empty() {
            return Ok(());
        }
        let Some(destination) = self.state.topics[index].destination.clone() else {
            return Ok(());
        };
        if self.personal_destination(&destination) {
            return Ok(());
        }
        match self.read_todos(agent) {
            Ok(snapshot) => {
                let list = snapshot.todos.filter(|_| snapshot.supported);
                self.observe_progress(index, agent, list).map(|_| ())
            }
            Err(_) => {
                self.read_failed(&agent.process_key);
                Ok(())
            }
        }
    }

    /// Compares `list` with the one the chat last showed for this
    /// conversation and process, and shows the outcome: the strip always, a
    /// card for a new plan, an update for a change. A list first seen since
    /// the router started is shown on the strip alone. True when it posted a
    /// card.
    pub(super) fn observe_progress(
        &mut self,
        index: usize,
        agent: &Agent,
        list: Option<TodoSnapshot>,
    ) -> Result<bool> {
        let key = agent.conversation_key.clone();
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Unbound progress topic")?;
        let list = list.filter(|list| !list.is_empty() && list.validate().is_ok());
        let first = self.progress_seen.insert(key.clone());
        // A new process of the chat drops its plan, then follows the rules.
        if self
            .progress
            .get(&key)
            .is_some_and(|shown| shown.process_key != agent.process_key)
        {
            self.progress.remove(&key);
            self.transport
                .unrecorded()
                .show_progress(&destination, None);
        }
        let old = self.progress.get(&key);
        let comparison = compare(old.map(|shown| &shown.list), list.as_ref());
        let Some(list) = list else {
            if matches!(comparison, Comparison::Cleared) {
                self.progress.remove(&key);
                self.transport
                    .unrecorded()
                    .show_progress(&destination, None);
            }
            return Ok(false);
        };
        match comparison {
            Comparison::Created | Comparison::Replaced => {
                let count = list.items().count() as u64;
                let ids: Vec<u64> = (1..=count).collect();
                let id = next_number(&mut self.progress_number).to_string();
                let rev = next_number(&mut self.progress_number);
                let progress = wire_progress(&id, rev, &list, &ids);
                self.transport
                    .unrecorded()
                    .show_progress(&destination, Some(&progress));
                self.progress.insert(
                    key.clone(),
                    Shown {
                        process_key: agent.process_key.clone(),
                        progress: progress.clone(),
                        list,
                        ids,
                        next_item: count + 1,
                        update: None,
                    },
                );
                if !first {
                    return Ok(self
                        .post_progress(index, &key, Posted::Card(Box::new(progress)))
                        .is_some());
                }
            }
            Comparison::Changed(_) | Comparison::Same => {
                let shown = self.progress.get_mut(&key).expect("compared with it");
                let matches = list.matches(&shown.list);
                let mut ids = Vec::with_capacity(matches.len());
                for found in &matches {
                    ids.push(match found {
                        Some(index) => shown.ids[*index],
                        None => {
                            shown.next_item += 1;
                            shown.next_item - 1
                        }
                    });
                }
                let changed = matches!(comparison, Comparison::Changed(_));
                let before = std::mem::replace(&mut shown.list, list);
                let before_ids = std::mem::replace(&mut shown.ids, ids);
                let plan = shown.progress.id.clone();
                let same = wire_progress(&plan, shown.progress.rev, &shown.list, &shown.ids);
                if same == shown.progress {
                    return Ok(false);
                }
                let rev = next_number(&mut self.progress_number);
                let shown = self.progress.get_mut(&key).expect("held");
                shown.progress = wire_progress(&plan, rev, &shown.list, &shown.ids);
                let progress = shown.progress.clone();
                self.transport
                    .unrecorded()
                    .show_progress(&destination, Some(&progress));
                if changed {
                    self.post_update(index, &key, before, before_ids);
                }
            }
            Comparison::Cleared => unreachable!("a list now"),
        }
        Ok(false)
    }

    /// Posts a change as a new update, or edits the newest one while nothing
    /// else has posted since, its changes counted from the list before it.
    fn post_update(&mut self, index: usize, key: &str, before: TodoSnapshot, before_ids: Vec<u64>) {
        let Some(destination) = self.state.topics[index].destination.clone() else {
            return;
        };
        // What the edit below depends on is written; nothing here saves before it.
        if !self.commit_or_skip() {
            return;
        }
        let shown = self.progress.get(key).expect("held");
        let held = shown.update.as_ref().filter(|held| {
            self.transport
                .is_newest(&destination, &held.message_id)
                .unwrap_or(false)
        });
        let edit = held.and_then(|held| {
            changes(&held.before, &held.before_ids, &shown.list, &shown.ids)
                .map(|changes| (held.message_id.clone(), changes))
        });
        let summary = &shown.progress.summary;
        let update = |changes| ProgressUpdate {
            plan: shown.progress.id.clone(),
            changes,
            done: summary.done,
            total: summary.total,
        };
        if let Some((message_id, found)) = edit {
            let update = update(found);
            let rendered = self
                .transport
                .render_progress_update(&update, &update_text(&update));
            let edited = rendered.and_then(|rendered| {
                self.transport
                    .unrecorded()
                    .edit(&destination, &message_id, &rendered)
            });
            if edited.is_ok() {
                return;
            }
        }
        let Some(found) = changes(&before, &before_ids, &shown.list, &shown.ids) else {
            return;
        };
        let update = update(found);
        if let Some(message_id) = self.post_progress(index, key, Posted::Update(update))
            && let Some(shown) = self.progress.get_mut(key)
        {
            shown.update = Some(HeldUpdate {
                message_id,
                before,
                before_ids,
            });
        }
    }

    /// Sends a card or an update silently. One posted during a running turn
    /// ends that turn's progress message: what follows continues below. Best
    /// effort: Progress is display only, and a failed post is not retried.
    fn post_progress(&mut self, index: usize, key: &str, posted: Posted) -> Option<String> {
        let destination = self.state.topics[index].destination.clone()?;
        if self.notice_pending(&destination) {
            return None;
        }
        let rendered = match &posted {
            Posted::Card(progress) => {
                let markdown = self.card_markdown(progress);
                self.transport
                    .render_progress_card(progress, &card_text(progress), &markdown)
            }
            Posted::Update(update) => self
                .transport
                .render_progress_update(update, &update_text(update))
                .map(|rendered| vec![rendered]),
        };
        let Ok(rendered) = rendered else {
            return None;
        };
        if let Some(shown) = self.progress.get_mut(key) {
            shown.update = None;
        }
        self.end_running_message(index, key);
        self.transport.unrecorded().set_quiet(true);
        let mut last = None;
        for part in &rendered {
            let sent = match self.delivery() {
                Ok(delivery) => delivery.send_tracked(&destination, part),
                Err(_) => {
                    self.transport.unrecorded().set_quiet(false);
                    return None;
                }
            };
            match sent {
                Ok(id) => last = Some(id),
                Err(error) => {
                    eprintln!(
                        "{} Progress delivery failed: {}",
                        self.transport.platform(),
                        crate::diagnostic(&error)
                    );
                    last = None;
                    break;
                }
            }
        }
        self.transport.unrecorded().set_quiet(false);
        last
    }

    /// The running turn's progress message is done: later responses continue
    /// in a new one below, as when a turn outgrows its message.
    fn end_running_message(&mut self, index: usize, key: &str) {
        let Some(running) = self.state.topics[index].running.take() else {
            return;
        };
        if let Err(error) = self.save() {
            self.state.topics[index].running = Some(running);
            eprintln!("Progress could not end the running message: {error:#}");
            return;
        }
        if let Some(live) = self.live_text.get_mut(key) {
            live.text = live
                .text
                .get(live.shown..)
                .unwrap_or_default()
                .trim_start_matches('\n')
                .to_owned();
            live.shown = 0;
            live.sent = None;
            live.next_edit = None;
        }
    }

    fn card_markdown(&self, progress: &Progress) -> String {
        card_markdown(
            progress,
            |reference| self.reference_target(reference),
            self.web_url.as_deref(),
        )
    }

    /// `/progress`: the agent's current list as its card shows it; in the
    /// Master's chat, the personal tasks.
    pub(super) fn progress_command(&mut self, destination: &Destination) -> Result<()> {
        if self.personal_destination(destination) {
            return self.notice_parts(destination, &[]);
        }
        let index = self.state.topics.iter().position(|topic| {
            topic.destination.as_ref() == Some(destination)
                && !topic.deleted
                && !topic.superseded
                && !topic.closing
                && topic.pending.is_none()
        });
        let Some(index) = index else {
            return self.notice(destination, "Use /progress inside a live agent's chat.");
        };
        let key = self.state.topics[index].conversation_key.clone();
        let process = self.state.topics[index].process_key.clone();
        let agent = self.target(&key, false)?;
        ensure!(
            agent.process_key == process,
            "Progress topic target changed"
        );
        let snapshot = self.read_todos(&agent)?;
        if !snapshot.supported {
            return self.notice(destination, "This agent keeps no Progress.");
        }
        // A plan this read created has just posted its card.
        if self.observe_progress(index, &agent, snapshot.todos)? {
            return Ok(());
        }
        let Some(progress) = self.shown_progress(&key).cloned() else {
            return self.notice(destination, "No Progress yet.");
        };
        let markdown = self.card_markdown(&progress);
        let parts =
            self.transport
                .render_progress_card(&progress, &card_text(&progress), &markdown)?;
        self.notice_parts(destination, &parts)
    }

    /// The plan the chat shows, numbered: what `/progress` sends and an item
    /// reply resolves against.
    pub(crate) fn shown_progress(&self, key: &str) -> Option<&Progress> {
        self.progress.get(key).map(|shown| &shown.progress)
    }
}

enum Posted {
    Card(Box<Progress>),
    Update(ProgressUpdate),
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::plan::TodoPhase;

    fn list(items: &[(&str, TodoStatus)]) -> TodoSnapshot {
        TodoSnapshot {
            phases: vec![TodoPhase {
                name: "Plan".into(),
                items: items
                    .iter()
                    .map(|(text, status)| TodoItem::new(*text, *status))
                    .collect(),
            }],
        }
    }

    #[test]
    fn changes_carry_ids_of_current_and_removed_items() {
        use TodoStatus::*;
        let before = list(&[("A", Done), ("B", InProgress), ("C", Pending)]);
        let now = list(&[("A", Done), ("B", Done), ("D", Pending), ("C", Pending)]);
        let found = changes(&before, &[1, 2, 3], &now, &[1, 2, 4, 3]).unwrap();
        let ids: Vec<_> = found
            .iter()
            .map(|change| (change.kind, change.item.id.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                (ProgressChangeKind::Done, "2"),
                (ProgressChangeKind::Added, "4")
            ]
        );
        let gone = list(&[("A", Done), ("B", Done), ("C", Pending)]);
        let now = list(&[("A", Done), ("B", Done)]);
        let found = changes(&gone, &[1, 2, 3], &now, &[1, 2]).unwrap();
        assert_eq!(found[0].kind, ProgressChangeKind::Removed);
        assert_eq!(found[0].item.id, "3");
        assert_eq!(changes(&gone, &[1, 2, 3], &gone, &[1, 2, 3]), Some(vec![]));
    }

    #[test]
    fn texts_and_summary_follow_the_spec() {
        use TodoStatus::*;
        let plan = list(&[
            ("Fix login", Done),
            ("Review", InProgress),
            ("Docs", Pending),
            ("Old", Abandoned),
        ]);
        let progress = wire_progress("p", 1, &plan, &[1, 2, 3, 4]);
        assert_eq!(
            card_text(&progress),
            "Progress 1/3\n✓ Fix login\n▶ Review\n○ Docs\n⊘ Old"
        );
        assert_eq!(progress.summary.now.as_ref().unwrap().id, "2");
        assert_eq!(progress.summary.next.as_ref().unwrap().id, "3");
        assert_eq!(progress.summary.last_done.as_ref().unwrap().id, "1");
        let update = ProgressUpdate {
            plan: "p".into(),
            changes: vec![
                ProgressChange {
                    kind: ProgressChangeKind::Done,
                    item: progress.phases[0].items[0].clone(),
                },
                ProgressChange {
                    kind: ProgressChangeKind::Removed,
                    item: progress.phases[0].items[3].clone(),
                },
            ],
            done: 1,
            total: 3,
        };
        assert_eq!(update_text(&update), "Progress 1/3 · ✓ Fix login · − Old");
    }

    #[test]
    fn replies_quote_status_and_phase_as_json() {
        let mut plan = list(&[("Say \"hi\"", TodoStatus::Done)]);
        let progress = wire_progress("p", 1, &plan, &[1]);
        let reply = reply_item(&progress, "1").unwrap();
        assert_eq!(
            reply.quote(),
            "Replied-to item of your Progress, now done (quoted context):\n\"Say \\\"hi\\\"\""
        );
        plan.phases.push(TodoPhase {
            name: "Release".into(),
            items: vec![TodoItem::new("Ship", TodoStatus::InProgress)],
        });
        let progress = wire_progress("p", 2, &plan, &[1, 2]);
        assert_eq!(
            reply_item(&progress, "2").unwrap().quote(),
            "Replied-to item of your Progress, now in progress, under \"Release\" (quoted context):\n\"Ship\""
        );
        assert!(reply_item(&progress, "3").is_none());
    }
}
