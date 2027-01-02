//! The owner's skills (docs/skills-and-tools.md): review, install, update,
//! list and remove. The worker the owner is on fetches and scans the source
//! with its own git login and sends the files, with their commit, to the
//! library: the coordinator's tools plugin over the link, or this worker's
//! own with no coordinator (`crate::tools::pipe::library`).

use super::*;
use std::{collections::BTreeMap, time::Duration};
use vendetta_base::source::Source;
use vendetta_library::{
    File,
    entries::{Library, McpEntry, SkillEntry},
    files,
    source::{self, Candidate, Fetched},
    wire,
};
use vendetta_protocol::rpc::library::{
    Confirmed, Gets, McpAdd, McpImport, McpImported, McpList, McpListing, McpLoginBegin,
    McpLoginFinish, McpLoginStarted, McpRemove, McpRow, McpState, ReviewedFile, ReviewedSkill,
    SkillImport, SkillImported, SkillInstall, SkillList, SkillListing, SkillRemove, SkillReview,
    SkillReviewed, SkillRow, SkillUpdate, SkillsInstalled, SkipSet, Skipped, SkippedImport,
};
use vendetta_protocol::rpc::plugins::Done;

pub(super) const METHODS: &[Method] = &[
    ("skill_review", skill_review),
    ("skill_install", skill_install),
    ("skill_update", skill_update),
    ("skill_remove", skill_remove),
    ("skill_list", skill_list),
    ("mcp_add", mcp_add),
    ("mcp_remove", mcp_remove),
    ("mcp_list", mcp_list),
    ("mcp_login_begin", mcp_login_begin),
    ("mcp_login_finish", mcp_login_finish),
    ("skill_import", skill_import),
    ("mcp_import", mcp_import),
    ("skip_set", skip_set),
];

/// How long one call to the library may take: a skill's files cross it.
const CALL: Duration = Duration::from_secs(60);

fn staging() -> std::path::PathBuf {
    vendetta_protocol_rt::data_directory().join("skills-staging")
}

/// One call to the library, its files with it.
fn call(request: Value, files: &[File]) -> Result<(Value, Vec<File>)> {
    let stream = crate::tools::pipe::library()?;
    stream.set_read_timeout(Some(CALL))?;
    stream.set_write_timeout(Some(CALL))?;
    wire::call(stream, &request, files)
}

fn library() -> Result<Library> {
    let (reply, _) = call(json!({"op": "list"}), &[])?;
    serde_json::from_value(reply["library"].clone()).context("The library's listing")
}

fn row(entry: &SkillEntry) -> SkillRow {
    SkillRow {
        name: entry.name.clone(),
        description: entry.description.clone(),
        hash: entry.hash.clone(),
        bytes: entry.bytes,
        source: entry.source().map(|source| source.text),
        git_ref: entry.git_ref.clone(),
        commit: entry.commit.clone(),
        live: entry
            .live
            .as_ref()
            .map(|live| format!("{}:{}", live.worker, live.path)),
        builtin: entry.builtin,
        gets: Gets::default(),
    }
}

/// Who gets `what` of the library, from the skips and the sharing store.
fn gets(skip: &[String], store: &vendetta_people::people::sharing::Store, what: &str) -> Gets {
    use vendetta_people::people::sharing::{To, What};
    let skipped = skip.iter().any(|name| name == what);
    let mut to: Vec<String> = Vec::new();
    for entry in &store.entries {
        if entry.to == To::Host {
            continue;
        }
        let label = match (&entry.what, what.split_once(':')) {
            (What::Skill(name), Some(("skill", wanted))) if name == wanted => entry.to.to_string(),
            (What::Mcp(name), Some(("mcp", wanted))) if name == wanted => entry.to.to_string(),
            (What::Tool { server, .. }, Some(("mcp", wanted))) if server == wanted => {
                format!("{} (some tools)", entry.to)
            }
            _ => continue,
        };
        if !to.contains(&label) {
            to.push(label);
        }
    }
    Gets {
        host: !skipped,
        skipped,
        to,
    }
}

fn sharing() -> vendetta_people::people::sharing::Store {
    vendetta_people::people::sharing::store::read(&vendetta_people::people::sharing::admin_state())
        .unwrap_or_default()
}

