//! Team members idle with nothing to do (#311): followed through each full
//! `list_agents` listing, marked `idle_member_ms` once idle past `[teams]
//! idle_after`, and told to each of their managers once per idle stretch, so
//! no finished member is forgotten. A manager's act on a member (a prompt, an
//! answer, `vendetta agent ack`, …) counts as told. Kept in memory only.
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Mutex,
        atomic::{AtomicI64, Ordering},
    },
};

vendetta_instance::instance_local! {
    static IDLE_AFTER_MS: AtomicI64 = AtomicI64::new(2 * 60 * 60_000);
}

/// One member's idle stretch.
#[derive(Clone, Debug)]
pub struct Stretch {
    pub member: String,
    pub title: String,
    pub provider: String,
    pub project: String,
    /// When a listing first showed it idle, in Unix milliseconds.
    pub since_ms: i64,
    managers: Vec<String>,
    /// Managers told of this stretch, or that acted on the member in it.
    told: HashSet<String>,
    /// It answers a group chat now, which its managers hear nothing of: its
    /// stretch goes on, told once the group is answered.
    answers: bool,
}

vendetta_instance::instance_local! {
    static IDLE: Mutex<Option<HashMap<String, Stretch>>> = Mutex::new(None);
}
/// The most members followed.
const MEMBERS: usize = 1024;

fn stretches<T>(change: impl FnOnce(&mut HashMap<String, Stretch>) -> T) -> T {
    let mut idle = IDLE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    change(idle.get_or_insert_with(HashMap::new))
}

/// `[teams] idle_after`, in milliseconds; 0 turns it off.
pub fn configure(after_ms: i64) {
    IDLE_AFTER_MS.store(after_ms, Ordering::Relaxed);
}

fn after_ms() -> i64 {
    IDLE_AFTER_MS.load(Ordering::Relaxed)
}

/// Whether a listed agent is a member with nothing to do: idle, no team of
/// its own at work, nothing asked, not kept by the owner.
fn idle_member(agent: &Value) -> bool {
    agent["managers"].as_array().is_some_and(|m| !m.is_empty())
        && agent["state"] == "idle"
        && agent["team_working"] != true
        && agent["question_pending"] != true
        && agent["kept"] != true
        && agent["master"] != true
}

/// Follows idle members through a full listing, and marks each idle past
/// `idle_after` with `idle_member_ms`, when its stretch began.
pub fn observe(agents: &mut [Value], now_ms: i64) {
    let after = after_ms();
    stretches(|idle| {
        let mut seen = HashSet::new();
        for agent in agents.iter_mut() {
            let Some(key) = agent["conversation_key"]
                .as_str()
                .filter(|key| !key.is_empty())
                .map(str::to_owned)
            else {
                continue;
            };
            if !idle_member(agent) {
                if agent["group_turn"].is_object()
                    && let Some(stretch) = idle.get_mut(&key)
                {
                    stretch.answers = true;
                    seen.insert(key);
                }
                continue;
            }
            seen.insert(key.clone());
            if idle.len() >= MEMBERS && !idle.contains_key(&key) {
                continue;
            }
            let text = |field: &str| agent[field].as_str().unwrap_or_default().to_owned();
            let managers: Vec<String> = agent["managers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            let stretch = idle.entry(key.clone()).or_insert_with(|| Stretch {
                member: key.clone(),
                title: String::new(),
                provider: String::new(),
                project: String::new(),
                since_ms: now_ms,
                managers: Vec::new(),
                told: HashSet::new(),
                answers: false,
            });
            stretch.answers = false;
            stretch.title = text("title");
            stretch.provider = text("provider");
            stretch.project = Some(text("project_name"))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| text("project"));
            stretch.managers = managers;
            if after > 0 && now_ms - stretch.since_ms >= after {
                agent["idle_member_ms"] = json!(stretch.since_ms);
            }
        }
        // Busy again, gone, or out of every team: its stretch is over.
        idle.retain(|key, _| seen.contains(key));
    });
}

/// A manager (`Some`) acted on these members, or the owner (`None`) did:
/// their current stretches need no telling.
pub fn acted(manager: Option<&str>, members: &[String]) {
    stretches(|idle| {
        for key in members {
            if let Some(stretch) = idle.get_mut(key) {
                match manager {
                    Some(manager) => {
                        stretch.told.insert(manager.to_owned());
                    }
                    None => stretch.told.extend(stretch.managers.clone()),
                }
            }
        }
    });
}

/// Members idle past `idle_after` each manager has not been told of, by
/// manager, now taken as told.
pub fn due(now_ms: i64) -> Vec<(String, Vec<Stretch>)> {
    let after = after_ms();
    if after <= 0 {
        return Vec::new();
    }
    stretches(|idle| {
        let mut by_manager: Vec<(String, Vec<Stretch>)> = Vec::new();
        for stretch in idle.values_mut() {
            if stretch.answers || now_ms - stretch.since_ms < after {
                continue;
            }
            for manager in stretch.managers.clone() {
                if !stretch.told.insert(manager.clone()) {
                    continue;
                }
                let copy = stretch.clone();
                match by_manager.iter_mut().find(|(to, _)| *to == manager) {
                    Some((_, list)) => list.push(copy),
                    None => by_manager.push((manager, vec![copy])),
                }
            }
        }
        for (_, list) in &mut by_manager {
            list.sort_by_key(|stretch| stretch.since_ms);
        }
        by_manager
    })
}

#[cfg(test)]
impl Stretch {
    pub fn for_test(member: &str, title: &str, since_ms: i64) -> Self {
        Self {
            member: member.into(),
            title: title.into(),
            provider: "claude".into(),
            project: "web".into(),
            since_ms,
            managers: vec!["m".into()],
            told: HashSet::new(),
            answers: false,
        }
    }
}

#[cfg(test)]
pub fn forget_all() {
    stretches(HashMap::clear);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(key: &str, state: &str) -> Value {
        json!({"conversation_key": key, "state": state, "managers": ["m"],
               "title": key, "provider": "claude", "project": "web"})
    }

    #[test]
    fn a_member_idle_past_the_limit_is_marked_and_told_once_unless_acted_on() {
        forget_all();
        configure(60_000);
        let mut agents = vec![
            member("a", "idle"),
            member("b", "idle"),
            member("busy", "running"),
            json!({"conversation_key": "free", "state": "idle", "managers": []}),
        ];
        observe(&mut agents, 0);
        assert!(due(30_000).is_empty(), "not idle long enough");
        observe(&mut agents, 61_000);
        assert_eq!(agents[0]["idle_member_ms"], 0);
        assert!(agents[2].get("idle_member_ms").is_none());
        assert!(agents[3].get("idle_member_ms").is_none());
        acted(Some("m"), &["b".to_owned()]);
        let told = due(61_000);
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].0, "m");
        let keys: Vec<&str> = told[0].1.iter().map(|s| s.member.as_str()).collect();
        assert_eq!(keys, ["a"]);
        assert!(due(200_000).is_empty(), "told once per stretch");
        // Busy, then idle again: a new stretch.
        agents[0]["state"] = json!("running");
        observe(&mut agents, 210_000);
        agents[0]["state"] = json!("idle");
        observe(&mut agents, 220_000);
        assert!(due(250_000).is_empty());
        assert_eq!(due(281_000)[0].1[0].member, "a");
        configure(0);
        assert!(due(900_000).is_empty(), "off");
        forget_all();
        configure(2 * 60 * 60_000);
    }
}
