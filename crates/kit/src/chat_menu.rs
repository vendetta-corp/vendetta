//! What a chat's actions menu lists, in order, as the web's `kit/chatMenu.ts`
//! and iOS's `ChatMenu`: on a chat row, in the overview, on the board (its
//! window's menu puts the chat and a voice note first), and in the chooser's
//! Alt+. menu.
use crate::sharing;

/// A rule between groups of actions.
pub const RULE: &str = "-";

/// What the chat is, for its menu.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// On the board: Open chat and a voice note first.
    pub window: bool,
    /// Interrupt, which ends the turn where the agent's terminal shows.
    pub interrupt: bool,
    /// Whether the chat has unread messages to mark as read.
    pub unread: bool,
    /// Master's chat, which is never renamed, kept, or deleted.
    pub master: bool,
    /// Whether the agent is still there to stop.
    pub live: bool,
    /// In a manager's team, which it can leave.
    pub member: bool,
    /// Manages a team: what its agents run on can change, and, in no team
    /// itself, it can stop managing.
    pub manager: bool,
    /// Vendetta transcribes voice, so voice notes and voice mode are offered.
    pub voice: bool,
    /// Its project's vendetta.toml declares it.
    pub declared: bool,
    /// A declared agent paused or failed, which Start starts again.
    pub startable: bool,
    /// Another person shares it, and whether their Vendetta is linked.
    pub shared: Option<bool>,
    /// Simple mode.
    pub simple: bool,
    /// The agent works on a turn: in Simple, only then can it be stopped.
    pub working: bool,
    /// A new agent starts: it takes nothing yet and cannot be stopped.
    pub starting: bool,
    /// Its worker is out of reach: the chat is read-only, and nothing changes it.
    pub unreachable: bool,
}

/// What a shared chat's menu keeps: reading it, this person's own pin and
/// mute, and what a Collaborator may do.
fn shared_need(action: &str) -> Option<&'static str> {
    match action {
        "open" | "pin" | "mute" | "read" | "usage" | "terminal" => Some("always"),
        "voice" | "voiceMode" => Some("send"),
        "interrupt" => Some("interrupt"),
        _ => None,
    }
}

const SIMPLE: &[&str] = &[
    "open", "voice", "mute", "read", "rename", "start", "stop", "delete",
];
const STARTING_HIDDEN: &[&str] = &["interrupt", "voice", "restart", "stop"];
/// What a read-only chat's menu keeps (docs/app-protocol.md, "Workers"):
/// reading it, and the owner's own pin, mute, and read marker.
const UNREACHABLE_KEPT: &[&str] = &["open", "pin", "mute", "read", "usage"];

/// Rules only between what is left, none first or last or twice.
fn tidy(actions: Vec<&'static str>) -> Vec<&'static str> {
    let mut kept: Vec<&'static str> = Vec::new();
    for action in actions {
        if action == RULE && kept.last().is_none_or(|last| *last == RULE) {
            continue;
        }
        kept.push(action);
    }
    while kept.last() == Some(&RULE) {
        kept.pop();
    }
    kept
}

/// The chat's actions in its menu's order, with rules between their groups;
/// each action once.
pub fn actions(options: &Options) -> Vec<&'static str> {
    let mut actions = menu_actions(options);
    if !options.voice {
        actions.retain(|action| *action != "voice" && *action != "voiceMode");
    }
    if let Some(linked) = options.shared {
        actions.retain(|action| {
            *action == RULE
                || match shared_need(action) {
                    Some("always") => true,
                    Some(need) => sharing::allows(Some(linked), need),
                    None => false,
                }
        });
    }
    if options.simple {
        actions.retain(|action| {
            *action == RULE || (SIMPLE.contains(action) && (*action != "stop" || options.working))
        });
    }
    if options.starting {
        actions.retain(|action| *action == RULE || !STARTING_HIDDEN.contains(action));
    }
    if options.unreachable {
        actions.retain(|action| *action == RULE || UNREACHABLE_KEPT.contains(action));
    }
    tidy(actions)
}

