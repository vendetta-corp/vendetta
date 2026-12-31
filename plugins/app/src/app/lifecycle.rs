//! Snooze and Settle (docs/app-protocol.md, Chat lifecycle): the owner's
//! own, kept here so every device shows the same. A snoozed chat wakes when
//! its time comes or early on a question, an approval, an error or a new
//! reply; a settled one is brought back by any new event. Only times and
//! reasons are saved, never content.
use super::*;
use std::thread;

/// The longest a chat may be snoozed.
const MAX_SNOOZE_MS: i64 = 366 * 24 * 60 * 60 * 1000;
/// How coarsely a chat's last activity is saved, so a busy chat does not write every second.
const ACTIVE_GRAIN_MS: i64 = 10 * 60 * 1000;
/// How often the sweep looks at every chat.
#[cfg(not(test))]
const SWEEP_EVERY: Duration = Duration::from_secs(1);
#[cfg(test)]
const SWEEP_EVERY: Duration = Duration::ZERO;

/// What the sweep saw of a chat last, to tell what is new.
#[derive(Clone, Debug)]
pub(super) struct Seen {
    state: TopicState,
    /// The newest agent reply, owner prompt or question: a new one is an event.
    event: Option<String>,
    /// The newest agent reply alone: a new one wakes a snooze.
    reply: Option<String>,
    /// Unread messages, counted from the saved list.
    unread: bool,
    /// Since when (wall clock) nothing of the above changed; after a restart,
    /// from the newest message or the last manual wake.
    since_ms: i64,
}

/// Why the owner's list holds a chat back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Away {
    Snoozed,
    Settled,
}

/// The states that ask for the owner, or report an error.
fn calls_owner(state: TopicState) -> bool {
    matches!(
        state,
        TopicState::Question | TopicState::Approval | TopicState::Limited
    )
}

/// The states a new turn or question moves a chat into.
fn is_activity(state: TopicState) -> bool {
    calls_owner(state) || matches!(state, TopicState::Running | TopicState::Starting)
}

impl State {
    /// `[plugins.app] settle_after`, in milliseconds; none leaves idle chats alone.
    pub(crate) fn set_settle_after(&mut self, ms: Option<i64>) {
        self.settle_after_ms = ms;
    }

    /// Whether the owner put a chat away: snoozed until later, or settled; the Master never is.
    pub(crate) fn put_away(&self, topic: &str, now_ms: i64) -> Option<Away> {
        let meta = self.topic(topic)?;
        if self.has_master && self.masters.contains(topic) {
            None
        } else if meta.settled.is_some() {
            Some(Away::Settled)
        } else {
            meta.snoozed_until_ms
                .filter(|until| *until > now_ms)
                .map(|_| Away::Snoozed)
        }
    }

    /// Every conversation whose chat the owner put away, by its key. Until the router first reports
    /// its chats, as after a restart, `saved` names each conversation's.
    pub(crate) fn chats_put_away(
        &self,
        saved: &HashMap<String, String>,
        now_ms: i64,
    ) -> HashMap<String, Away> {
        let away = |topic, key: &String| Some((key.clone(), self.put_away(topic, now_ms)?));
        if self.conversation_keys.is_empty() {
            return saved
                .iter()
                .filter_map(|(key, topic)| away(topic, key))
                .collect();
        }
        let bound = self.conversation_keys.iter();
        bound.filter_map(|(topic, key)| away(topic, key)).collect()
    }

    /// Counts a change of [`Self::put_away_changes`] and tells who waits for one.
    pub(super) fn put_away_changed(&mut self) {
        self.put_away_changes += 1;
        self.put_away_told.wake();
    }

    /// Goes up each time a chat is put away or comes back, or a conversation gets another chat.
    pub(crate) fn put_away_changes(&self) -> u64 {
        self.put_away_changes
    }

