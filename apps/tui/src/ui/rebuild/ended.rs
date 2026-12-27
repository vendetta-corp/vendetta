//! The exited chats the apps list that no tab or archive here stands for:
//! past the history's week, outside tmux, or of another tmux server or worker.

use super::super::*;
use vendetta_protocol::services::EndedChat;

/// The key of the row of such a chat the history no longer holds: this and
/// its conversation key.
pub(in crate::ui) const ENDED_ROW: &str = "ended:";

/// One to list: its place in `teams.ended`, and in the history while that
/// still holds it.
pub(super) struct Ended {
    chat: usize,
    entry: Option<usize>,
}

impl App {
    /// The chat an [`ENDED_ROW`] row shows.
    pub(in crate::ui) fn ended_chat(&self, row: &Row) -> Option<&EndedChat> {
        let key = row.key.strip_prefix(ENDED_ROW)?;
        self.teams
            .ended
            .iter()
            .find(|chat| chat.conversation_key == key)
    }

    /// The chats to list with their projects, in the apps' order, as the
    /// agents filter, hidden exited conversations, and the search allow.
    pub(super) fn ended_to_list(
        &self,
        passes: &dyn Fn(&str, &str) -> bool,
    ) -> Vec<(String, Ended)> {
        if self.hide_exited || self.teams.ended.is_empty() {
            return Vec::new();
        }
        let live: HashSet<String> = self
            .panes
            .iter()
            .flat_map(|pane| &pane.agents)
            .chain(&self.unplaced)
            .map(|agent| self.agent_key(agent))
            .collect();
        let mut recorded: HashMap<String, usize> = HashMap::new();
        for (index, entry) in self.history.iter().enumerate() {
            recorded.entry(self.conversation(entry)).or_insert(index);
        }
        // A declared agent's stays its file's row, which starts it.
        let declared: HashSet<&String> = self
            .teams
            .files
            .iter()
            .flat_map(|file| &file.agents)
            .filter_map(|agent| agent.conversation_key.as_ref())
            .collect();
        let mut listed = Vec::new();
        for (index, chat) in self.teams.ended.iter().enumerate() {
            let key = &chat.conversation_key;
            if live.contains(key)
                || declared.contains(key)
                || self.teams.masters.contains(key)
                || self.deleted_chats.contains(key)
            {
                continue;
            }
            let entry = recorded.get(key).copied();
            let (project, provider, attention, searchable) = match entry {
                Some(at) => {
                    let entry = &self.history[at];
                    // Running, or already at its tab as an archive.
                    if !entry.exited || self.archive_place(entry).is_some() {
                        continue;
                    }
                    (
                        self.entry_project(entry),
                        entry.provider.as_str(),
                        entry.activity().attention(),
                        format!("{} {} {}", entry.title, entry.cwd, entry.detail),
                    )
                }
                None => {
                    let project = chat
                        .project_id
                        .as_deref()
                        .and_then(|id| self.teams.record(id))
                        .map_or(chat.project.as_str(), |listed| listed.record.name.as_str());
                    (project, chat.provider.as_str(), false, String::new())
                }
            };
            let searchable = format!(
                "{project} {} {provider} {} exited {searchable}",
                chat.title,
                chat.worker.as_deref().unwrap_or_default()
            )
            .folded();
            if !self.agent_filter.matches_provider(provider)
                || (self.attention_only && !attention)
                || !passes(project, &searchable)
            {
                continue;
            }
            listed.push((project.to_owned(), Ended { chat: index, entry }));
        }
        listed
    }

    /// Its row beneath `project`: the history's archive, else the chat alone.
    pub(super) fn ended_row(&self, project: &str, ended: &Ended) -> Row {
        let chat = &self.teams.ended[ended.chat];
        let entry = ended.entry.map(|at| &self.history[at]);
        let title = entry
            .map(|entry| entry.title.as_str())
            .filter(|title| !title.is_empty())
            .unwrap_or(&chat.title);
        let label = if title.is_empty() {
            crate::harnesses::name(&chat.provider)
        } else {
            title.to_owned()
        };
        Row {
            key: match entry {
                Some(entry) => format!("archive:{:?}", entry.agent_key()),
                None => format!("{ENDED_ROW}{}", chat.conversation_key),
            },
            parent: Some(project.to_owned()),
            kind: Kind::Window,
            pane: None,
            archive: ended.entry,
            members: vec![],
            agents: vec![],
            label,
        }
    }
}