fn skip_set(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    let args: SkipSet = serde_json::from_value(arguments)?;
    let (reply, _) = call(
        json!({"op": "set_skip", "add": args.add, "remove": args.remove}),
        &[],
    )?;
    Ok(serde_json::to_value(Skipped {
        skip: serde_json::from_value(reply["skip"].clone()).context("The library's skips")?,
    })?)
}

/// `source` read. One given without a login, as a listing shows it, has that
/// of the installed skill it names ([`Source::signed_in`]).
fn fetched(source: &str, git_ref: Option<&str>, live: bool, library: &Library) -> Result<Fetched> {
    if live {
        source::read_live(source)
    } else {
        source::fetch(
            &Source::parse(source, git_ref)?.signed_in(sources(library)),
            &staging(),
        )
    }
}

/// What every installed skill was given with.
fn sources(library: &Library) -> impl Iterator<Item = (Source, i64)> {
    let skills = library.skills.iter();
    skills.filter_map(|skill| Some((skill.source()?, skill.installed_ms)))
}

/// A live folder to install: no folder it holds a skill in is one a harness scans
/// (a parent such as `~/.claude` holds them below it).
fn installable(
    source: &str,
    git_ref: Option<&str>,
    live: bool,
    library: &Library,
) -> Result<Fetched> {
    let fetched = fetched(source, git_ref, live, library)?;
    if live {
        let (home, config) = vendetta_library::import::homes()?;
        for skill in &fetched.skills {
            vendetta_library::import::refuse_harness_folder(&skill.folder, &home, &config)?;
        }
        vendetta_library::import::refuse_harness_folder(
            std::path::Path::new(&fetched.text),
            &home,
            &config,
        )?;
    }
    Ok(fetched)
}

fn confirms(confirm: &[Confirmed]) -> Vec<(String, String)> {
    confirm
        .iter()
        .map(|file| (file.path.clone(), file.sha256.clone()))
        .collect()
}

fn text_pairs(files: &[File]) -> Vec<(String, String)> {
    files
        .iter()
        .map(|file| {
            (
                file.path.clone(),
                String::from_utf8(file.bytes.clone())
                    .unwrap_or_else(|_| format!("(binary, sha256 {})", file.sha256())),
            )
        })
        .collect()
}

fn reviewed(skill: &Candidate, library: &Library) -> Result<ReviewedSkill> {
    let installed = library.skill(&skill.name);
    let changes = match installed {
        Some(entry) if entry.hash != skill.hash && !entry.builtin => {
            let (_, before) = call(json!({"op": "get", "name": skill.name}), &[])?;
            vendetta_projects::workflows::store::changes(
                &text_pairs(&before),
                &text_pairs(&skill.files),
            )
        }
        _ => Vec::new(),
    };
    Ok(ReviewedSkill {
        name: skill.name.clone(),
        folder: skill.within.clone(),
        description: skill.description.clone(),
        hash: skill.hash.clone(),
        bytes: files::total(&skill.files),
        files: skill
            .files
            .iter()
            .map(|file| ReviewedFile {
                path: file.path.clone(),
                sha256: file.sha256(),
                bytes: file.bytes.len() as u64,
                text: String::from_utf8(file.bytes.clone()).ok(),
                flagged: skill
                    .flags
                    .iter()
                    .find(|flag| flag.path == file.path)
                    .map(|flag| flag.reason.clone()),
            })
            .collect(),
        installed: installed.map(row),
        changes,
    })
}

/// A source's skills read whole: anyone may read before the owner decides.
fn skill_review(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: SkillReview = serde_json::from_value(arguments)?;
    let library = library()?;
    let fetched = fetched(&args.source, args.git_ref.as_deref(), args.live, &library)?;
    Ok(serde_json::to_value(SkillReviewed {
        source: fetched.text.clone(),
        git_ref: fetched.git_ref.clone(),
        commit: fetched.commit.clone(),
        skills: fetched
            .skills
            .iter()
            .map(|skill| reviewed(skill, &library))
            .collect::<Result<_>>()?,
    })?)
}

fn put(skill: &Candidate, fetched: &Fetched, mode: &str, live: bool) -> Result<SkillEntry> {
    let request = json!({
        "name": skill.name,
        "mode": mode,
        "description": skill.description,
        "source": (!live).then_some(&fetched.given),
        "ref": fetched.git_ref,
        "commit": fetched.commit,
        "live_path": live.then(|| skill.folder.display().to_string()),
        "hash": skill.hash,
    });
    let (reply, _) = call(json!({"op": "put_skill", "request": request}), &skill.files)?;
    serde_json::from_value(reply["entry"].clone()).context("The library's entry")
}