    fn lifecycle_meta(&mut self, topic: &str) -> Result<&mut TopicMeta> {
        let master = self.has_master && self.masters.contains(topic);
        ensure!(!master, "The Master stays in view");
        self.persisted
            .topics
            .get_mut(topic)
            .filter(|meta| !meta.deleted)
            .context("Unknown or deleted app topic")
    }

    /// Saves and announces what `change` did to a chat; puts it back when the
    /// save fails.
    fn lifecycle_change(&mut self, topic: &str, change: impl FnOnce(&mut TopicMeta)) -> Result<()> {
        let meta = self.lifecycle_meta(topic)?;
        let before = (
            meta.snoozed_until_ms,
            meta.settled,
            meta.pr_settled.clone(),
            meta.woke_at_ms,
        );
        change(meta);
        if (
            meta.snoozed_until_ms,
            meta.settled,
            meta.pr_settled.clone(),
            meta.woke_at_ms,
        ) == before
        {
            return Ok(());
        }
        let shown = meta.clone();
        if let Err(error) = self.save() {
            let meta = self.persisted.topics.get_mut(topic).expect("checked");
            (
                meta.snoozed_until_ms,
                meta.settled,
                meta.pr_settled,
                meta.woke_at_ms,
            ) = before;
            return Err(error);
        }
        self.put_away_changed();
        self.emit_topic(&shown);
        Ok(())
    }

    /// Snoozes a chat until `until_ms`, which must lie ahead and within a year.
    /// A settled chat is no longer settled.
    pub(crate) fn snooze(&mut self, topic: &str, until_ms: i64, now_ms: i64) -> Result<()> {
        ensure!(until_ms > now_ms, "Pick a time ahead");
        ensure!(
            until_ms <= now_ms + MAX_SNOOZE_MS,
            "A chat is snoozed for a year at most"
        );
        self.lifecycle_change(topic, |meta| {
            meta.snoozed_until_ms = Some(until_ms);
            meta.settled = None;
        })?;
        self.observe_lifecycle(topic, now_ms);
        Ok(())
    }

    /// Wakes a chat; its idle time counts from `now_ms`.
    pub(crate) fn unsnooze(&mut self, topic: &str, now_ms: i64) -> Result<()> {
        self.lifecycle_change(topic, |meta| {
            meta.snoozed_until_ms = None;
            meta.woke_at_ms = Some(now_ms);
        })?;
        self.observe_lifecycle(topic, now_ms);
        Ok(())
    }

    /// Settles a chat: done with it. It is no longer snoozed.
    pub(crate) fn settle(&mut self, topic: &str, why: wire::SettledWhy, now_ms: i64) -> Result<()> {
        self.lifecycle_change(topic, |meta| {
            meta.settled = Some(wire::Settled { at_ms: now_ms, why });
            meta.snoozed_until_ms = None;
        })?;
        self.observe_lifecycle(topic, now_ms);
        Ok(())
    }

    /// Settles a chat whose pull request merged or closed, once for each
    /// pull request and state: after a new event brings it back, it stays.
    fn settle_for_pull(&mut self, topic: &str, pull: wire::TopicPull, now_ms: i64) -> Result<()> {
        let why = match pull.state {
            wire::PullState::Merged => wire::SettledWhy::PrMerged,
            wire::PullState::Closed => wire::SettledWhy::PrClosed,
            wire::PullState::Open => return Ok(()),
        };
        let key = format!("{}:{:?}", pull.number, pull.state);
        self.lifecycle_change(topic, |meta| {
            meta.settled = Some(wire::Settled { at_ms: now_ms, why });
            meta.snoozed_until_ms = None;
            meta.pr_settled = Some(key);
        })?;
        self.observe_lifecycle(topic, now_ms);
        Ok(())
    }

