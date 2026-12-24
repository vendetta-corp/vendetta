//! Which repositories a run can start of now, and why not, for people.

use crate::{
    WORKFLOW,
    gh::{Gh, at_once},
    repository::Repository,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};
use vendetta_provision::{VmSupport, host::Runnable};

/// Each of `urls` on GitHub, asked about in one request; those that could run
/// are then asked whether Actions and the workflow are on.
pub fn check(gh: &Gh, urls: Vec<String>, until: Instant) -> Runnable {
    let mut found: BTreeMap<Repository, Vec<String>> = BTreeMap::new();
    for url in urls {
        if let Some(repository) = Repository::parse(&url) {
            found.entry(repository).or_default().push(url);
        }
    }
    if found.is_empty() {
        return Runnable::new();
    }
    let repositories: Vec<&Repository> = found.keys().collect();
    let about = about(gh, &repositories, until);
    let asked: Vec<_> = repositories.into_iter().enumerate().collect();
    let reasons = at_once(&asked, |(index, repository)| match &about {
        Ok(about) => match in_the_way(&about[*index], repository) {
            Some(reason) => Some(reason),
            None => switched_off(gh, &about[*index], repository, until)
                .unwrap_or_else(|error| Some(format!("{error:#}"))),
        },
        Err(error) => Some(format!("{error:#}")),
    });
    let each = found.into_values().zip(reasons);
    each.flat_map(|(urls, reason)| {
        let support = VmSupport {
            available: reason.is_none(),
            reason,
        };
        urls.into_iter().map(move |url| (url, support.clone()))
    })
    .collect()
}

/// What GitHub says of each repository, in their order; null for one it does
/// not show.
fn about(gh: &Gh, repositories: &[&Repository], until: Instant) -> Result<Vec<Value>> {
    let file = json!(format!("HEAD:.github/workflows/{WORKFLOW}"));
    let asked: String = repositories
        .iter()
        .enumerate()
        .map(|(index, repository)| {
            let (owner, name) = repository.owner_and_name();
            format!(
                "r{index}: repository(owner: {}, name: {}) {{ isArchived viewerPermission \
                 defaultBranchRef {{ name }} object(expression: {file}) {{ __typename }} }} ",
                json!(owner),
                json!(name),
            )
        })
        .collect();
    let body = json!({"query": format!("{{ {asked}}}")});
    let answer = gh.post("graphql", &body, until)?.ok()?;
    if answer["data"].is_null() {
        let said = answer["errors"][0]["message"].as_str();
        anyhow::bail!("GitHub: {}", said.unwrap_or("no answer"));
    }
    Ok((0..repositories.len())
        .map(|index| answer["data"][format!("r{index}")].clone())
        .collect())
}

/// Why no run of `repository` can start, from what GitHub says `about` it.
fn in_the_way(about: &Value, repository: &Repository) -> Option<String> {
    if about.is_null() {
        return Some(format!(
            "GitHub has no {repository}, or does not show it to gh's login on this worker"
        ));
    }
    if about["isArchived"] == true {
        return Some(format!("{repository} is archived"));
    }
    if !matches!(
        about["viewerPermission"].as_str(),
        Some("ADMIN" | "MAINTAIN" | "WRITE")
    ) {
        return Some(format!(
            "gh's login on this worker may not start workflows in {repository}: that takes write access"
        ));
    }
    if about["object"].is_null() {
        let branch = about["defaultBranchRef"]["name"].as_str();
        return Some(format!(
            "{repository} has no .github/workflows/{WORKFLOW} on its default branch{}",
            branch.map(|name| format!(", {name}")).unwrap_or_default()
        ));
    }
    None
}

/// Why, when Actions or the workflow is switched off.
fn switched_off(
    gh: &Gh,
    about: &Value,
    repository: &Repository,
    until: Instant,
) -> Result<Option<String>> {
    let api = repository.api();
    // GitHub tells it to admins alone; anyone else hears it from `create`.
    if about["viewerPermission"] == "ADMIN" {
        let answer = gh.get(&format!("{api}/actions/permissions"), until)?;
        if answer.status == 200 && answer.body["enabled"] == false {
            return Ok(Some(format!(
                "GitHub Actions is switched off in {repository}'s settings"
            )));
        }
    }
    let answer = gh.get(&format!("{api}/actions/workflows/{WORKFLOW}"), until)?;
    if answer.status == 404 {
        return Ok(Some(format!(
            "GitHub Actions does not list {WORKFLOW} of {repository}: Actions may be switched off \
             there, or the file is new"
        )));
    }
    let workflow = answer.ok()?;
    Ok((workflow["state"] != "active")
        .then(|| format!("The workflow {WORKFLOW} is switched off in {repository}'s Actions tab")))
}
