//! The chat list's menus, swipes and Stop for the iOS kit through UniFFI, in
//! one crossing for every chat whose facts changed, each read from the
//! engine's own chat ([`chat_menu::Chat::of`]).
use crate::chat_menu;
use crate::ffi_chat::ChatEngine;
use crate::ffi_chat_view::{KitMenuChat, KitMenuItem, items};
use crate::stop::{KitStopControl, stop_control};
use std::collections::HashMap;

impl From<chat_menu::Chat> for KitMenuChat {
    fn from(chat: chat_menu::Chat) -> Self {
        KitMenuChat {
            master: chat.master,
            manager: chat.manager,
            team_updates: chat.team_updates,
            managers: chat.managers,
            muted: chat.muted,
            kept: chat.kept,
            ephemeral: chat.ephemeral,
            snoozed: chat.snoozed,
            settled: chat.settled,
            declared: chat.declared,
            startable: chat.startable,
            starting: chat.starting,
            retry: chat.retry,
            running: chat.running,
            exited: chat.exited,
            over: chat.over,
            shared: chat.shared,
            stopping: chat.stopping,
            update: chat.update,
            delete_waits: chat.delete_waits,
            delete_sent: chat.delete_sent,
            sandbox: chat.sandbox,
            in_turn: chat.in_turn,
            headless: chat.headless,
            group: chat.group,
            group_away: chat.group_away,
            group_closed: chat.group_closed,
            group_guest: chat.group_guest,
        }
    }
}

/// What a row's menus read besides its chat.
#[derive(uniffi::Record)]
pub struct KitRowMenuAsk {
    pub topic: String,
    /// The home list counts it unread: the Read swipe.
    pub unread: bool,
    /// Mark as read has something to mark, its team's chats included.
    pub marked: bool,
    pub away: bool,
    /// Its computer is what is out of reach.
    pub host_away: bool,
    pub pinned: bool,
    pub voice: bool,
    pub voice_mode: bool,
    /// Its managers' titles, by chat.
    pub names: HashMap<String, String>,
    /// The actions on their way to the server.
    pub pending: Vec<String>,
    /// The chat's harness declares `headless`.
    pub harness_headless: bool,
}

/// A row's menu drawn beneath `under`, a manager of its, or none.
#[derive(uniffi::Record)]
pub struct KitUnderMenu {
    pub under: Option<String>,
    pub sections: Vec<Vec<KitMenuItem>>,
}

/// A row's swipes (leading, then trailing), its menu beneath each place it
/// is drawn, and, while its agent is stopping, its Stop.
#[derive(uniffi::Record)]
pub struct KitRowMenu {
    pub topic: String,
    pub swipes: Vec<Vec<KitMenuItem>>,
    pub menus: Vec<KitUnderMenu>,
    pub stop: Option<KitStopControl>,
}

#[uniffi::export]
impl ChatEngine {
    /// Each asked chat's row menu, at `now_ms`; a chat the engine does not hold is left out.
    pub fn row_menus(&self, asks: Vec<KitRowMenuAsk>, now_ms: i64) -> Vec<KitRowMenu> {
        self.with(|chat| {
            asks.into_iter()
                .filter_map(|ask| {
                    let topic = chat.state.topics.get(&ask.topic)?;
                    let menu_chat = chat_menu::Chat::of(topic);
                    let context = |under: Option<String>, unread: bool| chat_menu::Context {
                        voice: ask.voice,
                        voice_mode: ask.voice_mode,
                        unread,
                        unreachable: ask.away,
                        host_away: ask.host_away,
                        pinned: ask.pinned,
                        under,
                        pending: ask.pending.clone(),
                        harness_headless: ask.harness_headless,
                        restart_headless: chat.state.features.restart_headless,
                        ..chat_menu::Context::default()
                    };
                    // Swipes offer a voice note wherever the chat drives, as iOS's always did.
                    let swipes = chat_menu::swipes(
                        &menu_chat,
                        &chat_menu::Context {
                            voice: true,
                            voice_mode: false,
                            pending: vec![],
                            ..context(None, ask.unread)
                        },
                    );
                    let menus = std::iter::once(None)
                        .chain(topic.managers.iter().cloned().map(Some))
                        .map(|under| KitUnderMenu {
                            sections: items(chat_menu::menu(
                                &menu_chat,
                                &context(under.clone(), ask.marked),
                                &|id| ask.names.get(id).cloned(),
                            )),
                            under,
                        })
                        .collect();
                    Some(KitRowMenu {
                        topic: ask.topic.clone(),
                        swipes: items(swipes.into()),
                        menus,
                        stop: topic.stopping_ms.map(|ms| stop_control(Some(ms), now_ms)),
                    })
                })
                .collect()
        })
    }
}

