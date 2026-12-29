//! The owner's workflows for a harness that takes them at launch
//! (`launch_instructions`, Codex): the arguments that carry them at a start
//! and at each resume, and which processes and conversations already have
//! them, so no preamble repeats them. Never in the launch journal: a resume
//! composes them again.
use super::resolve;
use std::sync::Mutex;
use vendetta_protocol::rpc::workflows::Role;

/// The most workflow text a launch carries: a tmux command is at most
/// 16 KiB whole. Longer text goes ahead of the first prompt instead.
const MAX: usize = 8 * 1024;

vendetta_instance::instance_local! {
    /// The processes and conversations whose launch carried text with this
    /// digest, by key.
    static CARRIED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
}

/// `roles`, with the base role of the named role `named` added, when a
/// workflow applying in `project` declares it.
pub fn with_base(project: &str, mut roles: Vec<Role>, named: Option<&str>) -> Vec<Role> {
    let Some((_, role)) = named.and_then(|name| resolve::named_role(project, name)) else {
        return roles;
    };
    let base = role.base.unwrap_or(Role::Member);
    if !roles.contains(&base) {
        roles.retain(|role| *role != Role::Agent);
        roles.push(base);
        roles.sort_by_key(|role| Role::ALL.iter().position(|all| all == role));
    }
    roles
}

/// The roles of the conversation `key` by its teams alone: the Master is
/// never launched this way.
pub(crate) fn roles_of(key: &str) -> Vec<Role> {
    let teams = vendetta_agents::agents::teams::current();
    let mut roles = Vec::new();
    if teams.is_manager(key) {
        roles.push(Role::Manager);
    }
    if !teams.managers_of(key).is_empty() {
        roles.push(Role::Member);
    }
    if roles.is_empty() {
        roles.push(Role::Agent);
    }
    roles
}

/// The composed workflow text and digest for `roles` and `named` in `project`, or
/// none when nothing applies. Used for headless launches, which pass it to `initialize`.
pub fn text(project: &str, roles: &[Role], named: Option<&str>) -> Option<(String, String)> {
    let roles = with_base(project, roles.to_vec(), named);
    let named: Vec<String> = named.map(str::to_owned).into_iter().collect();
    let effective = resolve::effective(project, &roles, &named);
    (!effective.text.is_empty()).then_some((effective.text, effective.digest))
}

/// Runs `launch` with the composed workflow text handed to any headless keeper it
/// starts (when `headless` is true), returning `(result, digest)` so the caller can
/// note [`carried`] once the launched agent's key is known.
pub fn with_headless<T>(
    headless: bool,
    project: &str,
    roles: &[Role],
    named: Option<&str>,
    launch: impl FnOnce() -> T,
) -> (T, Option<String>) {
    let (instructions, digest) = match headless.then(|| text(project, roles, named)).flatten() {
        Some((text, digest)) => (Some(text), Some(digest)),
        None => (None, None),
    };
    let result = vendetta_agents::terminals::headless::with_instructions(instructions, launch);
    (result, digest)
}

/// Like [`with_headless`], taking roles and named role from an existing `conversation`.
pub fn with_headless_conversation<T>(
    headless: bool,
    project: &str,
    conversation: &str,
    launch: impl FnOnce() -> T,
) -> (T, Option<String>) {
    let named = super::assigned::of(conversation, "");
    with_headless(
        headless,
        project,
        &roles_of(conversation),
        named.as_deref(),
        launch,
    )
}

/// The arguments that give `provider`'s new process in `project` its
/// workflows for `roles` and `named`, and their digest; none when it takes
/// none at launch, none apply, or they are too long for one.
pub fn arguments(
    provider: &str,
    project: &str,
    roles: &[Role],
    named: Option<&str>,
) -> Option<(Vec<String>, String)> {
    if !vendetta_agents::agents::harness::capabilities(provider).launch_instructions {
        return None;
    }
    let roles = with_base(project, roles.to_vec(), named);
    let named: Vec<String> = named.map(str::to_owned).into_iter().collect();
    let effective = resolve::effective(project, &roles, &named);
    if effective.text.is_empty() || effective.text.len() > MAX {
        return None;
    }
    let arguments =
        vendetta_agents::agents::harnesses::instructions_arguments(provider, &effective.text)
            .inspect_err(|error| eprintln!("{provider} took no workflows at launch: {error:#}"))
            .ok()?;
    Some((arguments, effective.digest))
}

/// Notes that `key`'s launch carried text with `digest`.
pub fn carried(key: &str, digest: &str) {
    let mut carried = CARRIED.lock().unwrap_or_else(|poison| poison.into_inner());
    carried.retain(|(held, _)| held != key);
    if carried.len() >= 512 {
        carried.remove(0);
    }
    carried.push((key.to_owned(), digest.to_owned()));
}

/// Whether a launch of any of `keys` carried text with `digest`.
pub fn has(keys: &[&str], digest: &str) -> bool {
    let carried = CARRIED.lock().unwrap_or_else(|poison| poison.into_inner());
    carried
        .iter()
        .any(|(key, held)| held == digest && keys.contains(&key.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_remembers_what_it_carried_by_key() {
        carried("process-a", "d1");
        assert!(has(&["process-a"], "d1"));
        assert!(!has(&["process-a"], "d2"), "another text is not carried");
        carried("process-a", "d2");
        assert!(!has(&["process-a"], "d1"), "a key holds its latest launch");
        assert!(has(&["other", "process-a"], "d2"));
    }
}
