//! Placement rules evaluated (docs/configuration.md, "Placement"): whether a
//! harness, with the logins it takes, may start on a place. Pure: callers give
//! the rules, the place's facts, and the logins a start can take.
//!
//! A start is a harness, the login it starts on (its pick: a provider and
//! source), and the source of every other login its harness uses, routed as
//! configured. Rules are read in order and the last matching one decides;
//! with none, a start is allowed.

use crate::logins::{Login, Logins};
use crate::settings::placement::{Kind, On, Os, Rule};
use vendetta_protocol::LoginProvider;
use vendetta_protocol::rpc::projects::refusals::{HARNESS_DENIED, LOGIN_DENIED};

/// Where the rules came from, which a generated reason names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// This worker's own config: it works alone.
    Own,
    /// The coordinator's, for a joined worker.
    Coordinator,
}

impl Origin {
    fn config(self) -> &'static str {
        match self {
            Self::Own => "this worker's config",
            Self::Coordinator => "the coordinator's config",
        }
    }
}

/// The rules a worker applies, and whose they are.
#[derive(Clone, Copy, Debug)]
pub struct Rules<'a> {
    pub rules: &'a [Rule],
    pub origin: Origin,
}

/// A place a start can run on, as rules match it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// How messages name it: `mac`, `studio/box`, `sandbox box`.
    pub name: String,
    /// The worker it is or runs on.
    pub worker: String,
    pub os: Os,
    pub tags: Vec<String>,
    pub kind: Kind,
}

/// One start: the logins its harness uses, by source, and its pick.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Start {
    pub logins: Logins,
    pub pick: Option<LoginProvider>,
}

impl Start {
    /// The pick with its source.
    pub fn picked(&self) -> Option<(LoginProvider, Login)> {
        let provider = self.pick?;
        Some((provider, *self.logins.get(&provider)?))
    }
}

/// What a harness can start with on a place: its defaults, the pick a start
/// naming none takes, and every login it may be picked on there (each
/// provider with its source).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    pub defaults: Start,
    pub offered: Vec<(LoginProvider, Login)>,
}

impl Choices {
    /// The start a pick of `provider` from `source` makes: the defaults, that
    /// provider's source replaced.
    pub fn start(&self, provider: LoginProvider, source: Login) -> Start {
        let mut start = self.defaults.clone();
        start.logins.insert(provider, source);
        start.pick = Some(provider);
        start
    }

    /// Every start a pick can make, the default one first; one start with
    /// no pick for a harness that uses no login.
    fn starts(&self) -> Vec<Start> {
        let mut starts = vec![self.defaults.clone()];
        for (provider, source) in &self.offered {
            let start = self.start(*provider, *source);
            if !starts.contains(&start) {
                starts.push(start);
            }
        }
        starts
    }
}

/// Whether `on` names `place`: every key it gives matches.
fn names(on: &On, place: &Place) -> bool {
    on.worker
        .as_ref()
        .is_none_or(|worker| *worker == place.worker)
        && on.os.is_none_or(|os| os == place.os)
        && on.tag.as_ref().is_none_or(|tag| place.tags.contains(tag))
        && on.kind.is_none_or(|kind| kind == place.kind)
}

/// Where in `rule`'s `on` the first table that names `place` stands; 0 without an `on`.
fn position(rule: &Rule, place: &Place) -> Option<usize> {
    match &rule.on {
        Some(on) => on.all().iter().position(|on| names(on, place)),
        None => Some(0),
    }
}

/// What the rules say of plugin `name`, which `once` says runs once, on `place`: where it
/// stands in the preference of the last rule that names the plugin, 0 with no such rule;
/// else why it may not run there.
pub fn plugin_on(rules: &[Rule], name: &str, once: bool, place: &Place) -> Result<usize, String> {
    let Some(rule) = rules.iter().rev().find(|rule| rule.places(name, once)) else {
        return Ok(0);
    };
    position(rule, place).ok_or_else(|| {
        rule.reason
            .clone()
            .unwrap_or_else(|| format!("a placement rule keeps {name} off {}", place.name))
    })
}

fn matches(rule: &Rule, place: &Place, harness: &str, start: &Start) -> bool {
    if !rule.harnesses().0.names(harness) || position(rule, place).is_none() {
        return false;
    }
    rule.login
        .iter()
        .all(|(provider, source)| start.logins.get(provider) == Some(source))
}

