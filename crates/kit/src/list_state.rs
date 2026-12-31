//! The chat list as the owner sorts it: by state (Needs you, Review,
//! Working, then Snoozed and Settled folded away) or by project (the
//! server's tree, each project's Needs you rows first). Decided once here;
//! the apps draw the sections as given and never sort. Both take the list
//! after `list_view::view`, so hidden chats are already gone.
use crate::models::AgentState;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use vendetta_app_wire::{ChatList, ListRow, ListSection};

fn order_other() -> &'static str {
    vendetta_list_order::OTHER
}

/// What a section holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// By state: waiting on the owner's answer.
    NeedsYou,
    /// By state: ready, to be read.
    Review,
    /// By state: at work.
    Working,
    /// By state, and under By project's tree: hidden till a time.
    Snoozed,
    /// By state, and under By project's tree: done with.
    Settled,
    /// By project: a project's chats.
    Project,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::NeedsYou => "Needs you",
            Kind::Review => "Review",
            Kind::Working => "Working",
            Kind::Snoozed => "Snoozed",
            Kind::Settled => "Settled",
            Kind::Project => "",
        }
    }
}

/// What the sections read of a chat this device holds.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StateChat {
    pub topic: String,
    pub state: Option<AgentState>,
    /// Its final reply or another message waits unread.
    pub unread: bool,
    /// Since when a question or approval waits, else since its last activity.
    pub since_ms: Option<i64>,
    pub snoozed_until_ms: Option<i64>,
    pub settled: bool,
    /// Its project's group, which names its project in By state.
    pub group: Option<String>,
    /// The owner muted it, or its manager did: By state leaves it out unless
    /// it waits on an approval.
    pub muted: bool,
    /// It is a group chat (`AgentState::counted`).
    pub group_chat: bool,
}

impl StateChat {
    fn counted(&self) -> AgentState {
        self.state.unwrap_or_default().counted(self.group_chat)
    }
}

/// Whether By state lists a chat: a muted one only while an approval waits on
/// the owner, which alerts them anyway.
fn listed(chat: &StateChat, placed: Kind) -> bool {
    !chat.muted || (placed == Kind::NeedsYou && chat.state == Some(AgentState::Approval))
}

/// One row: the list's, and the project it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub row: ListRow,
    /// Its project's group; none for a chat in no project, and for a row in
    /// By project's tree, where its section is the project.
    pub project: Option<String>,
    /// Its project's name, which By state writes in faint text at the start of
    /// the row's second line; none for a chat in no project.
    pub project_name: Option<String>,
}

impl Serialize for Row {
    /// camelCase, like everything the kit sends out.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Out<'a> {
            topic: &'a str,
            depth: u32,
            band: vendetta_app_wire::ListBand,
            #[serde(skip_serializing_if = "Option::is_none")]
            managed_by: Option<&'a str>,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            elsewhere: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            project: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            project_name: Option<&'a str>,
        }
        Out {
            topic: &self.row.topic,
            depth: self.row.depth,
            band: self.row.band,
            managed_by: self.row.managed_by.as_deref(),
            elsewhere: self.row.elsewhere,
            project: self.project.as_deref(),
            project_name: self.project_name.as_deref(),
        }
        .serialize(serializer)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Section {
    /// The project's ID (By project), else the kind's name.
    pub id: String,
    pub kind: Kind,
    /// "Needs you", or the project's name.
    pub title: String,
    /// Shown folded, with `count`, until opened: Snoozed and Settled.
    pub folded: bool,
    /// The chats it holds, each once, those beneath managers too; `rows.len()`.
    pub count: usize,
    /// By project: its most urgent state, what a collapsed project's header draws.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mark: Option<AgentState>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StateList {
    /// The Master's chat, above every section.
    pub master: Option<String>,
    pub sections: Vec<Section>,
}

/// Where one chat sits by itself.
fn own(chat: &StateChat, now_ms: i64) -> Kind {
    if chat.settled {
        return Kind::Settled;
    }
    if chat.snoozed_until_ms.is_some_and(|until| until > now_ms) {
        return Kind::Snoozed;
    }
    match chat.counted() {
        AgentState::Question | AgentState::Approval | AgentState::Limited => Kind::NeedsYou,
        AgentState::Idle => Kind::Review,
        AgentState::Exited if chat.unread => Kind::Review,
        AgentState::Exited => Kind::Settled,
        AgentState::Running
        | AgentState::TeamWorking
        | AgentState::Starting
        | AgentState::Unknown => Kind::Working,
    }
}