    /// The change totals and pull requests the `diff` plugin reports, by
    /// conversation key; each chat whose own changed gets its `topic` event.
    pub(crate) fn set_git(&mut self, by_key: HashMap<String, wire::TopicGit>) -> bool {
        let now: HashMap<String, wire::TopicGit> = self
            .conversation_keys
            .iter()
            .filter_map(|(topic, key)| Some((topic.clone(), *by_key.get(key)?)))
            .collect();
        let changed: std::collections::BTreeSet<String> = self
            .git
            .keys()
            .chain(now.keys())
            .filter(|topic| self.git.get(*topic) != now.get(*topic))
            .cloned()
            .collect();
        self.git = now;
        for topic in &changed {
            if let Some(meta) = self.topic(topic).cloned() {
                self.emit_topic(&meta);
            }
        }
        !changed.is_empty()
    }

    /// Brings a settled chat back; its idle time counts from `now_ms`.
    pub(crate) fn unsettle(&mut self, topic: &str, now_ms: i64) -> Result<()> {
        self.lifecycle_change(topic, |meta| {
            meta.settled = None;
            meta.woke_at_ms = Some(now_ms);
        })?;
        self.observe_lifecycle(topic, now_ms);
        Ok(())
    }

    /// Saves that a chat did something, to within `ACTIVE_GRAIN_MS`.
    fn touch_active(&mut self, topic: &str, now_ms: i64) {
        let Some(meta) = self.persisted.topics.get_mut(topic) else {
            return;
        };
        if meta
            .last_active_ms
            .is_some_and(|at| now_ms.saturating_sub(at) < ACTIVE_GRAIN_MS)
        {
            return;
        }
        meta.last_active_ms = Some(now_ms);
        if let Err(error) = self.save() {
            eprintln!("app: chat activity not saved: {error:#}");
        }
    }

    /// Notes what a chat shows now, so only what comes after counts as new.
    fn observe_lifecycle(&mut self, topic: &str, now_ms: i64) {
        if let Some(seen) = self.seen_now(topic, None, now_ms) {
            self.life.insert(topic.to_owned(), seen);
        }
    }

    fn seen_now(&self, topic: &str, before: Option<&Seen>, now_ms: i64) -> Option<Seen> {
        let meta = self.topic(topic)?;
        let state = self.topic_state(meta);
        let (mut event, mut reply) = (None, None);
        // Without a look before, the idle time starts at the last thing saved.
        let mut baseline = meta
            .created_ms
            .max(meta.woke_at_ms.unwrap_or(0))
            .max(meta.last_active_ms.unwrap_or(0));
        if let Some(messages) = self.messages.get(&Some(topic.to_owned())) {
            if let Some(last) = messages.iter().map(|message| message.ts).max() {
                baseline = baseline.max(last);
            }
            for message in messages.iter().rev() {
                let is_reply = reads::counts_unread(message);
                if reply.is_none() && is_reply {
                    reply = Some(message.id.clone());
                }
                if event.is_none() && (is_reply || message.from == Sender::Owner) {
                    event = Some(message.id.clone());
                }
                if reply.is_some() && event.is_some() {
                    break;
                }
            }
        }
        if let Some(seen) = self.group_seen(topic) {
            (event, reply) = seen;
        }
        let unread = meta.unread.iter().any(|id| *id > meta.read);
        let same = before.is_some_and(|b| {
            b.state == state && b.event == event && b.reply == reply && b.unread == unread
        });
        Some(Seen {
            state,
            event,
            reply,
            unread,
            since_ms: match before {
                Some(b) if same => b.since_ms,
                Some(_) => now_ms,
                None => baseline.min(now_ms),
            },
        })
    }