fn skill_install(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    let args: SkillInstall = serde_json::from_value(arguments)?;
    let library = library()?;
    let fetched = installable(&args.source, args.git_ref.as_deref(), args.live, &library)?;
    if !args.live {
        let commit = args
            .commit
            .as_deref()
            .context("Name the commit you reviewed (`commit`)")?;
        fetched.at(commit)?;
    }
    let picks = fetched.pick(&args.names)?;
    let confirmed = confirms(&args.confirm);
    // All or none: a refusal on the last skill leaves the first uninstalled.
    source::unique(picks.iter().map(|skill| skill.name.as_str()))?;
    for skill in &picks {
        source::confirmed(skill, &confirmed)?;
        ensure!(
            library.skill(&skill.name).is_none(),
            "{} is already in the library: `vendetta skill update {}` moves it",
            skill.name,
            skill.name
        );
    }
    let mut installed = Vec::new();
    for skill in picks {
        let entry = put(skill, &fetched, "install", args.live)?;
        if args.live {
            live::watch(&entry.name, &skill.folder, &skill.own(&confirmed))?;
        }
        installed.push(row(&entry));
    }
    Ok(serde_json::to_value(SkillsInstalled { installed })?)
}

fn skill_update(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    let args: SkillUpdate = serde_json::from_value(arguments)?;
    let library = library()?;
    let entry = library
        .skill(&args.name)
        .with_context(|| format!("No skill {}", args.name))?;
    ensure!(
        !entry.builtin,
        "{} is built in: Vendetta updates it with itself",
        args.name
    );
    let source = entry
        .source()
        .with_context(|| format!("{} is read live: there is nothing to fetch", args.name))?;
    let fetched = source::fetch(&source, &staging())?;
    fetched.at(&args.commit)?;
    let skill = fetched
        .pick(std::slice::from_ref(&args.name))
        .with_context(|| {
            format!(
                "{} no longer holds {}: remove it or install another",
                source.text, args.name
            )
        })?;
    let skill = skill[0];
    source::confirmed(skill, &confirms(&args.confirm))?;
    Ok(serde_json::to_value(row(&put(
        skill, &fetched, "update", false,
    )?))?)
}

fn skill_remove(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    let args: SkillRemove = serde_json::from_value(arguments)?;
    call(json!({"op": "remove_skill", "name": args.name}), &[])?;
    live::forget(&args.name);
    Ok(serde_json::to_value(Done {})?)
}

fn skill_list(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: SkillList = serde_json::from_value(arguments)?;
    let library = library()?;
    let store = sharing();
    Ok(serde_json::to_value(SkillListing {
        revision: library.revision,
        skip: library.skip.clone(),
        skills: library
            .skills
            .iter()
            .map(|entry| SkillRow {
                gets: gets(&library.skip, &store, &format!("skill:{}", entry.name)),
                ..row(entry)
            })
            .collect(),
    })?)
}

fn mcp_row(entry: &McpEntry) -> McpRow {
    McpRow {
        name: entry.name.clone(),
        url: vendetta_library::mcp::shown_url(&entry.url),
        headers: entry.headers.clone(),
        oauth: entry.oauth,
        state: McpState::default(),
        gets: Gets::default(),
    }
}

fn mcp_add(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    let args: McpAdd = serde_json::from_value(arguments)?;
    // Refused here too, so the owner sees the reason before the library does.
    vendetta_library::mcp::from_add(&args)?;
    let (reply, _) = call(json!({"op": "add_mcp", "request": args}), &[])?;
    let entry: McpEntry =
        serde_json::from_value(reply["entry"].clone()).context("The library's entry")?;
    Ok(serde_json::to_value(mcp_row(&entry))?)
}

fn mcp_remove(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    let args: McpRemove = serde_json::from_value(arguments)?;
    call(json!({"op": "remove_mcp", "name": args.name}), &[])?;
    Ok(serde_json::to_value(Done {})?)
}

