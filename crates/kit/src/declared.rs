//! Where a project's declared agents sit among its chats: a file's agents as
//! a tree of declared managers, and each agent no chat shows yet placed as
//! its own row in its manager's team (docs/project-file.md). Web's rules:
//! managers in a loop list at the top, and chats beyond the shown rows (a
//! project's Exited) show their agents too.
use std::collections::{HashMap, HashSet};

/// The deepest a row is listed beneath its managers, as the list's order keeps it.
pub use vendetta_list_order::DEEPEST;

/// A declared agent, as placing reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct Agent {
    pub id: String,
    #[serde(default)]
    pub manager: Option<String>,
    #[serde(default)]
    pub conversation_key: Option<String>,
    /// Its conversation runs on as an ordinary chat: it gets no row.
    #[serde(default)]
    pub superseded: bool,
    #[serde(default)]
    pub manages: bool,
}

/// One project file's agents. Its folder is on the worker that runs it: two
/// may each run one in the same folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct File {
    pub folder: String,
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub agents: Vec<Agent>,
}

/// A chat of the project, with the declaration it carries.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct Chat {
    pub id: String,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub worker: Option<String>,
    #[serde(default)]
    pub declared: Option<String>,
    #[serde(default)]
    pub depth: u32,
}

/// A file's agents in tree order, each with how many declared managers it is
/// beneath: under its declared manager in file order, up to `DEEPEST`. One
/// whose manager is not declared, or sits in a loop, is at the top.
pub fn tree(agents: &[&Agent]) -> Vec<(usize, u32)> {
    let by_id: HashMap<&str, usize> = agents
        .iter()
        .enumerate()
        .map(|(i, a)| (a.id.as_str(), i))
        .collect();
    let manager = |a: &Agent| a.manager.as_deref().and_then(|m| by_id.get(m).copied());
    let rooted = |at: usize| {
        let mut seen = HashSet::from([at]);
        let mut next = manager(agents[at]);
        while let Some(i) = next {
            if !seen.insert(i) {
                return false;
            }
            next = manager(agents[i]);
        }
        true
    };
    let parent: Vec<Option<usize>> = (0..agents.len())
        .map(|i| manager(agents[i]).filter(|_| rooted(i)))
        .collect();
    let mut rows = Vec::with_capacity(agents.len());
    let mut placed = vec![false; agents.len()];
    fn visit(
        at: usize,
        depth: u32,
        parent: &[Option<usize>],
        placed: &mut [bool],
        rows: &mut Vec<(usize, u32)>,
    ) {
        if placed[at] {
            return;
        }
        placed[at] = true;
        rows.push((at, depth.min(DEEPEST)));
        for member in 0..parent.len() {
            if parent[member] == Some(at) {
                visit(member, depth + 1, parent, placed, rows);
            }
        }
    }
    for i in 0..agents.len() {
        if parent[i].is_none() {
            visit(i, 0, &parent, &mut placed, &mut rows);
        }
    }
    // Anything left sits in a loop: listed at the top, never lost.
    for i in 0..agents.len() {
        visit(i, 0, &parent, &mut placed, &mut rows);
    }
    rows
}

/// A row of a project's Agents.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Placed {
    /// `rows[index]`, where it was.
    Chat { index: usize, depth: u32 },
    /// `files[file].agents[agent]`, which no chat shows.
    Declared {
        file: usize,
        agent: usize,
        depth: u32,
        /// The chat that shows its declared manager.
        manager_chat: Option<String>,
        /// Its declared manager, when that has no chat either.
        manager_agent: Option<String>,
        /// It leads a team: some agent names it, or it says so.
        manages: bool,
    },
}