/// The rule deciding `start` of `harness` on `place`, when one denies it: the
/// last matching rule, if it denies.
pub fn denying<'a>(
    rules: Rules<'a>,
    place: &Place,
    harness: &str,
    start: &Start,
) -> Option<&'a Rule> {
    rules
        .rules
        .iter()
        .rev()
        .find(|rule| matches(rule, place, harness, start))
        .filter(|rule| rule.harnesses().1)
}

/// `logins` of a start of `harness` on `place`, where the ones in `fallen` fell
/// back to its own as the coordinator lacks them: one whose fall a rule denies
/// is the coordinator's again.
pub fn unfallen(
    rules: Rules<'_>,
    place: &Place,
    harness: &str,
    logins: Logins,
    fallen: &[LoginProvider],
) -> Logins {
    let mut start = Start { logins, pick: None };
    // Each round puts one back.
    while let Some(rule) = denying(rules, place, harness, &start) {
        let denied = fallen.iter().find(|login| {
            rule.login.get(login) == Some(&Login::Own)
                && start.logins.get(login) == Some(&Login::Own)
        });
        if let Some(login) = denied {
            start.logins.insert(*login, Login::Coordinator);
            continue;
        }
        // The rule names none of them, as where another's exception no longer
        // matches: the first that lets it start goes back, else all.
        for back in fallen.chunks(1).chain([fallen]) {
            let mut tried = start.clone();
            for login in back {
                tried.logins.insert(*login, Login::Coordinator);
            }
            if denying(rules, place, harness, &tried).is_none() {
                return tried.logins;
            }
        }
        break;
    }
    start.logins
}

/// Why `rule` denies `harness` on `place`: its `reason`, else one naming
/// the rule's config.
pub fn reason(rules: Rules<'_>, rule: &Rule, harness: &str, place: &Place) -> String {
    if let Some(reason) = &rule.reason {
        return reason.clone();
    }
    let logins: Vec<String> = rule
        .login
        .iter()
        .map(|(provider, source)| login_words(harness, *provider, *source))
        .collect();
    let with = if logins.is_empty() {
        String::new()
    } else {
        format!(" on {}", logins.join(" and "))
    };
    format!(
        "a placement rule in {} denies {harness}{with} on {}",
        rules.origin.config(),
        place.name
    )
}

/// A login as messages name it: "its own Claude login", "the coordinator's
/// Codex login", "omp's own login".
fn login_words(harness: &str, provider: LoginProvider, source: Login) -> String {
    if provider == LoginProvider::Native {
        return format!("{harness}'s own login");
    }
    let whose = match source {
        Login::Own => "its own",
        Login::Coordinator => "the coordinator's",
    };
    format!("{whose} {} login", provider.label())
}

/// What rules say of one harness on one place.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    /// Set: no start of it may run there, saying why (the reason of the rule
    /// denying its default start).
    pub denied: Option<String>,
    /// The offered logins it may not be picked on there, with why.
    pub logins: Vec<(LoginProvider, Login, String)>,
    /// What a start naming no login takes there: its default when allowed,
    /// else the first allowed, its default pick's provider first. None while
    /// it is denied.
    pub start: Option<Start>,
}

impl Verdict {
    /// Whether rules deny anything of it there.
    pub fn restricts(&self) -> bool {
        self.denied.is_some() || !self.logins.is_empty()
    }

    /// The source allowed for `provider` there: a denied pick says why.
    pub fn login_denied(&self, provider: LoginProvider, source: Login) -> Option<&str> {
        self.logins
            .iter()
            .find(|(p, s, _)| *p == provider && *s == source)
            .map(|(_, _, reason)| reason.as_str())
    }
}

/// `harness` on `place`, every start it can make enumerated.
pub fn verdict(rules: Rules<'_>, place: &Place, harness: &str, choices: &Choices) -> Verdict {
    let denial = |start: &Start| {
        denying(rules, place, harness, start).map(|rule| reason(rules, rule, harness, place))
    };
    let starts = choices.starts();
    let allowed: Vec<&Start> = starts
        .iter()
        .filter(|start| denial(start).is_none())
        .collect();
    if allowed.is_empty() {
        return Verdict {
            denied: Some(denial(&choices.defaults).unwrap_or_default()),
            ..Verdict::default()
        };
    }
    let logins = choices
        .offered
        .iter()
        .filter_map(|(provider, source)| {
            let why = denial(&choices.start(*provider, *source))?;
            Some((*provider, *source, why))
        })
        .collect();
    let default_pick = choices.defaults.pick;
    let start = allowed
        .iter()
        .find(|start| **start == &choices.defaults)
        .or_else(|| allowed.iter().find(|start| start.pick == default_pick))
        .or_else(|| allowed.first())
        .map(|start| (*start).clone());
    Verdict {
        denied: None,
        logins,
        start,
    }
}

