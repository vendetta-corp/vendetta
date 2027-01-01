//! What a new agent runs with while nobody picks a model or an effort, for its
//! form: the server's `defaults` for the computer, login and project it starts
//! on, and the efforts each model takes.

use std::collections::HashMap;

use serde::Serialize;
use vendetta_app_wire::{AgentLogin, Harness, LaunchModel, LaunchOptions, StartDefault};

use crate::launch::{HOST, KitLaunchPick, typed_model};

/// What the unpicked model and effort of a form are, by id and in words: what
/// a start names. Without one its field stays out, or is still being read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct KitStartDefault {
    /// None before the options are known, and for a harness that lists none.
    pub model: Option<String>,
    /// "Claude Opus 5.5"; empty without one.
    pub model_label: String,
    /// None also where the model takes none.
    pub effort: Option<String>,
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

/// What `provider` starts with on every computer that says it, the app's own
/// first, then by name.
fn everywhere<'a>(
    options: &'a LaunchOptions,
    own: Option<&str>,
    provider: &str,
) -> Vec<&'a StartDefault> {
    let mut places: Vec<&str> = options.defaults.keys().map(String::as_str).collect();
    places.sort_by_key(|place| (*place != HOST && Some(*place) != own, *place));
    places
        .into_iter()
        .filter_map(|place| {
            let folder = None;
            on(options, own, provider, &Spot { place, folder }, None)
        })
        .collect()
}

/// What most of `said` say, the first of them on a tie.
fn most<'a>(said: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut counted: Vec<(&str, usize)> = Vec::new();
    for one in said {
        match counted.iter_mut().find(|(id, _)| *id == one) {
            Some((_, times)) => *times += 1,
            None => counted.push((one, 1)),
        }
    }
    let top = counted.iter().map(|(_, times)| *times).max()?;
    counted
        .into_iter()
        .find_map(|(id, times)| (times == top).then_some(id))
}

/// A harness as a form offers it.
pub(crate) struct Offered<'a> {
    pub options: Option<&'a LaunchOptions>,
    /// The app's own computer, when known.
    pub own: Option<&'a str>,
    pub provider: &'a str,
    pub models: &'a [LaunchModel],
    /// Those of them the login taken runs, by index.
    pub on_login: &'a [u32],
    /// All its efforts.
    pub efforts: &'a [String],
}

/// What a start runs with where it leaves the model or effort out, when
/// `picked` names a model: what `set` says, else what most of `each`, the
/// places it may start on that say anything, else what most computers do, else
/// the first model listed.
pub(crate) fn unpicked(
    of: &Offered,
    each: &[&StartDefault],
    set: &KitLaunchPick,
    picked: Option<&str>,
) -> KitStartDefault {
    let listed = |id: &str| of.models.iter().position(|model| model.id == id);
    // One the login taken does not run is not what starts there.
    let runs = |id: &&str| listed(id).is_none_or(|at| of.on_login.contains(&(at as u32)));
    let all = of
        .options
        .map(|options| everywhere(options, of.own, of.provider))
        .unwrap_or_default();
    let first = || Some(of.models.get(*of.on_login.first()? as usize)?.id.as_str());
    let says = |said: &[&StartDefault]| -> Option<String> {
        let named = said.iter().filter_map(|one| one.model.as_deref());
        most(named.filter(runs)).map(str::to_owned)
    };
    let model = set
        .model
        .clone()
        .or_else(|| says(each))
        .or_else(|| says(&all))
        .or_else(|| first().map(str::to_owned));
    let model_label = model.as_deref().map_or_else(String::new, |id| {
        let said = || {
            let mut said = each.iter().chain(&all);
            said.find(|one| one.model.as_deref() == Some(id))?
                .name
                .as_ref()
        };
        let name = listed(id).map(|at| &of.models[at].name).or_else(said);
        name.cloned().unwrap_or_else(|| id.to_owned())
    });
    let effort = picked.or(model.as_deref()).and_then(|started| {
        let taken = offered(of.efforts, of.models, Some(started));
        let takes = |effort: &&str| taken.iter().any(|one| one == effort);
        let says = |said: &[&StartDefault]| {
            let named = said
                .iter()
                .filter_map(|one| one.efforts.get(started).or(one.effort.as_ref()));
            most(named.map(String::as_str).filter(takes)).map(str::to_owned)
        };
        // As the worker does, it leaves out one the model doesn't take.
        let set = set.effort.as_deref().filter(takes).map(str::to_owned);
        let middle = || {
            let medium = taken.iter().find(|effort| *effort == "medium");
            medium.or(taken.get(taken.len() / 2)).cloned()
        };
        set.or_else(|| says(each))
            .or_else(|| says(&all))
            .or_else(middle)
    });
    KitStartDefault {
        model,
        model_label,
        effort,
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
    let each = options.and_then(|options| on(options, own, provider, &spot, None));
    let set = team.map_or_else(KitLaunchPick::default, |project| {
        team_settings(options, provider, Some(project))
    });
    let model = model.and_then(typed_model);
    let on_login: Vec<u32> = (0..models.len() as u32).collect();
    let of = Offered {
        options,
        own,
        provider,
        models,
        on_login: &on_login,
        efforts: all,
    };
    let default = unpicked(&of, each.as_slice(), &set, model.as_deref());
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
