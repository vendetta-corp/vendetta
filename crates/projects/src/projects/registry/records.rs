//! Project record maintenance: naming, room-making, sweeping gone checkouts,
//! sandbox take-overs, merging sandbox reports, and record mutations.

use super::{
    GONE_FOR_MS, MAX_CHECKOUTS, MAX_NAME, MAX_RECORDS, Saved, chats_record, coordinated,
    forget_cached, now_ms, publish, update_in,
};
use anyhow::{Result, bail, ensure};
use std::{collections::BTreeSet, path::Path};
use vendetta_protocol::rpc::projects::{
    AUTO, CHATS_ID, Checkout, CheckoutState, HOST, ProjectRecord,
};

/// The records a sandbox of their own took over ([`take_over`]) though no
/// folder here moved: one with no checkout anywhere whose own container
/// (`placing::own_container`, the sandbox named after it) has its own
/// project. Each goes unless `keeps` (the record, that project) says
/// something names it, the sandbox's project taking its name and colour. A
/// coordinator, which never sees a folder move, files a take-over so. The ids
/// gone.
pub fn taken_over(
    records: &mut Vec<ProjectRecord>,
    keeps: &dyn Fn(&ProjectRecord, &ProjectRecord) -> bool,
) -> Vec<String> {
    let mut gone = Vec::new();
    loop {
        let found = records.iter().enumerate().find_map(|(index, record)| {
            if record.chats || !record.checkouts.is_empty() {
                return None;
            }
            let sandbox = vendetta_protocol::sandbox_name(&record.name)?;
            let mut owners = records.iter().enumerate().filter(|(_, other)| {
                other.id != record.id
                    && !other.chats
                    && vendetta_base::project_identity::sandbox_own(&other.id, &sandbox)
            });
            let (owner, project) = owners.next()?;
            (owners.next().is_none() && !keeps(record, project)).then_some((index, owner))
        });
        let Some((index, owner)) = found else {
            return gone;
        };
        let record = records.remove(index);
        let owner = if owner > index { owner - 1 } else { owner };
        let free = !records
            .iter()
            .enumerate()
            .any(|(other, known)| other != owner && known.name.eq_ignore_ascii_case(&record.name));
        let project = &mut records[owner];
        if free {
            project.name = record.name;
        }
        project.color = record.color;
        gone.push(record.id);
    }
}

/// A sandbox made from folder `path` here, a project's checkout, is that
/// project moved into it (`sandbox project add --existing`, #161): the folder is its own
/// project `id`'s now, on sandbox `place`, and a record it leaves with no
/// checkout anywhere goes, `id` taking its name and colour. Whether anything
/// changed.
pub(super) fn take_over(saved: &mut Saved, id: &str, path: &str, place: &str, now: i64) -> bool {
    let mut changed = false;
    let mut left: Option<(String, u32)> = None;
    for record in saved
        .projects
        .iter_mut()
        .filter(|record| record.id != id && !record.chats)
    {
        let before = record.checkouts.len();
        record
            .checkouts
            .retain(|checkout| !(checkout.own_host() && checkout.path == path));
        if record.checkouts.len() != before {
            changed = true;
            if record.checkouts.is_empty() {
                left = Some((record.name.clone(), record.color));
            }
        }
    }
    let Some((name, color)) = left else {
        return changed;
    };
    saved
        .projects
        .retain(|record| record.chats || record.id == id || record.name != name);
    match saved.projects.iter_mut().find(|record| record.id == id) {
        Some(record) => {
            record.name = name;
            record.color = color;
        }
        None => saved.projects.push(ProjectRecord {
            id: id.into(),
            name,
            color,
            default_place: place.into(),
            created_ms: now,
            ..ProjectRecord::default()
        }),
    }
    true
}

/// Gives each sandbox's own project numbered after its sandbox (`home-2` of
/// sandbox `home`), a number only a record holding the name then gave it,
/// the sandbox's name once no record holds it. Whether any changed.
fn sandbox_names(records: &mut [ProjectRecord]) -> bool {
    let mut changed = false;
    for index in 0..records.len() {
        let Some(place) =
            vendetta_base::project_identity::sandbox_of(&records[index].id).map(str::to_owned)
        else {
            continue;
        };
        let numbered = records[index]
            .name
            .strip_prefix(place.as_str())
            .and_then(|rest| rest.strip_prefix('-'))
            .is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n >= 2));
        let free = !place.eq_ignore_ascii_case(vendetta_protocol::CHATS)
            && !records
                .iter()
                .any(|record| record.name.eq_ignore_ascii_case(&place));
        if numbered && free {
            records[index].name = place;
            changed = true;
        }
    }
    changed
}

