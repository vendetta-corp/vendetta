//! What a new agent runs with while nobody picks a model or an effort, for its
//! form: the server's `defaults` for the computer, login and project it starts
//! on, and the efforts each model takes.

use std::collections::HashMap;

use serde::Serialize;
use vendetta_app_wire::{AgentLogin, Harness, LaunchModel, LaunchOptions, StartDefault};

use crate::launch::{HOST, KitLaunchPick, typed_model};
use crate::words::provider_name;

/// What the unpicked model and effort of a form are, by id and in words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitStartDefault {
    /// None while it is not known: then its menu begins with `model_label`.
    pub model: Option<String>,
    /// "Claude Opus 5.5", "Chosen by OMP", "Depends on the computer".
    pub model_label: String,
    pub effort: Option<String>,
    pub effort_label: String,
}

/// What `map` holds of `place`, whose worker `own` names too.
pub(crate) fn at<'a, T>(
    map: &'a HashMap<String, T>,
    place: &str,
    own: Option<&str>,
) -> Option<&'a T> {
    map.get(place).or_else(|| {
        if own == Some(place) {
            map.get(HOST)
        } else if place == HOST {
            map.get(own?)
        } else {
            None
        }
    })
}

/// Where an agent would start.
pub(crate) struct Spot<'a> {
    pub place: &'a str,
    pub folder: Option<&'a str>,
}

/// What `provider` starts with at `spot` on `login`: none for the one a start
/// naming none takes.
pub(crate) fn on<'a>(
    options: &'a LaunchOptions,
    own: Option<&str>,
    provider: &str,
    spot: &Spot,
    login: Option<&AgentLogin>,
) -> Option<&'a StartDefault> {
    let all = at(&options.defaults, spot.place, own)?.get(provider)?;
    // The one a start naming none takes, where nothing is said of it apart.
    let usual = || {
        let listed = options.providers.iter().find(|p| p.provider == provider);
        login.is_some() && listed.and_then(|p| p.default_login.as_ref()) == login
    };
    let login = login.filter(|_| !usual() || all.iter().any(|one| one.login.as_ref() == login));
    let of = |folder: Option<&str>| {
        all.iter()
            .find(|one| one.login.as_ref() == login && one.folder.as_deref() == folder)
    };
    spot.folder
        .and_then(|folder| of(Some(folder)))
        .or_else(|| of(None))
}

/// The effort `default` starts `picked` at, else its own model.
fn effort_of<'a>(default: &'a StartDefault, picked: Option<&str>) -> Option<&'a String> {
    picked
        .or(default.model.as_deref())
        .and_then(|model| default.efforts.get(model))
        .or(default.effort.as_ref())
}

/// One part as every computer it could start on says it: its id and words.
fn agreed(said: Vec<Option<(String, String)>>, name: &str) -> (Option<String>, String) {
    let known: Option<Vec<_>> = said.into_iter().collect();
    match known.as_deref() {
        None | Some([]) => (None, format!("Chosen by {name}")),
        Some([(id, label), rest @ ..]) if rest.iter().all(|(other, _)| other == id) => {
            (Some(id.clone()), label.clone())
        }
        Some(_) => (None, "Depends on the computer".into()),
    }
}

/// What a start of the harness called `name` runs with where it leaves the
/// model or effort out, when `picked` names a model: what `set` says, else
/// what each computer it may start on says of itself.
pub(crate) fn unpicked(
    each: &[Option<&StartDefault>],
    set: &KitLaunchPick,
    picked: Option<&str>,
    models: &[LaunchModel],
    name: &str,
) -> KitStartDefault {
    let words = |id: &str, said: Option<&String>| {
        let listed = models.iter().find(|model| model.id == id);
        listed
            .map(|model| &model.name)
            .or(said)
            .map_or_else(|| id.to_owned(), Clone::clone)
    };
    let (model, model_label) = match &set.model {
        Some(model) => (Some(model.clone()), words(model, None)),
        None => agreed(
            each.iter()
                .map(|one| {
                    let one = (*one)?;
                    let id = one.model.clone()?;
                    let label = words(&id, one.name.as_ref());
                    Some((id, label))
                })
                .collect(),
            name,
        ),
    };
    // As the worker does, it leaves out one the model doesn't take.
    let started = picked.or(set.model.as_deref());
    let taken = |effort: &&String| {
        let listed = models.iter().find(|one| Some(one.id.as_str()) == started);
        listed
            .and_then(|model| model.efforts.as_ref())
            .is_none_or(|own| own.contains(effort))
    };
    let (effort, effort_label) = match set.effort.as_ref().filter(taken) {
        Some(effort) => (Some(effort.clone()), effort.clone()),
        None => agreed(
            each.iter()
                .map(|one| {
                    let effort = effort_of((*one)?, started)?;
                    Some((effort.clone(), effort.clone()))
                })
                .collect(),
            name,
        ),
    };
    KitStartDefault {
        model,
        model_label,
        effort,
        effort_label,
    }
}

