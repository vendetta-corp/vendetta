//! The Notices screen: the root chat's open decisions on top, then its alerts
//! and settled notices newest first, with each notice's source (computer or
//! program) and tap target. An unknown target leaves the notice as plain text
//! with no tap.

use crate::models::{Message, Sender};
use serde::Serialize;
use vendetta_app_wire::{AlertSound, Notice, Origin, OriginKind, TimerState};

/// A known target a notice opens when tapped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitNoticeTarget {
    /// `"resources"`, `"project"`, or `"topic"`.
    pub kind: String,
    /// The computer (for `"resources"`), project name, or topic ID.
    pub name: Option<String>,
}

/// One alert or settled notice below the waiting decisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitNoticeItem {
    pub id: String,
    pub text: String,
    pub ts: i64,
    /// The computer or program that raised it, short and plain.
    pub source: Option<String>,
    /// What a tap opens, or `None` when it has none or its kind is unknown.
    pub target: Option<KitNoticeTarget>,
    /// True when the notice named a target kind this app does not know, so it
    /// shows the text without a tap.
    pub unknown_target: bool,
    pub unread: bool,
    /// Alert sound name (`"ping"`, `"chime"`, `"bell"`, `"alarm"`), if any.
    pub alert: Option<String>,
    pub timer_ends_ms: Option<i64>,
    /// `"running"`, `"done"`, or `"cancelled"`, if a timer.
    pub timer_state: Option<String>,
    /// True when this row is a settled secret/confirm card.
    pub settled_secret: bool,
}

/// Everything the Notices screen and its bell mark need, derived from the root
/// chat's messages and `root_read`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitNotices {
    /// IDs of open secret/confirm cards in the root chat, oldest first.
    pub waiting: Vec<String>,
    /// Alerts, timers, and settled notices, newest first.
    pub items: Vec<KitNoticeItem>,
    /// Unread items plus waiting decisions.
    pub unread: u32,
    /// Whether the bell shows its mark (something unread or waiting).
    pub has_mark: bool,
}

/// What a notice's origin and notice metadata say raised it, short and plain:
/// the computer's name for Vendetta's own alerts, or the program/plugin name
/// (with its computer when named).
pub fn notice_source(origin: Option<&Origin>, notice: Option<&Notice>) -> Option<String> {
    let name = origin
        .and_then(|o| o.name.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let computer = notice
        .and_then(|n| n.computer.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let is_worker =
        origin.is_some_and(|o| o.kind == OriginKind::Worker) || name == Some("vendetta");
    if is_worker {
        return Some(computer.unwrap_or("Vendetta").to_owned());
    }
    match (name, computer) {
        (Some(name), Some(computer)) => Some(format!("{name} · {computer}")),
        (Some(name), None) => Some(name.to_owned()),
        (None, Some(computer)) => Some(computer.to_owned()),
        (None, None) => None,
    }
}

/// Resolves a notice's tap target. Returns `(known_target, unknown_target)`.
/// An app that does not know a target kind gets `(None, true)` and shows the
/// text without a tap.
pub fn resolve_target(notice: Option<&Notice>) -> (Option<KitNoticeTarget>, bool) {
    let Some(notice) = notice else {
        return (None, false);
    };
    let Some(target) = &notice.target else {
        return (None, false);
    };
    let name = target
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    match target.kind.as_str() {
        "resources" => {
            let computer = name.or_else(|| {
                notice
                    .computer
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
            });
            (
                Some(KitNoticeTarget {
                    kind: "resources".to_owned(),
                    name: computer,
                }),
                false,
            )
        }
        "project" => match name {
            Some(project) => (
                Some(KitNoticeTarget {
                    kind: "project".to_owned(),
                    name: Some(project),
                }),
                false,
            ),
            None => (None, true),
        },
        "topic" => match name {
            Some(topic) => (
                Some(KitNoticeTarget {
                    kind: "topic".to_owned(),
                    name: Some(topic),
                }),
                false,
            ),
            None => (None, true),
        },
        _ => (None, true),
    }
}

fn sound_name(sound: AlertSound) -> &'static str {
    match sound {
        AlertSound::Ping => "ping",
        AlertSound::Chime => "chime",
        AlertSound::Bell => "bell",
        AlertSound::Alarm => "alarm",
    }
}

fn timer_state_name(state: TimerState) -> &'static str {
    match state {
        TimerState::Running => "running",
        TimerState::Done => "done",
        TimerState::Cancelled => "cancelled",
    }
}