/// Why a start that names its login is refused there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `harness_denied: claude may not run on mac: …`
    Harness(String),
    /// `login_denied: claude's own login may not be used on mac: …`
    Login(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Harness(text) => write!(f, "{HARNESS_DENIED}: {text}"),
            Self::Login(text) => write!(f, "{LOGIN_DENIED}: {text}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// The refusal of `harness` on `place` while no start of it may run there.
pub fn harness_refusal(harness: &str, place: &Place, why: &str) -> Refusal {
    Refusal::Harness(format!("{harness} may not run on {}: {why}", place.name))
}

/// `start`, its login named with its source, checked: never swapped for another, a denied
/// one is refused.
pub fn check(
    rules: Rules<'_>,
    place: &Place,
    harness: &str,
    choices: &Choices,
    start: &Start,
) -> Result<(), Refusal> {
    let Some(rule) = denying(rules, place, harness, start) else {
        return Ok(());
    };
    if let Some(why) = &verdict(rules, place, harness, choices).denied {
        return Err(harness_refusal(harness, place, why));
    }
    let why = reason(rules, rule, harness, place);
    // The login it names: the rule's own where it names one this start
    // takes, else the pick.
    let named = rule
        .login
        .iter()
        .map(|(provider, source)| (*provider, *source))
        .next()
        .or_else(|| start.picked());
    let what = match named {
        Some((provider, source)) => login_words(harness, provider, source)
            .replacen("its own", &format!("{harness}'s own"), 1)
            .replacen("the coordinator's", &format!("{harness}'s coordinator"), 1),
        None => format!("{harness}'s login"),
    };
    Err(Refusal::Login(format!(
        "{what} may not be used on {}: {why}",
        place.name
    )))
}

/// The start a create naming no login takes there, or why none may run.
pub fn default_start(
    rules: Rules<'_>,
    place: &Place,
    harness: &str,
    choices: &Choices,
) -> Result<Start, Refusal> {
    let verdict = verdict(rules, place, harness, choices);
    if let Some(why) = &verdict.denied {
        return Err(harness_refusal(harness, place, why));
    }
    Ok(verdict.start.unwrap_or_else(|| choices.defaults.clone()))
}

/// The start a create naming only the login's `provider` takes there: that
/// provider's configured source, or where rules deny it the first allowed one,
/// never another provider's. Refused as the configured one is when none may run.
pub fn provider_start(
    rules: Rules<'_>,
    place: &Place,
    harness: &str,
    choices: &Choices,
    provider: LoginProvider,
) -> Result<Start, Refusal> {
    let configured = Start {
        pick: Some(provider),
        ..choices.defaults.clone()
    };
    let refused = match check(rules, place, harness, choices, &configured) {
        Ok(()) => return Ok(configured),
        Err(refused) => refused,
    };
    choices
        .offered
        .iter()
        .filter(|(offered, _)| *offered == provider)
        .map(|(_, source)| choices.start(provider, *source))
        .find(|start| denying(rules, place, harness, start).is_none())
        .ok_or(refused)
}

/// The rules this worker applies, and whose: a joined worker's come from
/// its coordinator's shared layer (`shared.toml`), as its config loads
/// them; one working alone applies its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Active {
    pub rules: Vec<Rule>,
    pub origin: Option<Origin>,
}

impl Active {
    /// `config`'s rules: a joined worker's config holds its coordinator's
    /// (its shared layer), never its own.
    pub fn of(config: &crate::config::Config) -> Self {
        let origin = if config.coordinator.is_some() {
            Origin::Coordinator
        } else {
            Origin::Own
        };
        Self {
            rules: config.placement.clone(),
            origin: Some(origin),
        }
    }

    pub fn rules(&self) -> Rules<'_> {
        Rules {
            rules: &self.rules,
            origin: self.origin.unwrap_or(Origin::Own),
        }
    }
}