/// A top-level row and every row beneath it.
struct Block {
    rows: Vec<usize>,
}

fn blocks(rows: &[ListRow]) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    for (at, row) in rows.iter().enumerate() {
        match out.last_mut() {
            Some(block) if row.depth > 0 => block.rows.push(at),
            _ => out.push(Block { rows: vec![at] }),
        }
    }
    out
}

/// A block's place: its most urgent chat's. A settled manager with a working
/// member shows under Working, with the team beneath.
fn block_kind(topics: &[&str], kinds: &HashMap<&str, Kind>) -> Option<Kind> {
    topics.iter().filter_map(|t| kinds.get(t).copied()).min()
}

/// A chat's project: its own group, else its section's. The name is the
/// list's title for it; a chat in no project, or the catch-all, has none.
fn project_of(
    chat: Option<&StateChat>,
    section: &ListSection,
    titles: &HashMap<&str, &String>,
) -> (Option<String>, Option<String>) {
    let real = |id: &&str| !id.is_empty() && *id != vendetta_list_order::UNGROUPED;
    let own = chat.and_then(|c| c.group.as_deref()).filter(real);
    let group = own.or_else(|| {
        Some(section.id.as_str())
            .filter(real)
            .filter(|id| !id.starts_with("project:"))
    });
    let title = group
        .and_then(|id| titles.get(id).map(|t| t.as_str()))
        .or_else(|| {
            (own.is_none() && section.id.starts_with("project:")).then_some(section.title.as_str())
        })
        .filter(|t| !t.is_empty() && *t != order_other());
    (group.map(str::to_owned), title.map(str::to_owned))
}

fn kinds(chats: &[StateChat], now_ms: i64) -> HashMap<&str, Kind> {
    chats
        .iter()
        .map(|c| (c.topic.as_str(), own(c, now_ms)))
        .collect()
}

/// The list by state: the Master, then Needs you (longest wait first), Review
/// (unread first), Working, and Snoozed and Settled folded. The list is flat:
/// each chat shows once, in the section of its own state, with no nesting; a
/// team's member keeps `managed_by`, so its row can name its manager. Sections
/// with no chat are left out.
pub fn by_state(list: &ChatList, chats: &[StateChat], now_ms: i64) -> StateList {
    let by_topic: HashMap<&str, &StateChat> = chats.iter().map(|c| (c.topic.as_str(), c)).collect();
    let kind = kinds(chats, now_ms);
    let titles: HashMap<&str, &String> = list
        .sections
        .iter()
        .map(|s| (s.id.as_str(), &s.title))
        .collect();
    // A chat once: the first row of it in the list.
    let mut seen: HashSet<&str> = HashSet::new();
    // Each placed chat: its wait, whether it is unread, its place in the list, its row.
    type Placed = (i64, bool, usize, Row);
    let mut buckets: HashMap<Kind, Vec<Placed>> = HashMap::new();
    let mut order = 0usize;
    for section in &list.sections {
        // The topic last seen at each depth: a nested row's manager is the one above it.
        let mut above: Vec<&str> = Vec::new();
        for row in &section.rows {
            let topic = row.topic.as_str();
            let depth = row.depth as usize;
            above.truncate(depth);
            let manager = (depth > 0).then(|| above.get(depth - 1).copied()).flatten();
            above.push(topic);
            let (Some(chat), Some(&placed)) = (by_topic.get(topic), kind.get(topic)) else {
                continue;
            };
            if !listed(chat, placed) || !seen.insert(topic) {
                continue;
            }
            let (project, project_name) = project_of(Some(chat), section, &titles);
            let since = if placed == Kind::NeedsYou {
                crate::chat_row::known(chat.since_ms).unwrap_or(i64::MAX)
            } else {
                i64::MAX
            };
            let unread = placed == Kind::Review && chat.unread;
            let row = Row {
                row: ListRow {
                    depth: 0,
                    elsewhere: false,
                    managed_by: row
                        .managed_by
                        .clone()
                        .or_else(|| manager.map(str::to_owned)),
                    ..row.clone()
                },
                project,
                project_name,
            };
            buckets
                .entry(placed)
                .or_default()
                .push((since, unread, order, row));
            order += 1;
        }
    }
    let mut sections = Vec::new();
    for kind in [
        Kind::NeedsYou,
        Kind::Review,
        Kind::Working,
        Kind::Snoozed,
        Kind::Settled,
    ] {
        let Some(mut placed) = buckets.remove(&kind) else {
            continue;
        };
        match kind {
            Kind::NeedsYou => placed.sort_by_key(|(since, _, order, _)| (*since, *order)),
            Kind::Review => placed.sort_by_key(|(_, unread, order, _)| (!*unread, *order)),
            _ => placed.sort_by_key(|(_, _, order, _)| *order),
        }
        let rows: Vec<Row> = placed.into_iter().map(|(_, _, _, row)| row).collect();
        sections.push(Section {
            id: serde_json::to_value(kind)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default(),
            kind,
            title: kind.title().to_owned(),
            folded: matches!(kind, Kind::Snoozed | Kind::Settled),
            count: rows.len(),
            mark: None,
            rows,
        });
    }
    StateList {
        master: list.master.clone(),
        sections,
    }
}

