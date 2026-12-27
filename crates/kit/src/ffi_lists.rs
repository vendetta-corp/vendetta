//! The lists' iOS exports where the apps' types differ (`ffi.rs`'s
//! pattern): times as `i64` milliseconds, structures as records.
use crate::chat::Pinned;
use crate::ffi_chat::{ChatEngine, KitChatList, KitPinned};
use crate::models::AgentState;
use crate::tree::KitBand;
use crate::{chat_row, declared, list_view, overview, pins};
use vendetta_app_wire as wire;

/// A coming time as the overview words it; offsets are the zone's, in
/// milliseconds east of UTC, at `ms` and at `now_ms`.
#[uniffi::export]
pub fn overview_when(ms: i64, now_ms: i64, offset_ms: i64, now_offset_ms: i64) -> String {
    overview::when(ms, now_ms, offset_ms, now_offset_ms)
}

/// When a task of today is due, from its wire `OverviewTask` fields.
#[uniffi::export]
pub fn overview_task_due(
    overdue: bool,
    deadline: bool,
    all_day: bool,
    due_ms: Option<i64>,
    now_ms: i64,
    offset_ms: i64,
    now_offset_ms: i64,
) -> String {
    overview::task_due(
        overview::Due {
            overdue,
            deadline,
            all_day,
            due_ms,
        },
        now_ms,
        offset_ms,
        now_offset_ms,
    )
}

/// What the list view reads of a chat (`list_view::ViewChat`).
#[derive(uniffi::Record)]
pub struct KitViewChat {
    pub topic: String,
    pub title: String,
    /// Where it runs (`place::full`), empty when unnamed.
    pub place: String,
    /// Its project's name, as its section is titled.
    pub project: String,
    pub group: Option<String>,
    pub exited: bool,
    /// A new agent's start, or a resume this device asked for.
    pub starting: bool,
    pub muted: bool,
    pub unread: u32,
}

/// How a view shows the list (`list_view::ViewOptions`).
#[derive(uniffi::Record)]
pub struct KitViewOptions {
    pub query: String,
    pub exited: bool,
    /// Only these sections, by ID, as a project's page shows its own.
    pub sections: Option<Vec<String>>,
    pub once: bool,
    pub drop_empty: bool,
}

/// The list as a view shows it: hidden chats, a project's section, a
/// search, and each chat once, as the kit decides them.
#[uniffi::export]
pub fn list_view(
    list: KitChatList,
    chats: Vec<KitViewChat>,
    options: KitViewOptions,
) -> KitChatList {
    let viewed: Vec<list_view::ViewChat> = chats
        .iter()
        .map(|c| list_view::ViewChat {
            topic: &c.topic,
            title: &c.title,
            place: &c.place,
            project: &c.project,
            group: c.group.as_deref(),
            exited: c.exited,
            starting: c.starting,
            muted: c.muted,
            unread: c.unread as usize,
        })
        .collect();
    let ids: Option<Vec<&str>> = options
        .sections
        .as_ref()
        .map(|s| s.iter().map(String::as_str).collect());
    let view = list_view::ViewOptions {
        query: &options.query,
        exited: options.exited,
        sections: ids.as_deref(),
        once: options.once,
        drop_empty: options.drop_empty,
    };
    KitChatList::from(&list_view::view(
        &wire::ChatList::from(&list),
        &viewed,
        &view,
    ))
}