fn menu_actions(o: &Options) -> Vec<&'static str> {
    // The Master is never in a team; a declared agent's team is its file's.
    let mut team: Vec<&'static str> = Vec::new();
    if !o.master {
        if o.member && !o.declared {
            team.push("removeFromManager");
        }
        if o.manager {
            team.push("teamChoices");
            if !(o.member || o.declared) {
                team.push("stopManaging");
            }
        }
    }
    if !team.is_empty() {
        team.insert(0, RULE);
    }
    let mut out: Vec<&'static str> = Vec::new();
    if o.window {
        out.extend(["open", "voice", RULE]);
    }
    if o.interrupt {
        out.extend(["interrupt", RULE]);
    }
    if !o.window {
        out.push("voice");
    }
    out.extend(["pin", "mute"]);
    // Auto-delete never removes the Master, so it is never kept.
    if !o.master {
        out.push("keep");
    }
    // Ephemeral goes once idle; never the Master or a declared agent.
    if !(o.master || o.declared) {
        out.push("ephemeral");
    }
    if o.unread {
        out.push("read");
    }
    out.extend([RULE, "usage", "terminal", "voiceMode"]);
    if !(o.master || o.declared) {
        out.push("rename");
    }
    out.push("picture");
    if !(o.master || o.declared) {
        out.push("managers");
    }
    out.extend(team);
    out.push(RULE);
    if o.declared && o.startable {
        out.push("start");
    }
    // Restart resumes the conversation on the harness build a launch starts now.
    if o.live {
        out.extend(["restart", "stop"]);
    }
    if !o.master {
        out.push("delete");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live() -> Options {
        Options {
            live: true,
            voice: true,
            ..Options::default()
        }
    }

    /// The web's menu for every case in the shared fixture, which
    /// web/scripts/chat-menu-fixture.ts writes from web's chatMenu.
    #[test]
    fn every_case_lists_what_the_web_lists() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/kit/chat_menu.json"
        );
        let fixture: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let cases = fixture["cases"].as_array().unwrap();
        assert!(cases.len() > 300);
        let mut wrong = Vec::new();
        for case in cases {
            let o = &case["options"];
            let flag = |name: &str| o[name].as_bool().unwrap();
            let options = Options {
                window: flag("window"),
                interrupt: flag("interrupt"),
                unread: flag("unread"),
                master: flag("master"),
                live: flag("live"),
                member: flag("member"),
                manager: flag("manager"),
                voice: flag("voice"),
                declared: flag("declared"),
                startable: flag("startable"),
                shared: o["shared"].as_str().map(|state| state == "linked"),
                simple: flag("simple"),
                working: flag("working"),
                starting: flag("starting"),
                unreachable: flag("unreachable"),
            };
            let expected: Vec<&str> = case["actions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a.as_str().unwrap())
                .collect();
            let got = actions(&options);
            if got != expected {
                wrong.push(format!("{o}\n  web:  {expected:?}\n  kit:  {got:?}"));
            }
        }
        assert!(
            wrong.is_empty(),
            "{} cases differ:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }

    #[test]
    fn an_agents_chat_lists_its_actions_in_groups() {
        assert_eq!(
            actions(&Options {
                interrupt: true,
                unread: true,
                ..live()
            }),
            [
                "interrupt",
                RULE,
                "voice",
                "pin",
                "mute",
                "keep",
                "ephemeral",
                "read",
                RULE,
                "usage",
                "terminal",
                "voiceMode",
                "rename",
                "picture",
                "managers",
                RULE,
                "restart",
                "stop",
                "delete"
            ]
        );
    }

    #[test]
    fn the_master_and_a_manager_and_a_member() {
        let master = actions(&Options {
            master: true,
            manager: true,
            ..live()
        });
        for never in [
            "keep",
            "ephemeral",
            "rename",
            "managers",
            "teamChoices",
            "delete",
        ] {
            assert!(!master.contains(&never), "{never}: {master:?}");
        }
        let manager = actions(&Options {
            manager: true,
            ..live()
        });
        assert!(manager.ends_with(&[
            "managers",
            RULE,
            "teamChoices",
            "stopManaging",
            RULE,
            "restart",
            "stop",
            "delete"
        ]));
        let member = actions(&Options {
            member: true,
            manager: true,
            ..live()
        });
        assert!(member.contains(&"removeFromManager") && !member.contains(&"stopManaging"));
    }

    #[test]
    fn shared_simple_starting_and_unreachable_keep_less() {
        let shared = actions(&Options {
            shared: Some(false),
            interrupt: true,
            ..live()
        });
        assert_eq!(shared, ["pin", "mute", RULE, "usage", "terminal"]);
        let simple = actions(&Options {
            simple: true,
            ..live()
        });
        assert_eq!(simple, ["voice", "mute", RULE, "rename", RULE, "delete"]);
        let starting = actions(&Options {
            starting: true,
            interrupt: true,
            ..live()
        });
        assert!(!starting.iter().any(|a| STARTING_HIDDEN.contains(a)));
        assert_eq!(starting.first(), Some(&"pin"));
        // A read-only chat: reading it, pin, mute, and nothing that changes it.
        let away = actions(&Options {
            unreachable: true,
            unread: true,
            interrupt: true,
            ..live()
        });
        assert_eq!(away, ["pin", "mute", "read", RULE, "usage"]);
        // Never two rules together, nor one at either end.
        for list in [&shared, &simple, &starting, &away] {
            assert_ne!(list.first(), Some(&RULE));
            assert_ne!(list.last(), Some(&RULE));
            assert!(!list.windows(2).any(|w| w == [RULE, RULE]));
        }
    }
}