/// A name no other record has: `base`, else the remote's `owner/repo`, else
/// numbered.
pub(super) fn free_name(saved: &Saved, id: &str, base: &str) -> String {
    free_name_in(&saved.projects, id, base)
}

/// [`free_name`] among `records`.
pub fn free_name_in(records: &[ProjectRecord], id: &str, base: &str) -> String {
    let taken = |name: &str| {
        name.eq_ignore_ascii_case(vendetta_protocol::CHATS)
            || records
                .iter()
                .any(|record| record.name.eq_ignore_ascii_case(name))
    };
    let base: String = base
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect();
    let base = if base.is_empty() {
        "project".into()
    } else {
        base
    };
    if !taken(&base) {
        return base;
    }
    if let Some(path) = id
        .strip_prefix("git:")
        .and_then(|url| url.split_once('/'))
        .map(|(_, p)| p)
    {
        let parts: Vec<&str> = path.rsplit('/').take(2).collect();
        let owned = parts.into_iter().rev().collect::<Vec<_>>().join("/");
        if !taken(&owned) {
            return owned;
        }
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken(name))
        .unwrap_or(base)
}

pub(super) fn make_room(saved: &mut Saved) {
    while saved.projects.len() > MAX_RECORDS {
        let oldest = saved
            .projects
            .iter()
            .enumerate()
            .min_by_key(|(_, record)| {
                (
                    record
                        .checkouts
                        .iter()
                        .any(|c| c.state == CheckoutState::Present),
                    record
                        .checkouts
                        .iter()
                        .map(|c| c.seen_ms)
                        .max()
                        .unwrap_or(0),
                )
            })
            .map(|(index, _)| index);
        match oldest {
            Some(index) => {
                saved.projects.remove(index);
            }
            None => break,
        }
    }
}

/// Marks this worker's checkouts whose folder is gone, and forgets those gone
/// a week. One in the temporary folder `temp`, a test's or a scratch
/// clone's, is forgotten once gone. Whether anything changed.
fn sweep(saved: &mut Saved, now: i64, temp: &Path) -> bool {
    let mut changed = false;
    for record in &mut saved.projects {
        for checkout in &mut record.checkouts {
            if checkout.own_host()
                && checkout.state == CheckoutState::Present
                && !Path::new(&checkout.path).is_dir()
            {
                checkout.state = CheckoutState::Gone;
                changed = true;
            }
        }
        let before = record.checkouts.len();
        record.checkouts.retain(|checkout| {
            !checkout.own_host()
                || checkout.state == CheckoutState::Present
                || (now - checkout.seen_ms < GONE_FOR_MS
                    && !Path::new(&checkout.path).starts_with(temp))
        });
        changed |= record.checkouts.len() != before;
    }
    changed | drop_shadowed(&mut saved.projects)
}

/// Drops each gone checkout whose folder is present again, under any
/// record: a worktree reused, or a repository whose id moved. Whether any
/// went.
fn drop_shadowed(records: &mut [ProjectRecord]) -> bool {
    let present: BTreeSet<(String, String, String)> = records
        .iter()
        .flat_map(|record| &record.checkouts)
        .filter(|checkout| checkout.state == CheckoutState::Present)
        .map(|checkout| {
            (
                checkout.worker.clone(),
                checkout.place.clone(),
                checkout.path.clone(),
            )
        })
        .collect();
    let mut changed = false;
    for record in records {
        let before = record.checkouts.len();
        record.checkouts.retain(|checkout| {
            checkout.state == CheckoutState::Present
                || !present.contains(&(
                    checkout.worker.clone(),
                    checkout.place.clone(),
                    checkout.path.clone(),
                ))
        });
        changed |= record.checkouts.len() != before;
    }
    changed
}

/// Every record, Chats first, after a sweep of gone checkouts.
pub fn records() -> Result<Vec<ProjectRecord>> {
    // The places a checkout can be on: this worker and its configured sandboxes.
    let places = vendetta_people::people::sandboxes::settings(
        vendetta_base::config::running().map(ToOwned::to_owned),
    )
    .ok()
    .map(|settings| settings.projects.keys().cloned().collect::<Vec<_>>());
    records_in(
        &vendetta_protocol_rt::state_directory(),
        now_ms(),
        places.as_deref(),
        coordinated(),
        Some(&named_elsewhere),
        &std::env::temp_dir(),
    )
}