/// The library and each server's state, as the library's gateway knows
/// it. When that plugin does not answer, the library it last kept on this
/// host, no state, and why; a coordinator's library is not here to read.
fn servers() -> Result<(Library, BTreeMap<String, McpState>, Option<String>)> {
    let error = match call(json!({"op": "list"}), &[]) {
        Ok((reply, _)) => {
            let library = serde_json::from_value(reply["library"].clone())
                .context("The library's listing")?;
            // A state this worker does not know is that server's alone.
            let states = reply["states"].as_object().map(|states| {
                states
                    .iter()
                    .filter_map(|(name, state)| {
                        Some((name.clone(), serde_json::from_value(state.clone()).ok()?))
                    })
                    .collect()
            });
            let older = states.is_none().then(|| {
                "The library plugin is an older version that does not say: update Vendetta where it runs"
                    .to_owned()
            });
            return Ok((library, states.unwrap_or_default(), older));
        }
        Err(error) => error,
    };
    let kept = vendetta_protocol_rt::state_directory().join("tools/library.json");
    if !vendetta_base::enrollment::enrolled()
        && kept.is_file()
        && let Ok(library) = Library::load(&kept)
    {
        return Ok((library, BTreeMap::new(), Some(format!("{error:#}"))));
    }
    Err(error.context("The MCP servers and their state are unknown"))
}

fn mcp_list(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: McpList = serde_json::from_value(arguments)?;
    let (library, states, unavailable) = servers()?;
    let store = sharing();
    Ok(serde_json::to_value(McpListing {
        revision: library.revision,
        skip: library.skip.clone(),
        servers: library
            .mcp
            .iter()
            .map(|entry| McpRow {
                gets: gets(&library.skip, &store, &format!("mcp:{}", entry.name)),
                state: states.get(&entry.name).copied().unwrap_or_default(),
                ..mcp_row(entry)
            })
            .collect(),
        unavailable,
    })?)
}

fn mcp_login_begin(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    let args: McpLoginBegin = serde_json::from_value(arguments)?;
    let (reply, _) = call(
        json!({"op": "login_begin", "name": args.name, "redirect": args.redirect}),
        &[],
    )?;
    Ok(serde_json::to_value(McpLoginStarted {
        session: reply["session"].as_str().unwrap_or_default().to_owned(),
        url: reply["url"].as_str().unwrap_or_default().to_owned(),
    })?)
}

fn mcp_login_finish(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner_decision(name)?;
    let args: McpLoginFinish = serde_json::from_value(arguments)?;
    let (reply, _) = call(
        json!({"op": "login_finish", "session": args.session, "code": args.code, "state": args.state}),
        &[],
    )?;
    let entry: McpEntry =
        serde_json::from_value(reply["entry"].clone()).context("The library's entry")?;
    Ok(serde_json::to_value(mcp_row(&entry))?)
}