vendetta_instance::instance_local! {
    static ACTIVE: crate::config::Live<Active> = crate::config::Live::new();
}

/// Sets the rules from `config`: at the worker's start and each reload.
pub fn configure(config: &crate::config::Config) {
    ACTIVE.set(Active::of(config));
}

/// The rules in force: as configured, else (outside the worker) read from
/// the config now.
pub fn active() -> Active {
    match ACTIVE.get() {
        Some(active) => active.clone(),
        None => crate::config::load_current()
            .map(|config| Active::of(&config))
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::placement::{Harnesses, Ons};

    /// A joined worker never takes its own `[[placement]]`: not before its
    /// first shared layer arrives, not with one, and its rules are the
    /// coordinator's whatever `enrollment` says.
    #[test]
    fn a_joined_worker_never_uses_its_own_rules() {
        let dir =
            std::env::temp_dir().join(format!("vendetta-joined-rules-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let own = "[[placement]]\ndeny = '*'\n";
        std::fs::write(
            &path,
            format!("[coordinator]\nurl = 'https://c.example'\n{own}"),
        )
        .unwrap();
        let config = crate::config::Config::load(Some(path.clone())).unwrap();
        let active = Active::of(&config);
        assert!(active.rules.is_empty(), "{:?}", active.rules);
        assert_eq!(active.origin, Some(Origin::Coordinator));
        std::fs::write(dir.join("shared.toml"), "[[placement]]\ndeny = 'omp'\n").unwrap();
        let config = crate::config::Config::load(Some(path.clone())).unwrap();
        assert_eq!(Active::of(&config).rules.len(), 1);
        assert_eq!(config.placement[0].deny, Some(Harnesses::One("omp".into())));
        // Alone: its own rules.
        std::fs::write(&path, own).unwrap();
        let config = crate::config::Config::load(Some(path)).unwrap();
        assert_eq!(Active::of(&config).origin, Some(Origin::Own));
        assert_eq!(config.placement.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
    use LoginProvider::{Claude, Codex, Native};
    use std::collections::BTreeMap;

    fn rule(deny: bool, harnesses: &[&str], on: Option<On>) -> Rule {
        let named = Harnesses::Many(harnesses.iter().map(|h| (*h).to_owned()).collect());
        Rule {
            deny: deny.then(|| named.clone()),
            allow: (!deny).then_some(named),
            on: on.map(Into::into),
            ..Rule::default()
        }
    }

    fn mac() -> Place {
        Place {
            name: "mac".into(),
            worker: "mac".into(),
            os: Os::Macos,
            tags: vec!["laptop".into()],
            kind: Kind::Host,
        }
    }

    fn studio_box() -> Place {
        Place {
            name: "studio/box".into(),
            worker: "studio".into(),
            os: Os::Linux,
            tags: vec!["shared".into()],
            kind: Kind::Sandbox,
        }
    }

    fn own(rules: &[Rule]) -> Rules<'_> {
        Rules {
            rules,
            origin: Origin::Coordinator,
        }
    }

    /// claude: one Claude login, own by default, the coordinator's offered.
    fn claude() -> Choices {
        Choices {
            defaults: Start {
                logins: Logins::from([(Claude, Login::Own)]),
                pick: Some(Claude),
            },
            offered: vec![(Claude, Login::Own), (Claude, Login::Coordinator)],
        }
    }

    /// omp: Claude (picked by default) and Codex, both own, and its own.
    fn omp() -> Choices {
        Choices {
            defaults: Start {
                logins: Logins::from([
                    (Claude, Login::Own),
                    (Codex, Login::Own),
                    (Native, Login::Own),
                ]),
                pick: Some(Claude),
            },
            offered: vec![
                (Claude, Login::Own),
                (Claude, Login::Coordinator),
                (Codex, Login::Own),
                (Codex, Login::Coordinator),
                (Native, Login::Own),
            ],
        }
    }

    fn on_os(os: Os) -> Option<On> {
        Some(On {
            os: Some(os),
            ..On::default()
        })
    }

    /// A kept start is judged as it is, though no new one could start.
    #[test]
    fn a_start_no_rule_denies_goes_where_every_new_one_is_denied() {
        let rules = [Rule {
            login: BTreeMap::from([(Claude, Login::Own)]),
            ..rule(true, &["*"], None)
        }];
        let mut choices = omp();
        choices
            .offered
            .retain(|one| *one != (Claude, Login::Coordinator));
        let judged = verdict(own(&rules), &mac(), "omp", &choices);
        assert!(judged.denied.is_some(), "{judged:?}");
        let mut kept = choices.defaults.clone();
        assert!(check(own(&rules), &mac(), "omp", &choices, &kept).is_err());
        kept.logins.insert(Claude, Login::Coordinator);
        assert_eq!(check(own(&rules), &mac(), "omp", &choices, &kept), Ok(()));
    }

    /// A login that fell back goes back only where a rule denies it as its own.
    #[test]
    fn a_fallen_login_is_put_back_only_where_its_own_is_denied() {
        let both = Logins::from([(Claude, Login::Own), (Codex, Login::Own)]);
        let after = |denied: &[(LoginProvider, Login)], fallen: &[LoginProvider]| {
            let rules = [Rule {
                login: denied.iter().copied().collect(),
                ..rule(true, &["*"], None)
            }];
            let start = both.clone();
            let logins = unfallen(own(&rules), &mac(), "omp", start, fallen);
            [logins[&Claude], logins[&Codex]]
        };
        use Login::{Coordinator, Own};
        assert_eq!(
            after(&[(Claude, Own)], &[Claude, Codex]),
            [Coordinator, Own]
        );
        assert_eq!(after(&[(Claude, Own)], &[Codex]), [Own, Own]);
        assert_eq!(after(&[(Claude, Coordinator)], &[Claude]), [Own, Own]);
        assert_eq!(after(&[], &[Claude, Codex]), [Own, Own]);
    }

    /// Nor does a fall take a start out of the exception that allowed it.
    #[test]
    fn a_fallen_login_is_put_back_where_only_an_exception_allows_the_coordinators() {
        use Login::{Coordinator, Own};
        let after = |allowed: &[(LoginProvider, Login)]| {
            let rules = [
                rule(true, &["*"], None),
                Rule {
                    login: allowed.iter().copied().collect(),
                    ..rule(false, &["omp"], None)
                },
            ];
            let start = Logins::from([(Claude, Own), (Codex, Own)]);
            let logins = unfallen(own(&rules), &mac(), "omp", start, &[Claude, Codex]);
            [logins[&Claude], logins[&Codex]]
        };
        assert_eq!(after(&[(Claude, Coordinator)]), [Coordinator, Own]);
        assert_eq!(after(&[(Codex, Coordinator)]), [Own, Coordinator]);
        let both = [(Claude, Coordinator), (Codex, Coordinator)];
        assert_eq!(after(&both), [Coordinator, Coordinator]);
        // Nothing to put back lets it start: as it fell.
        assert_eq!(after(&[(Native, Coordinator)]), [Own, Own]);
    }

    #[test]
    fn default_allow_and_the_last_matching_rule_wins() {
        let place = mac();
        assert_eq!(
            verdict(own(&[]), &place, "claude", &claude()),
            Verdict {
                start: Some(claude().defaults),
                ..Verdict::default()
            }
        );
        let mut deny = rule(true, &["claude"], on_os(Os::Macos));
        deny.reason = Some("Claude stays off the Mac".into());
        let rules = [deny.clone()];
        let refused = verdict(own(&rules), &place, "claude", &claude());
        assert_eq!(refused.denied.as_deref(), Some("Claude stays off the Mac"));
        assert_eq!(
            check(own(&rules), &place, "claude", &claude(), &claude().defaults)
                .unwrap_err()
                .to_string(),
            "harness_denied: claude may not run on mac: Claude stays off the Mac"
        );
        // Other harnesses and places are untouched.
        assert!(!verdict(own(&rules), &place, "omp", &omp()).restricts());
        assert!(!verdict(own(&rules), &studio_box(), "claude", &claude()).restricts());
        // An allow after it wins; a deny after that wins again.
        let allow = rule(
            false,
            &["claude"],
            Some(On {
                worker: Some("mac".into()),
                ..On::default()
            }),
        );
        let rules = [deny.clone(), allow.clone()];
        assert!(!verdict(own(&rules), &place, "claude", &claude()).restricts());
        let rules = [deny, allow, rule(true, &["*"], None)];
        let all = verdict(own(&rules), &place, "omp", &omp());
        assert_eq!(
            all.denied.as_deref(),
            Some("a placement rule in the coordinator's config denies omp on mac")
        );
    }

    #[test]
    fn every_on_key_given_must_match() {
        let on = On {
            worker: Some("studio".into()),
            os: Some(Os::Linux),
            tag: Some("shared".into()),
            kind: Some(Kind::Sandbox),
        };
        let rules = [rule(true, &["claude"], Some(on.clone()))];
        assert!(
            verdict(own(&rules), &studio_box(), "claude", &claude())
                .denied
                .is_some()
        );
        for changed in [
            On {
                worker: Some("mac".into()),
                ..on.clone()
            },
            On {
                os: Some(Os::Macos),
                ..on.clone()
            },
            On {
                tag: Some("gpu".into()),
                ..on.clone()
            },
            On {
                kind: Some(Kind::Host),
                ..on.clone()
            },
        ] {
            let rules = [rule(true, &["claude"], Some(changed))];
            assert!(!verdict(own(&rules), &studio_box(), "claude", &claude()).restricts());
        }
    }

    #[test]
    fn a_list_of_places_matches_any_of_them() {
        let on = |worker: &str| On {
            worker: Some(worker.into()),
            ..On::default()
        };
        let mut both = rule(true, &["claude"], None);
        both.on = Some(Ons::Many(vec![on("mac"), on("studio")]));
        let denied = |worker: &str| {
            let place = Place {
                worker: worker.into(),
                ..mac()
            };
            let rules = [both.clone()];
            verdict(own(&rules), &place, "claude", &claude())
                .denied
                .is_some()
        };
        assert!(denied("mac") && denied("studio") && !denied("desk"));
    }

    #[test]
    fn the_last_rule_that_names_a_plugin_places_it_in_the_order_of_its_on() {
        let on = |worker: &str| On {
            worker: Some(worker.into()),
            ..On::default()
        };
        let plugins = |named: &str, on: Vec<On>, reason: Option<&str>| Rule {
            plugins: Some(Harnesses::One(named.into())),
            on: Some(Ons::Many(on)),
            reason: reason.map(str::to_owned),
            ..Rule::default()
        };
        let shared = On {
            tag: Some("shared".into()),
            ..On::default()
        };
        let rules = [
            plugins("*", vec![on("mac"), shared], None),
            plugins("ntfy", vec![on("studio")], Some("the server's alone")),
            rule(true, &["*"], None),
        ];
        let studio = Place {
            kind: Kind::Host,
            ..studio_box()
        };
        assert_eq!(plugin_on(&rules, "forges", true, &mac()), Ok(0));
        assert_eq!(plugin_on(&rules, "forges", true, &studio), Ok(1));
        assert_eq!(plugin_on(&rules, "ntfy", true, &studio), Ok(0));
        assert_eq!(
            plugin_on(&rules, "ntfy", true, &mac()),
            Err("the server's alone".into())
        );
        // One that runs on every computer is placed by its name alone.
        assert_eq!(plugin_on(&rules[1..], "usage", false, &mac()), Ok(0));
        let desk = Place {
            worker: "desk".into(),
            name: "desk".into(),
            tags: Vec::new(),
            ..mac()
        };
        assert_eq!(plugin_on(&rules, "usage", false, &desk), Ok(0));
        assert!(plugin_on(&rules, "forges", true, &desk).is_err());
        // A rule for plugins says nothing of harnesses.
        assert!(!verdict(own(&rules[..2]), &mac(), "ntfy", &claude()).restricts());
    }

    #[test]
    fn a_denied_login_moves_a_start_naming_none_and_refuses_one_naming_it() {
        let mut deny = rule(true, &["*"], on_os(Os::Macos));
        deny.login = BTreeMap::from([(Claude, Login::Own)]);
        let rules = [deny];
        let place = mac();
        // claude: its own login denied, the coordinator's taken instead.
        let found = verdict(own(&rules), &place, "claude", &claude());
        assert_eq!(found.denied, None);
        assert_eq!(found.logins, vec![(
            Claude,
            Login::Own,
            "a placement rule in the coordinator's config denies claude on its own Claude login on mac"
                .to_owned()
        )]);
        let taken = default_start(own(&rules), &place, "claude", &claude()).unwrap();
        assert_eq!(taken.picked(), Some((Claude, Login::Coordinator)));
        assert_eq!(
            check(own(&rules), &place, "claude", &claude(), &claude().defaults)
                .unwrap_err()
                .to_string(),
            "login_denied: claude's own Claude login may not be used on mac: a placement rule in \
             the coordinator's config denies claude on its own Claude login on mac"
        );
        // omp keeps its Claude pick, from the coordinator.
        let taken = default_start(own(&rules), &place, "omp", &omp()).unwrap();
        assert_eq!(taken.picked(), Some((Claude, Login::Coordinator)));
        assert_eq!(taken.logins[&Codex], Login::Own);
        // A harness using no Claude login never matches the rule.
        let codex = Choices {
            defaults: Start {
                logins: Logins::from([(Codex, Login::Own)]),
                pick: Some(Codex),
            },
            offered: vec![(Codex, Login::Own)],
        };
        assert!(!verdict(own(&rules), &place, "codex", &codex).restricts());
    }

    /// #487: a pick naming no source moves to its provider's other one, only.
    #[test]
    fn a_denied_pick_naming_only_its_provider_takes_that_providers_other_source() {
        use Login::{Coordinator, Own};
        let deny = |logins: &[(LoginProvider, Login)]| Rule {
            login: logins.iter().copied().collect(),
            ..rule(true, &["*"], None)
        };
        let pick = |rules: &[Rule]| provider_start(own(rules), &mac(), "omp", &omp(), Codex);
        let configured = pick(&[deny(&[(Codex, Coordinator)])]).unwrap();
        assert_eq!(configured, omp().start(Codex, Own));
        let moved = pick(&[deny(&[(Codex, Own)])]).unwrap();
        assert_eq!(moved, omp().start(Codex, Coordinator));
        // A start on Claude's is allowed, and not taken instead.
        let rules = [
            deny(&[(Codex, Coordinator)]),
            deny(&[(Codex, Own), (Claude, Own)]),
        ];
        let unnamed = default_start(own(&rules), &mac(), "omp", &omp()).unwrap();
        assert_eq!(unnamed.picked(), Some((Claude, Coordinator)));
        let refused = pick(&rules).unwrap_err();
        assert!(matches!(refused, Refusal::Login(_)), "{refused}");
    }

    #[test]
    fn a_routed_provider_matches_too_and_a_harness_is_denied_with_no_allowed_start() {
        // omp's routed Claude login is own whatever it picks: every start matches.
        let mut deny = rule(true, &["omp"], None);
        deny.login = BTreeMap::from([(Claude, Login::Own)]);
        let rules = [deny];
        let only_own = Choices {
            offered: vec![(Codex, Login::Own), (Native, Login::Own)],
            ..omp()
        };
        let found = verdict(own(&rules), &mac(), "omp", &only_own);
        assert!(found.denied.is_some());
        // With Claude from the coordinator offered, that pick is allowed.
        let found = verdict(own(&rules), &mac(), "omp", &omp());
        assert_eq!(found.denied, None);
        assert_eq!(
            found.start.unwrap().picked(),
            Some((Claude, Login::Coordinator))
        );
        // A rule with its own reason says it.
        let mut denied = rule(true, &["claude"], None);
        denied.login = BTreeMap::from([(Claude, Login::Coordinator)]);
        denied.reason = Some("no shared Claude here".into());
        let rules = [denied];
        let start = claude().start(Claude, Login::Coordinator);
        assert_eq!(
            check(own(&rules), &mac(), "claude", &claude(), &start)
                .unwrap_err()
                .to_string(),
            "login_denied: claude's coordinator Claude login may not be used on mac: no shared Claude here"
        );
    }

    #[test]
    fn a_harness_using_no_login_is_matched_by_rules_without_logins() {
        let bare = Choices::default();
        let rules = [rule(
            true,
            &["opencode"],
            Some(On {
                kind: Some(Kind::Sandbox),
                ..On::default()
            }),
        )];
        let found = verdict(own(&rules), &studio_box(), "opencode", &bare);
        assert!(found.denied.is_some());
        assert!(default_start(own(&rules), &mac(), "opencode", &bare).is_ok());
        let local = Rules {
            rules: &rules,
            origin: Origin::Own,
        };
        assert_eq!(
            verdict(local, &studio_box(), "opencode", &bare)
                .denied
                .as_deref(),
            Some("a placement rule in this worker's config denies opencode on studio/box")
        );
    }
}