/// Whether something keeps a project's record though it has no checkout:
/// its trust, or a schedule naming it. Kept when that cannot be read.
fn named_elsewhere(id: &str) -> bool {
    let trusted =
        crate::projects::file::trust().map_or(true, |trust| trust.projects.contains_key(id));
    trusted
        || vendetta_scheduler::snapshot().map_or(true, |snapshot| {
            snapshot.records.iter().any(|record| {
                record
                    .schedule
                    .placement
                    .as_ref()
                    .is_some_and(|placement| placement.project_id == id)
            })
        })
}

/// A record nothing points at: a `local:` project with no checkout left
/// anywhere, which no place can clone (a `git:` one, or a sandbox project
/// with its origin, can, so it stays).
pub fn unused(record: &ProjectRecord) -> bool {
    !record.chats
        && record.id.starts_with("local:")
        && record.origin.is_none()
        && record.checkouts.is_empty()
}

pub(super) fn records_in(
    dir: &Path,
    now: i64,
    places: Option<&[String]>,
    coordinated: bool,
    named: Option<&dyn Fn(&str) -> bool>,
    temp: &Path,
) -> Result<Vec<ProjectRecord>> {
    let mut changed = false;
    let saved = update_in(dir, |saved| {
        changed = sweep(saved, now, temp);
        for record in &mut saved.projects {
            let before = record.checkouts.len();
            record.checkouts.retain(|checkout| {
                if !checkout.worker.is_empty() {
                    // Another worker's, kept only while this one is coordinated.
                    return coordinated;
                }
                // A sandbox no longer configured has no checkouts.
                checkout.place == HOST
                    || places.is_none_or(|places| places.contains(&checkout.place))
            });
            changed |= record.checkouts.len() != before;
        }
        if !coordinated && !(saved.places.is_empty() && saved.bindings.is_empty()) {
            saved.places.clear();
            saved.bindings.clear();
            changed = true;
        }
        // Alone, a record nothing names goes; coordinated, the
        // coordinator's records are kept as it holds them.
        if let Some(named) = named.filter(|_| !coordinated) {
            // The take-over first: an unused record it hands a name to would
            // otherwise go with its name, leaving the sandbox's `-2` (#185).
            changed |= !taken_over(&mut saved.projects, &|record, _| named(&record.id)).is_empty();
            let before = saved.projects.len();
            saved
                .projects
                .retain(|record| !unused(record) || named(&record.id));
            changed |= saved.projects.len() != before;
            changed |= sandbox_names(&mut saved.projects);
        }
        changed
    })?;
    if changed {
        forget_cached();
        publish();
    }
    let mut records = saved.projects;
    if !records.iter().any(|record| record.id == CHATS_ID) {
        records.push(chats_record());
    }
    records.sort_by_key(|record| record.id != CHATS_ID);
    Ok(records)
}

/// What `project_set` changes; each field given is set.
pub struct Change<'a> {
    pub name: Option<&'a str>,
    pub default_place: Option<&'a str>,
}

pub(super) fn set_in(dir: &Path, id: &str, change: &Change) -> Result<ProjectRecord> {
    let mut result = Err(anyhow::anyhow!(
        "{}: no project has the id {id}",
        vendetta_protocol::rpc::projects::refusals::UNKNOWN
    ));
    update_in(dir, |saved| {
        result = change_in(&mut saved.projects, id, change);
        result.is_ok()
    })?;
    result
}

/// Sets `change` on record `id` of `records`, as `project_set` may: the
/// record as it is now. The coordinator's records take it the same way.
pub fn change_in(
    records: &mut Vec<ProjectRecord>,
    id: &str,
    change: &Change,
) -> Result<ProjectRecord> {
    if let Some(name) = change.name {
        ensure!(
            !name.trim().is_empty()
                && name.len() <= MAX_NAME
                && !name.chars().any(char::is_control)
                && !name.contains('\0'),
            "Invalid project name"
        );
        // How lists name another person's project.
        ensure!(
            !name.contains(vendetta_app_wire::SHARED_BY),
            "A project's name cannot hold \" · \", which sets off who shares it"
        );
    }
    if id == CHATS_ID && !records.iter().any(|record| record.id == CHATS_ID) {
        records.push(chats_record());
    }
    let clash = change.name.is_some_and(|name| {
        name.eq_ignore_ascii_case(vendetta_protocol::CHATS) && id != CHATS_ID
            || records
                .iter()
                .any(|record| record.id != id && record.name.eq_ignore_ascii_case(name))
    });
    let Some(record) = records.iter_mut().find(|record| record.id == id) else {
        bail!(
            "{}: no project has the id {id}",
            vendetta_protocol::rpc::projects::refusals::UNKNOWN
        );
    };
    ensure!(!clash, "Another project is named that");
    ensure!(
        !(record.chats && change.name.is_some()),
        "Chats keeps its name"
    );
    if let Some(name) = change.name {
        record.name = name.trim().into();
    }
    match change.default_place {
        // No computer more than another: the default stays for launches that name none.
        Some(AUTO) => record.pinned = false,
        Some(place) => {
            record.default_place = place.into();
            record.pinned = true;
        }
        None => {}
    }
    Ok(record.clone())
}

