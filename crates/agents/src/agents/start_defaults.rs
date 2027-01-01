//! What a new agent runs with when nobody picks a model or an effort, as its
//! harness says: for the forms, whose start names it.
use std::collections::HashMap;
use std::sync::Mutex;

use crate::agents::harnesses::Launch as _;
use vendetta_base::logins::Logins;
use vendetta_harness::wire::{DefaultsRequest, StartDefault};
use vendetta_protocol::rpc::launch::LoginPick;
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