/// The agents @ lists in a chat, by topic (`mentions::agents`): the rows of
/// the chat's project, `group`, first.
#[uniffi::export]
pub fn mention_agents(
    list: KitChatList,
    topic: Option<String>,
    group: Option<String>,
) -> Vec<String> {
    let list = wire::ChatList::from(&list);
    crate::mentions::agents(&list, topic.as_deref(), group.as_deref())
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// The pins after pinning or unpinning an agent, as the server makes them.
#[uniffi::export]
pub fn pins_with_agent(pins: KitPinned, topic: String, pinned: bool) -> KitPinned {
    kit_pins(pins::with_pin(
        &held(pins),
        &pins::PinChange::Agent {
            topic: &topic,
            pinned,
        },
    ))
}

/// The pins after pinning, moving, or unpinning a project, as the server makes them.
#[uniffi::export]
pub fn pins_with_project(
    pins: KitPinned,
    project: String,
    pinned: bool,
    before: Option<String>,
) -> KitPinned {
    let change = pins::PinChange::Project {
        project: &project,
        pinned,
        before: before.as_deref(),
    };
    kit_pins(pins::with_pin(&held(pins), &change))
}

fn held(pins: KitPinned) -> Pinned {
    Pinned {
        agents: pins.agents,
        projects: pins.projects,
    }
}

fn kit_pins(pins: Pinned) -> KitPinned {
    KitPinned {
        agents: pins.agents,
        projects: pins.projects,
    }
}

/// The list as a pin or unpin of `topic` shows it before the server's comes back.
#[uniffi::export]
pub fn list_pin_moved(
    list: KitChatList,
    topic: String,
    pinned: bool,
    band: KitBand,
) -> KitChatList {
    let band = match band {
        KitBand::Pinned => wire::ListBand::Pinned,
        KitBand::Declared => wire::ListBand::Declared,
        KitBand::Live => wire::ListBand::Live,
        KitBand::Exited => wire::ListBand::Exited,
    };
    KitChatList::from(&pins::pin_moved(
        &wire::ChatList::from(&list),
        &topic,
        pinned,
        band,
    ))
}

/// A chat's unread count.
#[derive(uniffi::Record)]
pub struct KitUnread {
    pub topic: String,
    pub count: u32,
}

/// A message a search found.
#[derive(uniffi::Record)]
pub struct KitSearchHit {
    pub topic: Option<String>,
    pub id: String,
    /// When it was sent, as hits rank.
    pub ts: i64,
    /// Its text around the query, plain, as the list previews it.
    pub snippet: String,
    /// The folded routine run holding it: its ID, for expanding it.
    pub run: Option<String>,
}

#[uniffi::export]
impl ChatEngine {
    /// A chat's unread messages, as the badge counts them.
    pub fn unread(&self, topic: Option<String>) -> u32 {
        self.with(|chat| chat.unread(topic.as_deref()) as u32)
    }

    /// The marker that marks a chat read, when its newest agent message is past the current one.
    pub fn unread_upto(&self, topic: Option<String>) -> Option<u64> {
        self.with(|chat| chat.unread_upto(topic.as_deref()))
    }

    /// Every chat's unread count, those with any, in one call.
    pub fn unread_counts(&self) -> Vec<KitUnread> {
        self.with(|chat| {
            chat.unread_counts()
                .into_iter()
                .map(|(topic, count)| KitUnread {
                    topic,
                    count: count as u32,
                })
                .collect()
        })
    }

    /// Unread across the chats that notify.
    pub fn total_unread(&self) -> u32 {
        self.with(|chat| chat.total_unread() as u32)
    }

    /// The chats Mark as read would mark: of `among`, or every chat.
    pub fn markable(&self, among: Option<Vec<String>>) -> Vec<String> {
        let ids: Option<Vec<&str>> = among
            .as_ref()
            .map(|a| a.iter().map(String::as_str).collect());
        self.with(|chat| chat.markable(ids.as_deref()))
    }

    /// Messages a search finds, ranked: with `scoped`, only `topic`'s chat
    /// (none: the root chat).
    pub fn search_messages(
        &self,
        query: String,
        scoped: bool,
        topic: Option<String>,
        limit: u32,
    ) -> Vec<KitSearchHit> {
        let scope = scoped.then_some(topic.as_deref());
        self.with(|chat| {
            chat.search(&query, scope, limit as usize)
                .into_iter()
                .map(|h| KitSearchHit {
                    topic: h.topic,
                    id: h.id,
                    ts: h.ts,
                    snippet: h.snippet,
                    run: h.run,
                })
                .collect()
        })
    }
}

/// A chat of a project, with the declaration it carries, at its depth.
#[derive(uniffi::Record)]
pub struct KitDeclaredChat {
    pub id: String,
    pub folder: Option<String>,
    pub worker: Option<String>,
    pub declared: Option<String>,
    pub depth: u32,
}

#[derive(uniffi::Record)]
pub struct KitDeclaredAgent {
    pub id: String,
    pub manager: Option<String>,
    pub conversation_key: Option<String>,
    pub superseded: bool,
    pub manages: bool,
}

#[derive(uniffi::Record)]
pub struct KitDeclaredFile {
    pub folder: String,
    pub worker: Option<String>,
    pub agents: Vec<KitDeclaredAgent>,
}

/// A row of a project's Agents: `chat` indexes the rows given; without it,
/// `file` and `agent` name a declared agent no chat shows.
#[derive(uniffi::Record)]
pub struct KitPlaced {
    pub chat: Option<u32>,
    pub file: u32,
    pub agent: u32,
    pub depth: u32,
    pub manager_chat: Option<String>,
    pub manager_agent: Option<String>,
    pub manages: bool,
}

/// `rows` in order with each declared agent no chat shows placed in its
/// declared manager's team (`declared::place`); `keys` pairs conversation keys
/// with their chats.
#[uniffi::export]
pub fn place_declared(
    rows: Vec<KitDeclaredChat>,
    files: Vec<KitDeclaredFile>,
    keys: Vec<KitConversation>,
    elsewhere: Vec<KitDeclaredChat>,
) -> Vec<KitPlaced> {
    let chat = |c: KitDeclaredChat| declared::Chat {
        id: c.id,
        folder: c.folder,
        worker: c.worker,
        declared: c.declared,
        depth: c.depth,
    };
    let rows: Vec<declared::Chat> = rows.into_iter().map(chat).collect();
    let elsewhere: Vec<declared::Chat> = elsewhere.into_iter().map(chat).collect();
    let files: Vec<declared::File> = files
        .into_iter()
        .map(|f| declared::File {
            folder: f.folder,
            worker: f.worker,
            agents: f
                .agents
                .into_iter()
                .map(|a| declared::Agent {
                    id: a.id,
                    manager: a.manager,
                    conversation_key: a.conversation_key,
                    superseded: a.superseded,
                    manages: a.manages,
                })
                .collect(),
        })
        .collect();
    let keys = keys
        .iter()
        .map(|k| (k.key.as_str(), k.topic.as_str()))
        .collect();
    declared::place(&rows, &files, &keys, &elsewhere)
        .into_iter()
        .map(|p| match p {
            declared::Placed::Chat { index, depth } => KitPlaced {
                chat: Some(index as u32),
                file: 0,
                agent: 0,
                depth,
                manager_chat: None,
                manager_agent: None,
                manages: false,
            },
            declared::Placed::Declared {
                file,
                agent,
                depth,
                manager_chat,
                manager_agent,
                manages,
            } => KitPlaced {
                chat: None,
                file: file as u32,
                agent: agent as u32,
                depth,
                manager_chat,
                manager_agent,
                manages,
            },
        })
        .collect()
}

/// A conversation key and the chat that holds it.
#[derive(uniffi::Record)]
pub struct KitConversation {
    pub key: String,
    pub topic: String,
}

/// What a chat's row is drawn from (`chat_row::RowFacts`); states by their wire names.
#[derive(uniffi::Record)]
pub struct KitRowFacts {
    pub state: String,
    pub away: bool,
    pub sandbox_down: bool,
    pub unlinked: bool,
    pub muted: bool,
    pub kept: bool,
    pub unread: u32,
    pub starting: bool,
    pub failed: Option<String>,
    pub deletion: Option<crate::ffi_chat_view::KitDeletionNote>,
    pub deleting: bool,
    pub stopping: bool,
    pub force_stopping: bool,
    pub restarting: bool,
    pub interrupting: bool,
    pub renaming: bool,
    pub muting: bool,
    pub keeping: bool,
    pub team_updating: bool,
    /// Drawn in a chat's header rather than its row.
    pub header: bool,
}

/// `chat_row::RowLook`; `mark` is "start", "failed", "busy" or "deletes", with its label.
#[derive(uniffi::Record)]
pub struct KitRowLook {
    pub state: String,
    pub tone: String,
    pub ring: bool,
    pub dimmed: bool,
    pub unread: bool,
    pub count: Option<String>,
    pub mark: Option<String>,
    pub mark_label: Option<String>,
    pub spoken: String,
}

/// Rows' looks, in bulk.
#[uniffi::export]
pub fn row_looks(rows: Vec<KitRowFacts>) -> Vec<KitRowLook> {
    rows.into_iter()
        .map(|f| {
            let facts = chat_row::RowFacts {
                state: Some(AgentState::parse(&f.state)),
                away: f.away,
                sandbox_down: f.sandbox_down,
                unlinked: f.unlinked,
                muted: f.muted,
                kept: f.kept,
                unread: f.unread,
                starting: f.starting,
                failed: f.failed,
                deletion: f.deletion.and_then(Into::into),
                busy: chat_row::Busy {
                    deleting: f.deleting,
                    stopping: f.stopping,
                    force_stopping: f.force_stopping,
                    restarting: f.restarting,
                    interrupting: f.interrupting,
                    renaming: f.renaming,
                    muting: f.muting,
                    keeping: f.keeping,
                    team_updating: f.team_updating,
                },
                header: f.header,
            };
            let look = chat_row::look(&facts);
            let (mark, mark_label) = match look.mark {
                None => (None, None),
                Some(chat_row::Mark::Start) => (Some("start".into()), None),
                Some(chat_row::Mark::Failed { label }) => (Some("failed".into()), Some(label)),
                Some(chat_row::Mark::Busy { label }) => (Some("busy".into()), Some(label)),
                Some(chat_row::Mark::Deletes { label }) => (Some("deletes".into()), Some(label)),
            };
            KitRowLook {
                state: look.state.name().into(),
                tone: serde_json::to_value(look.tone)
                    .ok()
                    .and_then(|v| v.as_str().map(String::from))
                    .unwrap_or_default(),
                ring: look.ring,
                dimmed: look.dimmed,
                unread: look.unread,
                count: look.count,
                mark,
                mark_label,
                spoken: look.spoken,
            }
        })
        .collect()
}

#[derive(uniffi::Record)]
pub struct KitStateCount {
    pub state: String,
    pub count: u32,
}

fn state_counts(counts: Vec<(AgentState, u32)>) -> Vec<KitStateCount> {
    counts
        .into_iter()
        .map(|(s, count)| KitStateCount {
            state: s.name().into(),
            count,
        })
        .collect()
}

#[derive(uniffi::Record)]
pub struct KitTeamFold {
    pub summary: String,
    pub action: String,
    pub counts: Vec<KitStateCount>,
    pub waiting: u32,
}

#[derive(uniffi::Record)]
pub struct KitTeam {
    pub members: Vec<String>,
    pub folded: bool,
}

/// Managers' team strips (`chat_row::team_fold`) in bulk, each team's members' states each once.
#[uniffi::export]
pub fn team_folds(teams: Vec<KitTeam>) -> Vec<KitTeamFold> {
    teams
        .iter()
        .map(|t| {
            let members: Vec<AgentState> = t.members.iter().map(|s| AgentState::parse(s)).collect();
            let fold = chat_row::team_fold(&members, t.folded);
            KitTeamFold {
                summary: fold.summary,
                action: fold.action,
                counts: state_counts(fold.counts),
                waiting: fold.waiting,
            }
        })
        .collect()
}

#[derive(uniffi::Record)]
pub struct KitSummarySection {
    pub name: String,
    pub states: Vec<String>,
}

#[derive(uniffi::Record)]
pub struct KitEnded {
    pub project: String,
    pub topic: Option<String>,
}

#[derive(uniffi::Record)]
pub struct KitSummary {
    pub counts: Vec<KitStateCount>,
    pub exited: u32,
    pub attention: Option<String>,
    pub spoken: String,
}

/// Each project's header counts (`chat_row::summary`), in bulk: `held` is every chat the app holds.
#[uniffi::export]
pub fn project_summaries(
    sections: Vec<KitSummarySection>,
    ended: Vec<KitEnded>,
    held: Vec<String>,
) -> Vec<KitSummary> {
    let ended: Vec<chat_row::Ended> = ended
        .into_iter()
        .map(|e| chat_row::Ended {
            project: e.project,
            topic: e.topic,
        })
        .collect();
    let held = held.iter().map(String::as_str).collect();
    sections
        .iter()
        .map(|s| {
            let states: Vec<AgentState> = s.states.iter().map(|x| AgentState::parse(x)).collect();
            let summary = chat_row::summary(&s.name, &states, &ended, &held);
            KitSummary {
                counts: state_counts(summary.counts),
                exited: summary.exited,
                attention: summary.attention.map(|a| a.name().into()),
                spoken: summary.spoken,
            }
        })
        .collect()
}

/// Hits by their indexes as searches list them (`switcher::rank_hits`):
/// unmuted chats' first, each newest first, at most `limit`.
#[uniffi::export]
pub fn rank_hits(times: Vec<i64>, muted: Vec<bool>, limit: u32) -> Vec<u32> {
    crate::switcher::rank_hits(&times, &muted, limit as usize)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}