/// The urgency order a collapsed project's mark follows.
fn urgency(state: AgentState) -> usize {
    crate::chat_row::COUNTED
        .iter()
        .position(|s| *s == state)
        .unwrap_or(usize::MAX)
}

/// The list by project: the server's tree as given (teams beneath managers,
/// Chats first, pinned projects), each project's Needs you blocks first, and
/// each section's most urgent state. Snoozed and settled chats leave the
/// tree: a block shows while any chat in it is awake; the rest follow as
/// folded Snoozed and Settled sections, flat.
pub fn by_project(list: &ChatList, chats: &[StateChat], now_ms: i64) -> StateList {
    let by_topic: HashMap<&str, &StateChat> = chats.iter().map(|c| (c.topic.as_str(), c)).collect();
    let kind = kinds(chats, now_ms);
    let titles: HashMap<&str, &String> = list
        .sections
        .iter()
        .map(|s| (s.id.as_str(), &s.title))
        .collect();
    let mut sections = Vec::new();
    let mut away: HashMap<Kind, Vec<Row>> = HashMap::new();
    let mut away_seen: HashSet<&str> = HashSet::new();
    for section in &list.sections {
        let mut shown: Vec<(bool, usize, Vec<Row>)> = Vec::new();
        let mut mark: Option<AgentState> = None;
        for (order, block) in blocks(&section.rows).into_iter().enumerate() {
            let topics: Vec<&str> = block
                .rows
                .iter()
                .map(|&at| section.rows[at].topic.as_str())
                .collect();
            let placed = block_kind(&topics, &kind);
            let awake = matches!(placed, Some(Kind::NeedsYou | Kind::Review | Kind::Working));
            if !awake {
                // Held back, whole: its chats are listed once among Snoozed or Settled.
                for &at in &block.rows {
                    let row = &section.rows[at];
                    if let Some(k @ (Kind::Snoozed | Kind::Settled)) = kind.get(row.topic.as_str())
                        && away_seen.insert(row.topic.as_str())
                    {
                        let (project, project_name) =
                            project_of(by_topic.get(row.topic.as_str()).copied(), section, &titles);
                        away.entry(*k).or_default().push(Row {
                            row: ListRow {
                                depth: 0,
                                managed_by: None,
                                elsewhere: false,
                                ..row.clone()
                            },
                            project,
                            project_name,
                        });
                    }
                }
                continue;
            }
            for &at in &block.rows {
                let topic = section.rows[at].topic.as_str();
                if let Some(chat) = by_topic.get(topic)
                    && matches!(
                        kind.get(topic),
                        Some(Kind::NeedsYou | Kind::Review | Kind::Working)
                    )
                {
                    let state = chat.counted();
                    if mark.is_none_or(|m| urgency(state) < urgency(m)) {
                        mark = Some(state);
                    }
                }
            }
            let needs = placed == Some(Kind::NeedsYou);
            let rows = block
                .rows
                .iter()
                .map(|&at| Row {
                    row: section.rows[at].clone(),
                    project: None,
                    project_name: None,
                })
                .collect();
            shown.push((!needs, order, rows));
        }
        shown.sort_by_key(|(rest, order, _)| (*rest, *order));
        sections.push(Section {
            id: section.id.clone(),
            kind: Kind::Project,
            title: section.title.clone(),
            folded: false,
            count: shown.iter().map(|(_, _, rows)| rows.len()).sum(),
            mark,
            rows: shown.into_iter().flat_map(|(_, _, rows)| rows).collect(),
        });
    }
    for k in [Kind::Snoozed, Kind::Settled] {
        if let Some(rows) = away.remove(&k) {
            sections.push(Section {
                id: serde_json::to_value(k)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                kind: k,
                title: k.title().to_owned(),
                folded: true,
                count: rows.len(),
                mark: None,
                rows,
            });
        }
    }
    StateList {
        master: list.master.clone(),
        sections,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        view: String,
        now_ms: i64,
        list: ChatList,
        chats: Vec<StateChat>,
        /// Each section: `kind count [folded] [mark]`, its rows as `topic` indented two spaces a level.
        want: Vec<Want>,
        #[serde(default)]
        master: Option<String>,
    }

    #[derive(Deserialize)]
    struct Want {
        kind: Kind,
        #[serde(default)]
        id: Option<String>,
        count: usize,
        #[serde(default)]
        folded: bool,
        #[serde(default)]
        mark: Option<AgentState>,
        rows: Vec<String>,
    }

    #[test]
    fn sections_match_the_fixture() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../../fixtures/kit/list_state.json")).unwrap();
        for case in cases {
            let got = match case.view.as_str() {
                "state" => by_state(&case.list, &case.chats, case.now_ms),
                _ => by_project(&case.list, &case.chats, case.now_ms),
            };
            assert_eq!(got.master, case.master, "{}: master", case.name);
            assert_eq!(
                got.sections.iter().map(|s| s.kind).collect::<Vec<_>>(),
                case.want.iter().map(|w| w.kind).collect::<Vec<_>>(),
                "{}: sections",
                case.name
            );
            for (section, want) in got.sections.iter().zip(&case.want) {
                let name = &case.name;
                assert_eq!(section.kind, want.kind, "{name}: kind");
                if let Some(id) = &want.id {
                    assert_eq!(&section.id, id, "{name}: id");
                }
                assert_eq!(section.count, want.count, "{name}: {:?} count", want.kind);
                assert_eq!(
                    section.folded, want.folded,
                    "{name}: {:?} folded",
                    want.kind
                );
                assert_eq!(section.mark, want.mark, "{name}: {:?} mark", want.kind);
                let rows: Vec<String> = section
                    .rows
                    .iter()
                    .map(|r| format!("{}{}", "  ".repeat(r.row.depth as usize), r.row.topic))
                    .collect();
                assert_eq!(rows, want.rows, "{name}: {:?} rows", want.kind);
            }
        }
    }

    fn row(topic: &str, depth: u32) -> ListRow {
        ListRow {
            topic: topic.into(),
            depth,
            band: vendetta_app_wire::ListBand::Live,
            managed_by: None,
            elsewhere: false,
        }
    }

    fn section(id: &str, title: &str, rows: Vec<ListRow>) -> vendetta_app_wire::ListSection {
        vendetta_app_wire::ListSection {
            id: id.into(),
            title: title.into(),
            rows,
        }
    }

    fn chat(topic: &str, state: AgentState, group: Option<&str>) -> StateChat {
        StateChat {
            topic: topic.into(),
            state: Some(state),
            group: group.map(str::to_owned),
            ..Default::default()
        }
    }

    #[test]
    fn what_a_groups_member_asks_needs_the_owner_once_in_its_own_chat() {
        let list = ChatList {
            master: None,
            sections: vec![section(
                "g1",
                "web",
                vec![row("group", 0), row("member", 0)],
            )],
        };
        for state in [AgentState::Question, AgentState::Approval] {
            let group = StateChat {
                group_chat: true,
                ..chat("group", state, None)
            };
            let got = by_state(&list, &[group, chat("member", state, None)], 0);
            let rows = |section: &Section| section.rows[0].row.topic.clone();
            let shown: Vec<_> = (got.sections.iter())
                .map(|section| (section.kind, section.count, rows(section)))
                .collect();
            let want = [
                (Kind::NeedsYou, 1, "member".to_owned()),
                (Kind::Working, 1, "group".to_owned()),
            ];
            assert_eq!(shown, want);
        }
    }

    #[test]
    fn a_project_is_marked_by_no_groups_question() {
        let list = ChatList {
            master: None,
            sections: vec![section("g1", "web", vec![row("group", 0)])],
        };
        let group = StateChat {
            group_chat: true,
            ..chat("group", AgentState::Question, None)
        };
        let got = by_project(&list, &[group], 0);
        assert_eq!(got.sections[0].mark, Some(AgentState::Running));
    }

    #[test]
    fn a_muted_chat_is_left_out_unless_an_approval_waits() {
        let list = ChatList {
            master: None,
            sections: vec![section(
                "g1",
                "web",
                vec![
                    row("q", 0),
                    row("a", 0),
                    row("w", 0),
                    row("r", 0),
                    row("n", 0),
                ],
            )],
        };
        let muted = |topic, state| StateChat {
            muted: true,
            ..chat(topic, state, Some("g1"))
        };
        let chats = vec![
            muted("q", AgentState::Question),
            muted("a", AgentState::Approval),
            muted("w", AgentState::Running),
            StateChat {
                unread: true,
                ..muted("r", AgentState::Idle)
            },
            chat("n", AgentState::Running, Some("g1")),
        ];
        let got = by_state(&list, &chats, 0);
        let shown: Vec<_> = got
            .sections
            .iter()
            .map(|s| {
                (
                    s.kind,
                    s.count,
                    s.rows
                        .iter()
                        .map(|r| r.row.topic.as_str())
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            vec![
                (Kind::NeedsYou, 1, vec!["a"]),
                (Kind::Working, 1, vec!["n"])
            ]
        );
        // By project keeps them all.
        let all = by_project(&list, &chats, 0);
        assert_eq!(all.sections[0].count, 5);
    }

    #[test]
    fn each_chat_sits_in_its_own_states_section() {
        // `b` asks, so only `b` is in Needs you: the team under `m` is not dragged there.
        let list = ChatList {
            master: None,
            sections: vec![
                section("g1", "web", vec![row("b", 0)]),
                section("g2", "api", vec![row("m", 0), row("b", 1), row("c", 1)]),
            ],
        };
        let chats = vec![
            chat("b", AgentState::Question, Some("g1")),
            chat("m", AgentState::Running, Some("g2")),
            chat("c", AgentState::Running, Some("g2")),
        ];
        let got = by_state(&list, &chats, 0);
        let kinds: Vec<_> = got
            .sections
            .iter()
            .map(|s| {
                (
                    s.kind,
                    s.rows
                        .iter()
                        .map(|r| r.row.topic.as_str())
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        assert_eq!(
            kinds,
            vec![(Kind::NeedsYou, vec!["b"]), (Kind::Working, vec!["m", "c"])]
        );
        // Flat, and a member still names its manager.
        let member = got.sections[1]
            .rows
            .iter()
            .find(|r| r.row.topic == "c")
            .unwrap();
        assert_eq!(member.row.depth, 0);
    }

    #[test]
    fn a_rows_project_is_its_own_group_named_by_the_list() {
        let list = ChatList {
            master: None,
            sections: vec![
                section("ungrouped", "Chats", vec![row("free", 0)]),
                section("project:site", "site", vec![row("named", 0)]),
                section("g1", "web", vec![row("mgr", 0), row("far", 1)]),
                section("g2", "api", vec![row("snoozed", 0)]),
            ],
        };
        let mut sleeping = chat("snoozed", AgentState::Idle, Some("g2"));
        sleeping.snoozed_until_ms = Some(10);
        let chats = vec![
            chat("free", AgentState::Running, None),
            chat("named", AgentState::Running, None),
            chat("mgr", AgentState::Running, Some("g1")),
            // Listed beneath a manager of another project, it keeps its own.
            chat("far", AgentState::Running, Some("g2")),
            sleeping,
        ];
        let project = |got: &StateList, topic: &str| {
            let row = got
                .sections
                .iter()
                .flat_map(|s| &s.rows)
                .find(|r| r.row.topic == topic)
                .unwrap();
            (row.project.clone(), row.project_name.clone())
        };
        for got in [by_state(&list, &chats, 5), by_project(&list, &chats, 5)] {
            let by_state = got.sections.iter().any(|s| s.kind == Kind::Working);
            if by_state {
                assert_eq!(project(&got, "free"), (None, None));
                assert_eq!(project(&got, "named"), (None, Some("site".into())));
                assert_eq!(
                    project(&got, "far"),
                    (Some("g2".into()), Some("api".into()))
                );
            }
            assert_eq!(
                project(&got, "snoozed"),
                (Some("g2".into()), Some("api".into()))
            );
        }
    }

    #[test]
    fn a_projects_count_is_its_rows() {
        // A team with a snoozed member stays whole in its project.
        let list = ChatList {
            master: None,
            sections: vec![section(
                "g1",
                "web",
                vec![row("m", 0), row("a", 1), row("z", 1)],
            )],
        };
        let mut asleep = chat("z", AgentState::Idle, Some("g1"));
        asleep.snoozed_until_ms = Some(10);
        let chats = vec![
            chat("m", AgentState::Running, Some("g1")),
            chat("a", AgentState::Running, Some("g1")),
            asleep,
        ];
        let got = by_project(&list, &chats, 5);
        for section in &got.sections {
            assert_eq!(section.count, section.rows.len());
        }
        assert_eq!(got.sections[0].count, 3);
    }
}