/// The manager whose team Remove from manager leaves a chat with `managers`,
/// drawn beneath `under` ([`chat_menu::leaving`]); none for every team.
#[uniffi::export]
pub fn chat_leaving(managers: Vec<String>, under: Option<String>) -> Option<String> {
    let chat = chat_menu::Chat {
        managers,
        ..chat_menu::Chat::default()
    };
    chat_menu::leaving(&chat, under.as_deref()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn topic(id: &str, state: &str, extra: serde_json::Value) -> serde_json::Value {
        let mut topic = json!({"id": id, "title": id, "state": state, "master": false, "manager": false,
            "read": "0", "created_ms": 1, "muted": false, "kept": false, "ephemeral": false,
            "reload_pending": false});
        topic
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        topic
    }

    fn actions(sections: &[Vec<KitMenuItem>]) -> Vec<Vec<String>> {
        sections
            .iter()
            .map(|s| s.iter().map(|i| i.action.clone()).collect())
            .collect()
    }

    /// Each row's menu reads its chat as the engine holds it, beneath each of
    /// its managers, with its swipes; Stop only while its agent is stopping.
    #[test]
    fn rows_ask_their_menus_in_one_crossing() {
        let engine = ChatEngine::new();
        engine.apply(
            json!({"type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "features": {},
            "groups": [], "root_read": "0", "queues": [], "messages": [], "topics": [
                topic("lead", "idle", json!({"manager": true})),
                topic("api", "running", json!({"managers": ["lead"], "stopping_ms": 1000})),
            ]})
            .to_string(),
        );
        let ask = |topic: &str| KitRowMenuAsk {
            topic: topic.into(),
            unread: false,
            marked: false,
            away: false,
            host_away: false,
            pinned: false,
            voice: true,
            voice_mode: false,
            names: HashMap::from([("lead".into(), "Lead".into())]),
            pending: vec![],
            harness_headless: false,
        };
        let menus = engine.row_menus(vec![ask("api"), ask("gone"), ask("lead")], 4000);
        assert_eq!(
            menus.iter().map(|m| m.topic.as_str()).collect::<Vec<_>>(),
            ["api", "lead"]
        );
        let api = &menus[0];
        assert_eq!(
            api.menus
                .iter()
                .map(|m| m.under.clone())
                .collect::<Vec<_>>(),
            [None, Some("lead".to_owned())]
        );
        let topics = engine.with(|chat| chat.state.topics.clone());
        let expected = chat_menu::menu(
            &chat_menu::Chat::of(&topics["api"]),
            &chat_menu::Context {
                voice: true,
                under: Some("lead".into()),
                ..Default::default()
            },
            &|_| Some("Lead".into()),
        );
        assert_eq!(actions(&api.menus[1].sections), actions(&items(expected)));
        assert_eq!(api.swipes.len(), 2);
        assert_eq!(
            api.stop.as_ref().map(|s| s.phase.as_str()),
            Some("stopping")
        );
        assert!(menus[1].stop.is_none());
        // The chat the app is sent carries what its menus read.
        let report = engine.everything();
        let api = report.topics.iter().find(|t| t.id == "api").unwrap();
        assert!(api.menu.running && api.menu.stopping);
    }
}