    /// Wakes and unsettles what the owner's chats did since the last look,
    /// and settles what finished or sat idle: the clock's and the events'
    /// rules together. Looks at every chat once a second at most.
    pub(crate) fn lifecycle_sweep(&mut self, now_ms: i64) {
        if self.life_swept.is_some_and(|at| at.elapsed() < SWEEP_EVERY) {
            return;
        }
        self.life_swept = Some(Instant::now());
        let topics: Vec<String> = self
            .persisted
            .topics
            .values()
            .filter(|meta| !meta.deleted && meta.start.is_none())
            .map(|meta| meta.id.clone())
            .collect();
        self.life.retain(|topic, _| topics.contains(topic));
        for topic in topics {
            let Some(meta) = self.topic(&topic) else {
                continue;
            };
            let (snoozed, settled) = (meta.snoozed_until_ms, meta.settled.is_some());
            let previous = self.life.get(&topic).cloned();
            let Some(seen) = self.seen_now(&topic, previous.as_ref(), now_ms) else {
                continue;
            };
            let master = self.has_master && self.masters.contains(&topic);
            if previous.as_ref().is_some_and(|before| {
                before.state != seen.state
                    || before.event != seen.event
                    || before.reply != seen.reply
            }) {
                self.touch_active(&topic, now_ms);
                // The checkout may have changed: read it again.
                self.clean.remove(&topic);
                self.clean_pending.remove(&topic);
                self.read_pending.remove(&topic);
            }
            let mut act = None;
            if let (Some(until), false) = (snoozed, master) {
                let woken = match &previous {
                    // Nothing seen yet, as after a restart: only what asks now.
                    None => calls_owner(seen.state),
                    Some(before) => {
                        (calls_owner(seen.state) && before.state != seen.state)
                            || before.reply != seen.reply
                    }
                };
                if woken || until <= now_ms {
                    act = Some(Act::Unsnooze);
                }
            } else if settled {
                let back = previous.as_ref().is_some_and(|before| {
                    (is_activity(seen.state) && before.state != seen.state)
                        || before.event != seen.event
                });
                if back || (previous.is_none() && is_activity(seen.state)) {
                    act = Some(Act::Unsettle);
                }
            } else if !master
                && (seen.state.turn_ended() || seen.state == TopicState::Exited)
                && let Some(pull) = self.git.get(&topic).and_then(|git| git.pr)
                && matches!(
                    pull.state,
                    wire::PullState::Merged | wire::PullState::Closed
                )
                && self.topic(&topic).is_some_and(|meta| {
                    meta.pr_settled.as_deref() != Some(&format!("{}:{:?}", pull.number, pull.state))
                })
            {
                act = Some(Act::Pull(pull));
            } else if !master && let Some(before) = &previous {
                let idle = seen.state.turn_ended() || seen.state == TopicState::Exited;
                if idle
                    && self
                        .settle_after_ms
                        .is_some_and(|after| now_ms.saturating_sub(seen.since_ms) >= after)
                {
                    act = Some(Act::Settle(wire::SettledWhy::Idle));
                } else if seen.state == TopicState::Exited && before.unread && !seen.unread {
                    // The owner read the last reply: settle once the folder is known clean.
                    self.read_pending.insert(topic.clone());
                }
            }
            if act.is_none() && !master && self.read_pending.contains(&topic) {
                if seen.state != TopicState::Exited || seen.unread {
                    self.read_pending.remove(&topic);
                } else {
                    match self.clean.get(&topic) {
                        Some(true) => {
                            self.read_pending.remove(&topic);
                            act = Some(Act::Settle(wire::SettledWhy::Read));
                        }
                        Some(false) => {
                            self.read_pending.remove(&topic);
                        }
                        None => {}
                    }
                }
            }
            let outcome = match act {
                Some(Act::Unsnooze) => self.unsnooze(&topic, now_ms),
                Some(Act::Unsettle) => self.unsettle(&topic, now_ms),
                Some(Act::Settle(why)) => self.settle(&topic, why, now_ms),
                Some(Act::Pull(pull)) => self.settle_for_pull(&topic, pull, now_ms),
                None => Ok(()),
            };
            if let Err(error) = outcome {
                eprintln!("app: chat lifecycle not saved: {error:#}");
            }
            // A change above noted the chat afresh; otherwise this look is the newest.
            if act.is_none() {
                self.life.insert(topic, seen);
            }
        }
    }
}