/// The skills of a harness's folders, copied into the library once: each
/// scanned, confirmed if flagged, put, and read back to check its hash before
/// its real folder goes (only one inside a harness's skills folder). The
/// harnesses' own entries are removed afterwards by the caller.
fn skill_import(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_terminal_owner_alone(name)?;
    let args: SkillImport = serde_json::from_value(arguments)?;
    let (home, config) = vendetta_library::import::homes()?;
    let roots = vendetta_library::import::scanned(&home, &config);
    // Every removal below is of the owner's real files unless a test's home is set.
    if args
        .skills
        .iter()
        .any(|wanted| wanted.remove_real || !wanted.remove.is_empty())
    {
        vendetta_harness::real_home::ensure_writable()?;
    }
    let library = library()?;
    // All or none before anything is written.
    let mut picks = Vec::new();
    source::unique(args.skills.iter().map(|wanted| wanted.name.as_str()))?;
    // The entries the owner confirmed, each a path of the skill's name.
    let mut listed: Vec<(String, std::path::PathBuf)> = Vec::new();
    for wanted in &args.skills {
        for path in &wanted.remove {
            let path = std::path::PathBuf::from(path);
            ensure!(
                path.is_absolute(),
                "{} is not an absolute path",
                path.display()
            );
            ensure!(
                path.file_name()
                    .is_some_and(|last| last == wanted.name.as_str()),
                "{} is not an entry of {}",
                path.display(),
                wanted.name
            );
            listed.push((wanted.name.clone(), path));
        }
        if wanted.held {
            ensure!(
                library.skill(&wanted.name).is_some(),
                "{} is not in the library: there is nothing held to remove copies for",
                wanted.name
            );
            ensure!(
                wanted.folder.is_empty() && !wanted.remove_real,
                "{} is held by the library: no folder is copied or removed",
                wanted.name
            );
            picks.push((wanted, None));
            continue;
        }
        let folder = std::path::Path::new(&wanted.folder);
        ensure!(
            folder.is_absolute(),
            "{} is not an absolute path",
            wanted.folder
        );
        vendetta_library::import::check_name(&wanted.name, folder)?;
        ensure!(
            library.skill(&wanted.name).is_none(),
            "{} is already in the library",
            wanted.name
        );
        let read = source::read_live(&wanted.folder)?;
        let skill = read
            .skills
            .into_iter()
            .find(|skill| skill.folder == folder && skill.name == wanted.name)
            .with_context(|| format!("{} does not hold {}", wanted.folder, wanted.name))?;
        source::confirmed(&skill, &confirms(&wanted.confirm))?;
        if wanted.remove_real {
            vendetta_library::import::removable(folder, &roots)?;
        }
        picks.push((wanted, Some(skill)));
    }
    let mut installed = Vec::new();
    let mut removed = Vec::new();
    // Entries this call already deleted: the harnesses are not asked for them again.
    let mut gone: Vec<std::path::PathBuf> = Vec::new();
    for (wanted, skill) in picks {
        let Some(skill) = skill else {
            continue;
        };
        let request = json!({
            "name": skill.name, "mode": "install", "description": skill.description,
            "source": null, "ref": null, "commit": null, "live_path": null, "hash": skill.hash,
        });
        let (reply, _) = call(json!({"op": "put_skill", "request": request}), &skill.files)?;
        let entry: SkillEntry =
            serde_json::from_value(reply["entry"].clone()).context("The library's entry")?;
        // The copy is checked before the original goes.
        let (_, kept) = call(json!({"op": "get", "name": skill.name}), &[])?;
        ensure!(
            files::hash(&kept) == skill.hash,
            "The library's copy of {} differs: nothing was removed",
            skill.name
        );
        if wanted.remove_real {
            let real =
                vendetta_library::import::removable(std::path::Path::new(&wanted.folder), &roots)?;
            std::fs::remove_dir_all(&real)?;
            removed.push(real.display().to_string());
            gone.push(std::path::PathBuf::from(&wanted.folder));
            gone.push(real);
        }
        installed.push(row(&entry));
    }
    // The library holds verified copies: only now the harnesses give up the
    // entries the owner confirmed, and exactly those. What lies in a git work
    // tree is the owner's to move: none of its entries goes.
    let mut in_git = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut paths = Vec::new();
    let agents = home.join(".agents/skills");
    listed.sort();
    listed.dedup();
    for (name, path) in listed {
        if gone.contains(&path) {
            continue;
        }
        if let Some(checkout) = vendetta_library::import::git_checkout(&path) {
            in_git.push((name, path, checkout));
        } else if path.parent() == Some(agents.as_path()) {
            // A folder no harness plugin reads: removed here, as listed.
            if vendetta_harness::tools_import::remove_listed(
                &agents,
                &name,
                std::slice::from_ref(&path),
            )? == vendetta_harness::tools_import::Removal::Removed
            {
                removed.push(path.display().to_string());
            }
        } else {
            if !names.contains(&name) {
                names.push(name);
            }
            paths.push(path.display().to_string());
        }
    }
    let mut harnesses = harness_remove(
        control,
        json!({"op": "remove", "skills": names, "paths": paths}),
    );
    keep_in_git(control, &mut harnesses, &in_git);
    Ok(serde_json::to_value(SkillImported {
        installed,
        removed,
        harnesses,
    })?)
}