fn is_unread_notice(message: &Message, root_read: u64) -> bool {
    if message.from == Sender::Owner || message.quiet || message.history {
        return false;
    }
    if message
        .timer
        .as_ref()
        .is_some_and(|t| t.state == TimerState::Running)
    {
        return false;
    }
    message.id.parse::<u64>().is_ok_and(|id| id > root_read)
}

/// Builds the Notices view from the root chat's messages and `root_read`.
pub fn notices(root: &[Message], root_read: u64) -> KitNotices {
    let mut waiting = Vec::new();
    let mut items = Vec::new();
    let mut unread_items: u32 = 0;

    for message in root {
        if message.from == Sender::Owner {
            continue;
        }
        if let Some(card) = &message.secret
            && card.decision.is_none()
        {
            waiting.push(message.id.clone());
            continue;
        }
        let unread = is_unread_notice(message, root_read);
        if unread {
            unread_items = unread_items.saturating_add(1);
        }
        let (target, unknown_target) = resolve_target(message.notice.as_ref());
        items.push(KitNoticeItem {
            id: message.id.clone(),
            text: message.text.clone(),
            ts: message.ts,
            source: notice_source(message.origin.as_ref(), message.notice.as_ref()),
            target,
            unknown_target,
            unread,
            alert: message.alert.map(|s| sound_name(s).to_owned()),
            timer_ends_ms: message.timer.as_ref().map(|t| t.ends_ms),
            timer_state: message
                .timer
                .as_ref()
                .map(|t| timer_state_name(t.state).to_owned()),
            settled_secret: message.secret.is_some(),
        });
    }

    // Alerts and settled notices stand newest first.
    items.reverse();
    let waiting_count = u32::try_from(waiting.len()).unwrap_or(u32::MAX);
    let unread = unread_items.saturating_add(waiting_count);
    let has_mark = unread > 0;

    KitNotices {
        waiting,
        items,
        unread,
        has_mark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Chat;

    fn snap(messages: serde_json::Value, root_read: &str) -> Chat {
        let mut chat = Chat::new();
        let frame = serde_json::json!({
            "type": "snapshot",
            "epoch": "e1",
            "seq": 1,
            "device": "d1",
            "features": {},
            "groups": [],
            "topics": [],
            "messages": messages,
            "root_read": root_read,
            "queues": [],
        });
        let _ = chat.apply(&frame);
        chat
    }

    #[test]
    fn waiting_cards_stand_on_top_and_alerts_newest_first() {
        let chat = snap(
            serde_json::json!([
                {
                    "id": "10", "from": "agent", "ts": 1000, "kind": "text",
                    "text": "mac has 4.2 GB of disk left.", "format": "plain", "alert": "ping",
                    "origin": {"kind": "process", "name": "vendetta"},
                    "notice": {"computer": "mac", "target": {"kind": "resources"}}
                },
                {
                    "id": "20", "from": "agent", "ts": 2000, "kind": "text",
                    "text": "Confirm secrets", "format": "plain",
                    "secret": {
                        "request": "r-1", "access": "confirm",
                        "requester": {"name": "", "computers": ["mac"]},
                        "confirm": {"title": "config's secrets", "changes": [{"title": "YOLO on", "detail": "All"}]},
                        "choices": [{"scope": "once", "label": "Confirm", "data": "k:1:once"}],
                        "deny": "k:1:deny"
                    },
                    "buttons": [[{"text": "Confirm", "data": "k:1:once"}], [{"text": "Deny", "data": "k:1:deny"}]]
                },
                {
                    "id": "30", "from": "agent", "ts": 3000, "kind": "text",
                    "text": "Print done", "format": "plain", "alert": "chime",
                    "origin": {"kind": "process", "name": "bambu-watch-p1p"},
                    "notice": {"computer": "desk"}
                }
            ]),
            "10",
        );
        let root = chat.state.messages.get("").map_or(&[][..], Vec::as_slice);
        let view = notices(root, chat.state.root_read);

        assert_eq!(view.waiting, vec!["20"]);
        assert_eq!(view.items.len(), 2);
        // Newest first
        assert_eq!(view.items[0].id, "30");
        assert_eq!(
            view.items[0].source.as_deref(),
            Some("bambu-watch-p1p · desk")
        );
        assert_eq!(view.items[0].target, None);
        assert!(!view.items[0].unknown_target);
        assert!(view.items[0].unread);

        assert_eq!(view.items[1].id, "10");
        assert_eq!(view.items[1].source.as_deref(), Some("mac"));
        assert_eq!(
            view.items[1].target,
            Some(KitNoticeTarget {
                kind: "resources".into(),
                name: Some("mac".into()),
            })
        );
        assert!(!view.items[1].unread);

        // 1 unread alert ("30") + 1 waiting card ("20") = 2
        assert_eq!(view.unread, 2);
        assert!(view.has_mark);
    }

    #[test]
    fn unknown_target_shows_text_without_a_tap() {
        let notice = Notice {
            computer: Some("mac".into()),
            target: Some(vendetta_app_wire::NoticeTarget {
                kind: "future_screen".into(),
                name: Some("x".into()),
            }),
        };
        let (target, unknown) = resolve_target(Some(&notice));
        assert_eq!(target, None);
        assert!(unknown);
    }

    #[test]
    fn settled_card_moves_out_of_waiting_into_items() {
        let chat = snap(
            serde_json::json!([
                {
                    "id": "20", "from": "agent", "ts": 2000, "kind": "text",
                    "text": "Confirm secrets", "format": "plain",
                    "secret": {
                        "request": "r-1", "access": "confirm",
                        "requester": {"name": "", "computers": ["mac"]},
                        "confirm": {"title": "config's secrets", "changes": []},
                        "choices": [], "deny": "k:1:deny",
                        "decision": {"state": "allowed", "scope": "once"}
                    }
                }
            ]),
            "20",
        );
        let root = chat.state.messages.get("").map_or(&[][..], Vec::as_slice);
        let view = notices(root, chat.state.root_read);
        assert!(view.waiting.is_empty());
        assert_eq!(view.items.len(), 1);
        assert!(view.items[0].settled_secret);
        assert!(!view.has_mark);
    }

    #[test]
    fn running_timer_does_not_advance_root_read_until_it_rings() {
        let mut chat = snap(
            serde_json::json!([
                {
                    "id": "10", "from": "agent", "ts": 1000, "kind": "text",
                    "text": "Earlier notice", "format": "plain", "alert": "ping"
                },
                {
                    "id": "20", "from": "agent", "ts": 2000, "kind": "text",
                    "text": "Coffee", "format": "plain",
                    "timer": {"id": "t1", "ends_ms": 99999, "state": "running"}
                }
            ]),
            "0",
        );

        // Opening Notices while a timer is running marks only up to "10", not "20".
        assert_eq!(chat.unread_upto(None), Some(10));
        chat.mark_read(None, 10);
        assert!(chat.take_changes().topics.contains(""));

        // When the timer rings (message "20" updated to state="done"), it becomes unread.
        let _ = chat.apply(&serde_json::json!({
            "type": "edit",
            "seq": 2,
            "message": {
                "id": "20", "from": "agent", "ts": 2000, "kind": "text",
                "text": "Coffee", "format": "plain", "alert": "alarm",
                "timer": {"id": "t1", "ends_ms": 99999, "state": "done"}
            }
        }));
        let root = chat.state.messages.get("").map_or(&[][..], Vec::as_slice);
        let view = notices(root, chat.state.root_read);
        assert_eq!(view.unread, 1);
        assert!(view.items[0].unread);
        assert_eq!(chat.unread_upto(None), Some(20));
    }
}