impl State {
    /// The folders of exited agents' chats with an unread reply, whose
    /// working tree has not been read: the poll reads each off the lock
    /// (`has_uncommitted`) and gives it back with `set_clean`.
    pub(crate) fn clean_checks(&mut self) -> Vec<(String, std::path::PathBuf)> {
        let wanted: Vec<(String, std::path::PathBuf)> = self
            .persisted
            .topics
            .values()
            .filter(|meta| {
                !meta.deleted
                    && meta.settled.is_none()
                    && (meta.unread.iter().any(|id| *id > meta.read)
                        || self.read_pending.contains(&meta.id))
            })
            .filter(|meta| {
                !self.clean.contains_key(&meta.id) && !self.clean_pending.contains(&meta.id)
            })
            .filter(|meta| self.topic_state(meta) == TopicState::Exited)
            .filter_map(|meta| {
                let checkout = self.checkouts.get(&meta.id)?;
                (checkout.place == "host")
                    .then(|| (meta.id.clone(), std::path::PathBuf::from(&checkout.path)))
            })
            .collect();
        self.clean_pending
            .extend(wanted.iter().map(|(topic, _)| topic.clone()));
        wanted
    }

    /// What reading a chat's folder found. No answer (no repository, git too
    /// slow) counts as not clean, kept like any other until the chat changes,
    /// so the folder is read once and the chat is not settled by reading.
    pub(crate) fn set_clean(&mut self, topic: &str, clean: Option<bool>) {
        // A look that a new event overtook is dropped.
        if !self.clean_pending.remove(topic) {
            return;
        }
        self.clean.insert(topic.to_owned(), clean.unwrap_or(false));
        if clean != Some(true) {
            self.read_pending.remove(topic);
        }
    }
}

/// Whether a folder has nothing uncommitted: staged, unstaged or untracked
/// changes. `None` when git does not answer within its few seconds or the
/// folder is no repository, which settles nothing.
pub(crate) fn has_uncommitted(folder: &Path) -> Option<bool> {
    use std::process::{Command, Stdio};
    let mut git = Command::new("git");
    git.arg("-C")
        .arg(folder)
        .args(["status", "--porcelain"])
        // Killed while it refreshes the index, it would leave the owner's repo locked.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = vendetta_protocol_rt::child::OwnedChild::spawn(&mut git).ok()?;
    // One byte of output says dirty; reading it never waits on git to exit,
    // so a long listing cannot fill the pipe and stall.
    let mut out = child.stdout.take()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut byte = [0u8; 1];
        let _ = sender.send(out.read(&mut byte).ok());
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    let first = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    match first {
        Ok(Some(0)) => {
            let status = child.wait_until(deadline).ok()??;
            status.success().then_some(false)
        }
        Ok(Some(_)) => Some(true),
        _ => None,
    }
}

enum Act {
    Unsnooze,
    Unsettle,
    Settle(wire::SettledWhy),
    Pull(wire::TopicPull),
}

/// `[plugins.app] settle_after` as milliseconds: `7d`, `72h`, `90m`, `1d12h`;
/// `off` leaves idle chats alone.
pub(crate) fn parse_settle_after(text: &str) -> Result<Option<i64>> {
    let text = text.trim();
    if text == "off" {
        return Ok(None);
    }
    let (mut total, mut number) = (0i64, String::new());
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            number.push(ch);
            continue;
        }
        let unit = match ch {
            'd' => 24 * 60,
            'h' => 60,
            'm' => 1,
            _ => bail!("plugins.app.settle_after: use a form like 7d, 72h, 90m, 1d12h, or off"),
        };
        ensure!(
            !number.is_empty() && number.len() <= 6,
            "plugins.app.settle_after: use a form like 7d, 72h, 90m, 1d12h, or off"
        );
        total = number
            .parse::<i64>()?
            .checked_mul(unit * 60_000)
            .and_then(|part| total.checked_add(part))
            .context("plugins.app.settle_after is too long")?;
        number.clear();
    }
    ensure!(
        number.is_empty() && total >= 60 * 60_000,
        "plugins.app.settle_after must be an hour or more, or off"
    );
    Ok(Some(total))
}