/// Each harness that still holds a skill taken from a git checkout says so:
/// `skipped: [{name, why: "kept: in a git checkout (PATH)"}]`, beside what it removed.
fn keep_in_git(
    control: &mut Control,
    harnesses: &mut Value,
    in_git: &[(String, std::path::PathBuf, std::path::PathBuf)],
) {
    if in_git.is_empty() {
        return;
    }
    let Ok(listed) = control.call_handler("tools_harness_import", json!({"op": "list"})) else {
        return;
    };
    let Some(replies) = harnesses.as_object_mut() else {
        return;
    };
    // A skill no harness holds of its own (read from `~/.agents/skills`, a
    // folder no harness plugin reads) is reported kept too, under `agents`.
    // A harness holds an entry by its exact path, never by its name alone.
    let held = |reply: &Value, name: &str, path: &std::path::Path| {
        reply["skills"].as_array().is_some_and(|skills| {
            skills.iter().any(|skill| {
                skill["name"] == name
                    && skill["path"].as_str().map(std::path::Path::new) == Some(path)
            })
        })
    };
    let held_by_none: Vec<&(String, std::path::PathBuf, std::path::PathBuf)> = in_git
        .iter()
        .filter(|(name, path, _)| {
            !listed["results"]
                .as_object()
                .is_some_and(|results| results.values().any(|reply| held(reply, name, path)))
        })
        .collect();
    if !held_by_none.is_empty() {
        replies.insert(
            "agents".into(),
            json!({"removed": [], "skipped": held_by_none.iter().map(|(name, _, checkout)| json!({
                "name": name,
                "why": format!("kept: in a git checkout ({})", checkout.display()),
            })).collect::<Vec<_>>()}),
        );
    }
    for (harness, reply) in replies {
        let holds = |name: &str, path: &std::path::Path| {
            held(&listed["results"][harness.as_str()], name, path)
        };
        let Some(reply) = reply
            .as_object_mut()
            .filter(|reply| !reply.contains_key("error"))
        else {
            continue;
        };
        let skipped = reply.entry("skipped").or_insert_with(|| json!([]));
        for (name, _, checkout) in in_git.iter().filter(|(name, path, _)| holds(name, path)) {
            skipped.as_array_mut().into_iter().for_each(|rows| {
                rows.push(json!({
                    "name": name,
                    "why": format!("kept: in a git checkout ({})", checkout.display()),
                }))
            });
        }
    }
}

/// Asks each running harness to remove exactly what was imported, as the
/// owner's decision already taken here; a harness that cannot says why and
/// the import stands. A harness that holds none of a name has nothing to say
/// about it.
fn harness_remove(control: &mut Control, request: Value) -> Value {
    match control.call_handler("tools_harness_import", request) {
        Ok(answer) => {
            let mut results = answer["results"].clone();
            for reply in results
                .as_object_mut()
                .into_iter()
                .flat_map(|r| r.values_mut())
            {
                if let Some(skipped) = reply.get_mut("skipped").and_then(Value::as_array_mut) {
                    skipped.retain(|row| row["why"] != "not found");
                }
            }
            results
        }
        Err(error) => json!({"error": format!("{error:#}")}),
    }
}

/// The servers the harnesses hold, taken into the library and then removed
/// from the harnesses: the library gets each entry first, and the removal
/// names exactly those added.
fn mcp_import(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_terminal_owner_alone(name)?;
    let args: McpImport = serde_json::from_value(arguments)?;
    let listed = control
        .call_handler("tools_harness_import", json!({"op": "list"}))
        .context("Asking the harnesses")?;
    let (found, notes) = vendetta_library::import::servers(&listed["results"], &args.names);
    let mut skipped: Vec<SkippedImport> = notes
        .into_iter()
        .map(|(name, why)| SkippedImport { name, why })
        .collect();
    let mut installed = Vec::new();
    // As the library holds them: a row's URL is only for showing.
    let mut added_urls = Vec::new();
    for server in found {
        let request = McpAdd {
            name: server.name.clone(),
            url: server.url.clone(),
            headers: server.headers.clone(),
            client_id: None,
            client_secret: None,
            caller: false,
        };
        let added = vendetta_library::mcp::from_add(&request).and_then(|_| {
            let (reply, _) = call(json!({"op": "add_mcp", "request": request}), &[])?;
            serde_json::from_value::<McpEntry>(reply["entry"].clone())
                .context("The library's entry")
        });
        match added {
            Ok(entry) => {
                installed.push(mcp_row(&entry));
                added_urls.push((entry.name, entry.url));
            }
            Err(error) => skipped.push(SkippedImport {
                name: server.name,
                why: format!("{error:#}"),
            }),
        }
    }
    let harnesses = if installed.is_empty() {
        Value::Null
    } else {
        // Only after the library listed them.
        let held = library()?;
        let names: Vec<&String> = added_urls
            .iter()
            .filter(|(name, url)| {
                held.mcp
                    .iter()
                    .any(|entry| entry.name == *name && entry.url == *url)
            })
            .map(|(name, _)| name)
            .collect();
        harness_remove(control, json!({"op": "remove", "servers": names}))
    };
    Ok(serde_json::to_value(McpImported {
        installed,
        skipped,
        harnesses,
    })?)
}