/// Files what sandbox `place` reports of its projects (its own worker's
/// records, made this place's by `sandboxes::places`): each checkout of it on
/// `place`, a record made for a project new here (by default on `place`),
/// and every other checkout on `place` forgotten, since the sandbox says
/// what it has.
pub fn merge_place(place: &str, reported: &[ProjectRecord], repo: Option<&str>) -> Result<()> {
    if merge_from(
        &vendetta_protocol_rt::state_directory(),
        place,
        reported,
        repo,
        now_ms(),
    )? {
        forget_cached();
        publish();
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn merge_in(
    dir: &Path,
    place: &str,
    reported: &[ProjectRecord],
    now: i64,
) -> Result<bool> {
    merge_from(dir, place, reported, None, now)
}

/// [`merge_place`]: `repo`, the folder here the sandbox was made from, is
/// its own project's, which takes over the record that held it.
pub(super) fn merge_from(
    dir: &Path,
    place: &str,
    reported: &[ProjectRecord],
    repo: Option<&str>,
    now: i64,
) -> Result<bool> {
    ensure!(place != HOST, "A sandbox's checkouts are on its own place");
    // One its own sweep keeps as gone, though present again, is not filed.
    let mut reported = reported.to_vec();
    drop_shadowed(&mut reported);
    let reported = reported.as_slice();
    let mut changed = false;
    update_in(dir, |saved| {
        // Compared whole: two reports of one project set its checkouts in turn
        // and end as they were, which each worker would be told of every pass.
        let before = saved.projects.clone();
        if let Some(repo) = repo
            && let Some(own) = reported
                .iter()
                .find(|record| vendetta_base::project_identity::sandbox_own(&record.id, place))
        {
            take_over(saved, &own.id, repo, place, now);
        }
        for record in reported.iter().filter(|record| !record.chats) {
            let checkouts: Vec<Checkout> = record
                .checkouts
                .iter()
                .filter(|checkout| checkout.place == place)
                .take(MAX_CHECKOUTS)
                .cloned()
                .map(|checkout| Checkout {
                    worker: String::new(),
                    ..checkout
                })
                .collect();
            if checkouts.is_empty() {
                continue;
            }
            if !saved.projects.iter().any(|known| known.id == record.id) {
                let name = free_name(saved, &record.id, &record.name);
                saved.projects.push(ProjectRecord {
                    id: record.id.clone(),
                    name,
                    default_place: place.into(),
                    created_ms: now,
                    origin: record.origin.clone(),
                    ..ProjectRecord::default()
                });
                make_room(saved);
            }
            let Some(known) = saved
                .projects
                .iter_mut()
                .find(|known| known.id == record.id)
            else {
                continue;
            };
            if record.origin.is_some() {
                known.origin.clone_from(&record.origin);
            }
            let mut mine: Vec<Checkout> = known
                .checkouts
                .iter()
                .filter(|checkout| checkout.place != place || !checkout.worker.is_empty())
                .cloned()
                .collect();
            // Where they stood: another place's own merge, or a sync, would
            // else move its own back, and each of them count as a change.
            let at = known
                .checkouts
                .iter()
                .position(|checkout| checkout.place == place && checkout.worker.is_empty())
                .unwrap_or(mine.len());
            mine.splice(at..at, checkouts);
            mine.truncate(MAX_CHECKOUTS);
            known.checkouts = mine;
        }
        // What it no longer reports, it no longer has.
        let ids: Vec<&str> = reported.iter().map(|record| record.id.as_str()).collect();
        for known in &mut saved.projects {
            if ids.contains(&known.id.as_str()) {
                continue;
            }
            known
                .checkouts
                .retain(|checkout| checkout.place != place || !checkout.worker.is_empty());
        }
        // A sandbox runs only its own project and what it holds: a default
        // on it of any other project runs here again.
        for known in &mut saved.projects {
            if known.default_place == place
                && !vendetta_base::project_identity::sandbox_own(&known.id, place)
                && !known
                    .checkouts
                    .iter()
                    .any(|checkout| checkout.place == place && checkout.worker.is_empty())
            {
                known.default_place = HOST.into();
                known.pinned = false;
            }
        }
        changed = saved.projects != before;
        changed
    })?;
    Ok(changed)
}