/// The efforts to offer beside `model`: its own, else its harness's `all`. One
/// that is not listed, or not known, gets those every model takes.
pub(crate) fn offered(all: &[String], models: &[LaunchModel], model: Option<&str>) -> Vec<String> {
    if let Some(listed) = models.iter().find(|one| Some(one.id.as_str()) == model) {
        return listed.efforts.clone().unwrap_or_else(|| all.to_vec());
    }
    let every = |effort: &&String| {
        models
            .iter()
            .filter_map(|model| model.efforts.as_ref())
            .all(|own| own.contains(effort))
    };
    all.iter().filter(every).cloned().collect()
}

/// What a harness's menus offer outside a new agent's form: a running agent's,
/// or a manager's team.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitLaunchOffer {
    /// What runs where nothing is picked.
    pub default: KitStartDefault,
    /// The efforts of the model picked, else of that one.
    pub efforts: Vec<String>,
}

/// The team settings of `provider` in `project`, else its own.
pub(crate) fn team_settings(
    options: Option<&LaunchOptions>,
    provider: &str,
    project: Option<&str>,
) -> KitLaunchPick {
    let set = options.and_then(|options| {
        let of_project = project
            .and_then(|project| options.project_teams.get(project))
            .and_then(|teams| teams.get(provider));
        let own = || options.providers.iter().find(|p| p.provider == provider);
        of_project.or_else(|| own().map(|p| &p.team))
    });
    set.map(|set| KitLaunchPick {
        model: set.model.clone(),
        effort: set.effort.clone(),
    })
    .unwrap_or_default()
}

/// What `provider` offers beside `model`, on `own`, the app's own computer.
/// `team`: for a manager's team in that project, empty for none.
pub fn offer(
    options: Option<&LaunchOptions>,
    harnesses: &[Harness],
    provider: &str,
    model: Option<&str>,
    team: Option<&str>,
    own: Option<&str>,
) -> KitLaunchOffer {
    let all = harnesses
        .iter()
        .find(|harness| harness.id == provider)
        .map_or(&[][..], |harness| &harness.efforts);
    let models = options
        .and_then(|options| options.providers.iter().find(|p| p.provider == provider))
        .map_or(&[][..], |listed| &listed.models);
    let spot = Spot {
        place: HOST,
        folder: None,
    };
    let each = [options.and_then(|options| on(options, own, provider, &spot, None))];
    let set = team.map_or_else(KitLaunchPick::default, |project| {
        team_settings(options, provider, Some(project))
    });
    let model = model.and_then(typed_model);
    let name = provider_name(harnesses, provider);
    let default = unpicked(&each, &set, model.as_deref(), models, &name);
    let efforts = offered(all, models, model.as_deref().or(default.model.as_deref()));
    KitLaunchOffer { default, efforts }
}

/// Whether the options are worth asking again now `before` became `harnesses`:
/// one that only now runs had not said on `own` what it starts with.
pub fn missing(
    options: Option<&LaunchOptions>,
    before: &[Harness],
    harnesses: &[Harness],
    own: Option<&str>,
) -> bool {
    let Some(options) = options else {
        return false;
    };
    let said = at(&options.defaults, HOST, own);
    let runs = |all: &[Harness], id: &str| all.iter().any(|h| h.id == id && h.running);
    options.providers.iter().any(|listed| {
        let id = &listed.provider;
        runs(harnesses, id) && !runs(before, id) && said.is_none_or(|said| !said.contains_key(id))
    })
}