/// The folders this worker reads live, which its tools plugin watches
/// (`plugins/tools/src/library/live.rs`): `tools/live.json`, `{NAME: {path,
/// confirmed: [[PATH, SHA256]]}}`.
mod live {
    use super::*;

    fn path() -> std::path::PathBuf {
        vendetta_protocol_rt::state_directory().join("tools/live.json")
    }

    fn read() -> std::collections::BTreeMap<String, Value> {
        std::fs::read(path())
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    pub(super) fn watch(
        name: &str,
        folder: &std::path::Path,
        confirmed: &[(String, String)],
    ) -> Result<()> {
        let mut live = read();
        live.insert(
            name.to_owned(),
            json!({"path": folder.display().to_string(), "confirmed": confirmed}),
        );
        vendetta_protocol_rt::write_private(&path(), &serde_json::to_vec(&live)?)
    }

    pub(super) fn forget(name: &str) {
        let mut live = read();
        if live.remove(name).is_some() {
            let _ = vendetta_protocol_rt::write_private(
                &path(),
                &serde_json::to_vec(&live).unwrap_or_default(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `mcp_list` over a state folder of its own, holding a library of one server.
    fn listed(state: &std::path::Path) -> Value {
        let instance = vendetta_instance::Instance::new("mcp-list");
        instance.set_var("XDG_STATE_HOME", state);
        instance.run(|| {
            let host = vendetta_agents::terminals::terminal::open(Some(state.join("no-tmux")));
            mcp_list(&mut Control::new(host.unwrap()), "mcp_list", json!({})).unwrap()
        })
    }

    fn kept() -> Value {
        json!({"revision": 3, "mcp": [
            {"name": "shop", "url": "https://mcp.example.com/mcp?api_key=hunter2"},
            {"name": "wiki", "url": "https://wiki.example.com/mcp"},
        ]})
    }

    #[test]
    fn a_server_has_the_state_the_library_says() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let tools = dir.path().join("vendetta/tools");
        std::fs::create_dir_all(&tools).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(tools.join("library.sock")).unwrap();
        std::thread::spawn(move || {
            let newer = json!({"shop": "refused", "wiki": "a_state_of_a_newer_plugin"});
            for states in [newer, json!({}), Value::Null] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                wire::read_frame(&mut reader).unwrap();
                wire::read_frame(&mut reader).unwrap();
                let reply = json!({"library": kept(), "states": states});
                wire::write_frame(&mut stream, &reply, &[]).unwrap();
            }
        });
        for (state, older) in [("refused", false), ("unknown", false), ("unknown", true)] {
            let listing = listed(dir.path());
            assert_eq!(listing["servers"][0]["state"], state, "{listing}");
            assert_eq!(listing["servers"][1]["state"], "unknown", "{listing}");
            let why = listing["unavailable"].as_str();
            assert_eq!(why.is_some_and(|why| why.contains("older")), older);
            assert!(!listing.to_string().contains("hunter2"), "{listing}");
        }
    }

    /// With no library plugin the servers it kept are listed, none as fine.
    #[test]
    fn with_no_library_plugin_every_state_is_unknown() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let tools = dir.path().join("vendetta/tools");
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::write(tools.join("library.json"), kept().to_string()).unwrap();
        let listing = listed(dir.path());
        assert_eq!(listing["servers"][0]["name"], "shop");
        assert_eq!(listing["servers"][0]["state"], "unknown");
        let why = listing["unavailable"].as_str().unwrap();
        assert!(
            why.starts_with("The library plugin is not running"),
            "{why}"
        );
        assert!(!listing.to_string().contains("hunter2"), "{listing}");
    }

    #[test]
    fn a_listed_source_has_no_user_info_and_is_reviewed_as_it_was_given() {
        let given = "https://me:pw@h.dev/o/skills//notes";
        let library: Library = serde_json::from_value(json!({"skills": [
            {"name": "local", "hash": "a", "bytes": 1},
            {"name": "notes", "hash": "b", "bytes": 1, "source": given},
        ]}))
        .unwrap();
        let shown = row(&library.skills[1]).source.unwrap();
        assert_eq!(shown, "https://h.dev/o/skills//notes");
        // Fetched, the URL git is given has the login.
        for (source, login) in [(shown.as_str(), true), ("https://h.dev/o/other", false)] {
            let source = Source::parse(source, None).unwrap();
            let source = source.signed_in(sources(&library));
            assert_eq!(source.fetched().contains("me:pw@"), login);
        }
    }
}
