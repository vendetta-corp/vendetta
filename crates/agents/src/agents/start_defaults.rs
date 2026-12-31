//! What a new agent runs with when nobody picks a model or an effort, as its
//! harness says: for the forms that show it, and for the start that keeps to
//! what they showed.
use std::collections::HashMap;
use std::sync::Mutex;

use crate::agents::harnesses::Launch as _;
use vendetta_base::logins::Logins;
use vendetta_harness::wire::{DefaultsRequest, StartDefault};
use vendetta_protocol::rpc::launch::{Choice, LoginPick};
use vendetta_protocol::rpc::ui::{AgentLogin, LaunchLogin};

use crate::agents::{harness_link, harness_plugins, harnesses, logins};

/// Folders one harness is asked about at once.
const MOST_FOLDERS: usize = 200;

fn request(provider: &str, on: &Logins, folders: Vec<String>) -> Option<DefaultsRequest> {
    let harness = harnesses::settings().harness(provider).ok()?.into_owned();
    Some(DefaultsRequest {
        agent: harnesses::request_with(&harness, provider, on),
        configured: harness.args,
        folders,
        starting: false,
    })
}

/// What `provider` starts with here on each of `offered`, at once: what it
/// says now, or while its plugin isn't running what it said last. None while
/// it has said nothing.
pub fn known(provider: &str, offered: &[LaunchLogin]) -> Option<Vec<StartDefault>> {
    let mut folders = crate::agents::above::above().project_folders();
    folders.sort();
    folders.dedup();
    folders.truncate(MOST_FOLDERS);
    // A plugin that runs only while asked for is asked for, not waited on.
    let waiting = !harness_plugins::running(provider) && harness_plugins::wake(provider);
    let own = said(
        provider,
        None,
        &logins::defaults(provider),
        &folders,
        waiting,
    );
    let picks = offered.iter().filter_map(|login| {
        let pick = AgentLogin {
            provider: login.provider,
            source: login.source,
        };
        let asked = LoginPick {
            provider: pick.provider,
            source: Some(pick.source),
        };
        let taken = logins::resolve(provider, Some(asked)).ok()?;
        said(provider, Some(pick), &taken.logins, &folders, waiting)
    });
    let all: Vec<StartDefault> = own.into_iter().chain(picks).flatten().collect();
    (!all.is_empty()).then_some(all)
}

/// [`known`], on `login`: none for the one a start naming none takes.
fn said(
    provider: &str,
    login: Option<AgentLogin>,
    on: &Logins,
    folders: &[String],
    waiting: bool,
) -> Option<Vec<StartDefault>> {
    type Said = (DefaultsRequest, Vec<StartDefault>);
    vendetta_instance::instance_local! {
        static SAID: Mutex<HashMap<(String, String), Said>> = Mutex::default();
    }
    let request = request(provider, on, folders.to_vec())?;
    let key = (provider.to_owned(), format!("{login:?}"));
    let ask = || harness_link::link(provider)?.get().start_defaults(&request);
    if !waiting && let Ok(mut answer) = ask() {
        for default in &mut answer {
            default.login = login;
        }
        let kept = (request, answer.clone());
        SAID.lock().unwrap().insert(key, kept);
        return Some(answer);
    }
    let said = SAID.lock().unwrap();
    let (then, answer) = said.get(&key)?;
    // Another configuration's are not shown.
    (then.agent == request.agent && then.configured == request.configured).then(|| answer.clone())
}

/// `choice` for a start of `provider` in `cwd` whose owner was `shown` the
/// defaults it leaves out: each that would not start now is named.
pub fn as_shown(provider: &str, on: &Logins, cwd: &str, choice: Choice, shown: Choice) -> Choice {
    let now = || {
        let request = DefaultsRequest {
            starting: true,
            ..request(provider, on, vec![cwd.to_owned()])?
        };
        let link = harness_link::held(provider).ok()?;
        // The folder's own comes last, where it differs.
        link.get().start_defaults(&request).ok()?.pop()
    };
    kept(choice, shown, now)
}

fn kept(mut choice: Choice, shown: Choice, now: impl FnOnce() -> Option<StartDefault>) -> Choice {
    let model = shown.model.filter(|_| choice.model.is_none());
    let effort = shown.effort.filter(|_| choice.effort.is_none());
    if model.is_none() && effort.is_none() {
        return choice;
    }
    let now = now().unwrap_or_default();
    if model.is_some() && model != now.model {
        choice.model = model;
    }
    if effort.is_some() && effort.as_deref() != now.effort_on(choice.model.as_deref()) {
        choice.effort = effort;
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn a_default_that_changed_since_it_was_shown_is_named() {
        let choice = |model: Option<&str>, effort: Option<&str>| Choice {
            model: model.map(str::to_owned),
            effort: effort.map(str::to_owned),
        };
        let now = || {
            Some(StartDefault {
                model: Some("big".into()),
                efforts: BTreeMap::from([
                    ("big".to_owned(), "high".to_owned()),
                    ("small".to_owned(), "low".to_owned()),
                ]),
                ..StartDefault::default()
            })
        };
        let none = choice(None, None);
        for (picked, shown, starts) in [
            // As it was shown: left to the harness.
            (
                none.clone(),
                choice(Some("big"), Some("high")),
                none.clone(),
            ),
            // Another model since, another effort since, or both.
            (
                none.clone(),
                choice(Some("small"), Some("low")),
                choice(Some("small"), None),
            ),
            (
                none.clone(),
                choice(Some("big"), Some("low")),
                choice(None, Some("low")),
            ),
            (
                none.clone(),
                choice(Some("old"), Some("max")),
                choice(Some("old"), Some("max")),
            ),
            // The effort of the model picked.
            (
                choice(Some("small"), None),
                choice(None, Some("low")),
                choice(Some("small"), None),
            ),
            // A pick stands.
            (
                choice(None, Some("max")),
                choice(Some("big"), None),
                choice(None, Some("max")),
            ),
            (none.clone(), none.clone(), none.clone()),
        ] {
            assert_eq!(kept(picked, shown.clone(), now), starts, "{shown:?}");
        }
        // One that can't say now starts what was shown.
        let shown = choice(Some("big"), Some("high"));
        assert_eq!(kept(none, shown.clone(), || None), shown);
    }
}