/// `rows` (in order, with depths) with each declared agent of `files` no chat
/// shows added as its own row: beneath its manager's chat after that chat's
/// team, beneath its manager's row, or at the end. A chat shows an agent when
/// it carries the agent's declaration or is the conversation `chat_of_key`
/// names by its key; `elsewhere` are the project's other chats.
pub fn place(
    rows: &[Chat],
    files: &[File],
    chat_of_key: &HashMap<&str, &str>,
    elsewhere: &[Chat],
) -> Vec<Placed> {
    let mut out: Vec<Placed> = rows
        .iter()
        .enumerate()
        .map(|(index, r)| Placed::Chat {
            index,
            depth: r.depth,
        })
        .collect();
    let all: Vec<&Chat> = rows.iter().chain(elsewhere).collect();
    let shown: HashSet<&str> = all.iter().map(|c| c.id.as_str()).collect();
    let depth = |p: &Placed| match p {
        Placed::Chat { depth, .. } | Placed::Declared { depth, .. } => *depth,
    };
    for (f, file) in files.iter().enumerate() {
        let mut chat_of: HashMap<&str, &str> = HashMap::new();
        for c in &all {
            if c.folder.as_deref() == Some(file.folder.as_str())
                && c.worker == file.worker
                && let Some(id) = c.declared.as_deref()
            {
                chat_of.insert(id, &c.id);
            }
        }
        for a in &file.agents {
            if chat_of.contains_key(a.id.as_str()) {
                continue;
            }
            if let Some(topic) = a
                .conversation_key
                .as_deref()
                .and_then(|k| chat_of_key.get(k))
                .filter(|t| shown.contains(**t))
            {
                chat_of.insert(&a.id, topic);
            }
        }
        let missing: Vec<usize> = (0..file.agents.len())
            .filter(|&i| {
                !chat_of.contains_key(file.agents[i].id.as_str()) && !file.agents[i].superseded
            })
            .collect();
        if missing.is_empty() {
            continue;
        }
        let managers: HashSet<&str> = file
            .agents
            .iter()
            .filter_map(|a| a.manager.as_deref())
            .collect();
        let missing_ids: HashSet<&str> = missing
            .iter()
            .map(|&i| file.agents[i].id.as_str())
            .collect();
        let row = |i: usize, depth: u32| {
            let a = &file.agents[i];
            let manager = a.manager.as_deref();
            Placed::Declared {
                file: f,
                agent: i,
                depth,
                manager_chat: manager.and_then(|m| chat_of.get(m)).map(|c| c.to_string()),
                manager_agent: manager
                    .filter(|m| !chat_of.contains_key(m) && missing_ids.contains(m))
                    .map(str::to_string),
                manages: a.manages || managers.contains(a.id.as_str()),
            }
        };
        let refs: Vec<&Agent> = missing.iter().map(|&i| &file.agents[i]).collect();
        // Blocks: each missing agent whose manager is no missing agent, with its missing team beneath.
        let mut blocks: Vec<Vec<(usize, u32)>> = Vec::new();
        for (at, d) in tree(&refs) {
            match blocks.last_mut() {
                Some(block) if d > 0 => block.push((missing[at], d)),
                _ => blocks.push(vec![(missing[at], d)]),
            }
        }
        for block in blocks {
            let manager = file.agents[block[0].0]
                .manager
                .as_deref()
                .and_then(|m| chat_of.get(m));
            let at = manager.and_then(|m| {
                out.iter()
                    .position(|p| matches!(p, Placed::Chat { index, .. } if rows[*index].id == *m))
            });
            let Some(at) = at else {
                out.extend(block.iter().map(|&(i, d)| row(i, d)));
                continue;
            };
            let base = depth(&out[at]);
            let mut end = at + 1;
            while end < out.len() && depth(&out[end]) > base {
                end += 1;
            }
            let placed: Vec<Placed> = block
                .iter()
                .map(|&(i, d)| row(i, (base + 1 + d).min(DEEPEST)))
                .collect();
            out.splice(end..end, placed);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        #[serde(default)]
        rows: Vec<Chat>,
        files: Vec<File>,
        #[serde(default)]
        keys: HashMap<String, String>,
        #[serde(default)]
        elsewhere: Vec<Chat>,
        placed: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    struct Tree {
        name: String,
        agents: Vec<Agent>,
        rows: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    struct Fixture {
        trees: Vec<Tree>,
        cases: Vec<Case>,
    }

    /// `id@depth` for a chat, `+id@depth<manager` for a declared row.
    fn shape(case: &Case, placed: &[Placed]) -> Vec<String> {
        placed
            .iter()
            .map(|p| match p {
                Placed::Chat { index, depth } => format!("{}@{depth}", case.rows[*index].id),
                Placed::Declared {
                    file,
                    agent,
                    depth,
                    manager_chat,
                    manager_agent,
                    manages,
                } => {
                    let by = manager_chat
                        .as_deref()
                        .or(manager_agent.as_deref())
                        .map(|m| format!("<{m}"))
                        .unwrap_or_default();
                    format!(
                        "+{}@{depth}{by}{}",
                        case.files[*file].agents[*agent].id,
                        if *manages { "!" } else { "" }
                    )
                }
            })
            .collect()
    }

    #[test]
    fn fixture() {
        let fixture: Fixture =
            serde_json::from_str(include_str!("../../../fixtures/kit/declared.json")).unwrap();
        for t in &fixture.trees {
            let refs: Vec<&Agent> = t.agents.iter().collect();
            let rows: Vec<String> = tree(&refs)
                .iter()
                .map(|&(i, d)| format!("{}@{d}", t.agents[i].id))
                .collect();
            assert_eq!(rows, t.rows, "{}", t.name);
        }
        for case in &fixture.cases {
            let keys: HashMap<&str, &str> = case
                .keys
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let placed = place(&case.rows, &case.files, &keys, &case.elsewhere);
            assert_eq!(shape(case, &placed), case.placed, "{}", case.name);
        }
    }
}
