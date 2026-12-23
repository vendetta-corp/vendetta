//! The fake runtime's images: a folder of the build context's programs, the
//! agents' CLIs found on this host's `PATH` beside them, and the environment
//! and labels the Dockerfile's `sandbox` stage sets, by tag.

use super::{Fake, read_json, remove_tree, write_json};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use vendetta_provision::ImageEntry;

/// The agents' CLIs the image installs, and node for those that are scripts,
/// taken from this host's `PATH`.
const TOOLS: &[&str] = &["claude", "omp", "codex", "agy", "node"];
/// The Dockerfile stage the runtime's default build is.
const STAGE: &str = "sandbox";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Meta {
    pub env: Vec<(String, String)>,
    pub labels: BTreeMap<String, String>,
}

pub struct Image {
    pub id: String,
    pub dir: PathBuf,
    pub env: Vec<(String, String)>,
    pub labels: BTreeMap<String, String>,
}

fn images(fake: &Fake) -> PathBuf {
    fake.root.join("images")
}

fn tags(fake: &Fake) -> Result<BTreeMap<String, String>> {
    Ok(read_json(&images(fake).join("tags.json"))?.unwrap_or_default())
}

fn set_tags(fake: &Fake, tags: &BTreeMap<String, String>) -> Result<()> {
    write_json(&images(fake).join("tags.json"), tags)
}

/// A reference as either runtime takes one: a tag (`:latest` when none) or an id.
fn tag_name(reference: &str) -> String {
    let last = reference.rsplit('/').next().unwrap_or(reference);
    if last.contains(':') {
        reference.to_owned()
    } else {
        format!("{reference}:latest")
    }
}

fn id_of(fake: &Fake, reference: &str) -> Result<Option<String>> {
    if let Some(id) = tags(fake)?.get(&tag_name(reference)) {
        return Ok(Some(id.clone()));
    }
    let bare = reference.trim_start_matches("sha256:");
    if bare.len() >= 12
        && bare.chars().all(|c| c.is_ascii_hexdigit())
        && let Ok(entries) = fs::read_dir(images(fake))
    {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(bare) {
                return Ok(Some(format!("sha256:{name}")));
            }
        }
    }
    Ok(None)
}

fn folder(fake: &Fake, id: &str) -> PathBuf {
    images(fake).join(id.trim_start_matches("sha256:"))
}

pub fn find(fake: &Fake, reference: &str) -> Result<Option<Image>> {
    let Some(id) = id_of(fake, reference)? else {
        return Ok(None);
    };
    let dir = folder(fake, &id);
    let Some(meta): Option<Meta> = read_json(&dir.join("meta.json"))? else {
        return Ok(None);
    };
    Ok(Some(Image {
        id,
        dir,
        env: meta.env,
        labels: meta.labels,
    }))
}

pub fn tag(fake: &Fake, source: &str, target: &str) -> Result<()> {
    let id = id_of(fake, source)?.with_context(|| format!("{source}: no such image"))?;
    let mut all = tags(fake)?;
    all.insert(tag_name(target), id);
    set_tags(fake, &all)
}

/// Untags a tag, and removes the image once no tag names it; an image a
/// container uses stays, as both runtimes refuse.
pub fn remove(fake: &Fake, reference: &str) -> Result<()> {
    let id = id_of(fake, reference)?.with_context(|| format!("{reference}: no such image"))?;
    let mut all = tags(fake)?;
    let by_tag = all.remove(&tag_name(reference)).is_some();
    if by_tag && all.values().any(|other| *other == id) {
        return set_tags(fake, &all);
    }
    if let Ok(entries) = fs::read_dir(fake.root.join("containers")) {
        for entry in entries.flatten() {
            let made: Option<super::Made> = read_json(&entry.path().join("made.json"))?;
            if let Some(made) = made
                && id_of(fake, &made.image)?.as_deref() == Some(id.as_str())
            {
                bail!(
                    "image {reference} is in use by container {}",
                    made.spec.name
                );
            }
        }
    }
    all.retain(|_, other| *other != id);
    set_tags(fake, &all)?;
    remove_tree(&folder(fake, &id))
}

pub fn list(fake: &Fake) -> Result<Vec<ImageEntry>> {
    let all = tags(fake)?;
    let mut entries = Vec::new();
    let Ok(dirs) = fs::read_dir(images(fake)) else {
        return Ok(entries);
    };
    for entry in dirs.flatten() {
        if !entry.path().join("meta.json").exists() {
            continue;
        }
        let id = format!("sha256:{}", entry.file_name().to_string_lossy());
        entries.push(ImageEntry {
            tags: all
                .iter()
                .filter(|(_, other)| **other == id)
                .map(|(tag, _)| tag.clone())
                .collect(),
            id,
            layers: Vec::new(),
        });
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(entries)
}

/// `build ROOT TAG CONTEXT ARGS`: the image of a build context.
pub fn build(fake: &Fake, tag_text: &str, context: &Path, args: &str) -> Result<()> {
    let args: Vec<(String, String)> = serde_json::from_str(args).context("The build args")?;
    let dockerfile = fs::read_to_string(context.join("Dockerfile")).context("No Dockerfile")?;
    let meta = stage(&dockerfile, STAGE, &args)?;
    let hash = content_hash(context, &meta)?;
    let id = format!(
        "{hash:032x}{:032x}",
        hash.rotate_left(64) ^ 0x9e3779b97f4a7c15
    );
    let dir = images(fake).join(&id);
    let bin = dir.join("bin");
    if !dir.join("meta.json").exists() {
        let _ = remove_tree(&dir);
        fs::create_dir_all(&bin)?;
        for entry in fs::read_dir(context)?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "Dockerfile" || !entry.file_type()?.is_file() {
                continue;
            }
            copy(&entry.path(), &bin.join(&name))?;
        }
        copy(
            &context.join("integrations/sandbox/entrypoint.sh"),
            &bin.join("vendetta-entrypoint"),
        )?;
        for tool in TOOLS {
            if let Some(path) = vendetta_provision::find_on_path(tool) {
                std::os::unix::fs::symlink(fs::canonicalize(&path)?, bin.join(tool))?;
            }
        }
        write_json(&dir.join("meta.json"), &meta)?;
    }
    let mut all = tags(fake)?;
    all.insert(tag_name(tag_text), format!("sha256:{id}"));
    set_tags(fake, &all)?;
    println!("Built {tag_text} (sha256:{})", &id[..12]);
    Ok(())
}

fn copy(source: &Path, target: &Path) -> Result<()> {
    if fs::hard_link(source, target).is_err() {
        fs::copy(source, target)
            .with_context(|| format!("Copy {} into the image", source.display()))?;
    }
    Ok(())
}

/// FNV-1a over the context's file names and contents and the stage's settings.
fn content_hash(context: &Path, meta: &Meta) -> Result<u128> {
    let mut hash: u128 = 0x6c62272e07bb014262b821756295c58d;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u128::from(*byte);
            hash = hash.wrapping_mul(0x0000000001000000000000000000013b);
        }
    };
    let mut names: Vec<PathBuf> = Vec::new();
    let mut stack = vec![context.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)?.flatten() {
            if entry.file_type()?.is_dir() {
                stack.push(entry.path());
            } else {
                names.push(entry.path());
            }
        }
    }
    names.sort();
    for name in names {
        feed(
            name.strip_prefix(context)
                .unwrap_or(&name)
                .as_os_str()
                .as_encoded_bytes(),
        );
        let mut file = fs::File::open(&name)?;
        let mut buffer = vec![0; 1 << 16];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            feed(&buffer[..read]);
        }
    }
    feed(&serde_json::to_vec(meta)?);
    Ok(hash)
}

/// The `ENV` and `LABEL` a Dockerfile's stage sets, its `ARG`s' defaults
/// overridden by `args`.
pub fn stage(dockerfile: &str, name: &str, args: &[(String, String)]) -> Result<Meta> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for line in dockerfile.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if let Some(head) = trimmed.strip_suffix('\\') {
            current.push_str(head);
            current.push(' ');
        } else {
            current.push_str(trimmed);
            lines.push(std::mem::take(&mut current));
        }
    }
    let start = lines
        .iter()
        .position(|line| line.starts_with("FROM ") && line.ends_with(&format!(" AS {name}")))
        .with_context(|| format!("The Dockerfile has no {name} stage"))?;
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    let mut meta = Meta::default();
    for line in &lines[start + 1..] {
        if line.starts_with("FROM ") {
            break;
        }
        let Some((instruction, rest)) = line.split_once(' ') else {
            continue;
        };
        match instruction {
            "ARG" => {
                let (key, value) = rest.split_once('=').unwrap_or((rest, ""));
                let key = key.trim().to_owned();
                let value = args
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| value.clone())
                    .unwrap_or_else(|| value.trim().to_owned());
                vars.insert(key, value);
            }
            "ENV" | "LABEL" => {
                for pair in rest.split_whitespace() {
                    let Some((key, value)) = pair.split_once('=') else {
                        continue;
                    };
                    let value = substitute(value, &vars);
                    if instruction == "ENV" {
                        vars.insert(key.to_owned(), value.clone());
                        meta.env.push((key.to_owned(), value));
                    } else {
                        meta.labels.insert(key.to_owned(), value);
                    }
                }
            }
            _ => {}
        }
    }
    ensure!(
        meta.env.iter().any(|(key, _)| key == "PATH"),
        "The {name} stage sets no PATH"
    );
    let home = [
        ("HOME", super::HOME),
        ("USER", "agent"),
        ("LOGNAME", "agent"),
    ];
    meta.env
        .extend(home.map(|(key, value)| (key.to_owned(), value.to_owned())));
    Ok(meta)
}

fn substitute(value: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(index) = rest.find('$') {
        out.push_str(&rest[..index]);
        let tail = &rest[index + 1..];
        let (name, after) = if let Some(inner) = tail.strip_prefix('{') {
            match inner.find('}') {
                Some(end) => (&inner[..end], &inner[end + 1..]),
                None => (inner, ""),
            }
        } else {
            let end = tail
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(tail.len());
            (&tail[..end], &tail[end..])
        };
        out.push_str(vars.get(name).map(String::as_str).unwrap_or_default());
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `save ROOT REFERENCE`: the image as a tar stream on stdout, its tags with it.
pub fn save(fake: &Fake, reference: &str) -> Result<()> {
    let found = find(fake, reference)?.with_context(|| format!("{reference}: no such image"))?;
    let all = tags(fake)?;
    let named: Vec<&String> = all
        .iter()
        .filter(|(_, id)| **id == found.id)
        .map(|(tag, _)| tag)
        .collect();
    fs::write(found.dir.join("tags.json"), serde_json::to_vec(&named)?)?;
    let status = std::process::Command::new("tar")
        .arg("-C")
        .arg(&found.dir)
        .args(["-c", "."])
        .status()
        .context("Run tar")?;
    ensure!(status.success(), "tar failed");
    Ok(())
}

/// `load ROOT`: an image `save` wrote, read on stdin.
pub fn load(fake: &Fake) -> Result<()> {
    let incoming = images(fake).join(format!(".load-{}", std::process::id()));
    fs::create_dir_all(&incoming)?;
    let status = std::process::Command::new("tar")
        .arg("-C")
        .arg(&incoming)
        .arg("-x")
        .status()
        .context("Run tar")?;
    ensure!(status.success(), "tar failed");
    let meta: Meta = read_json(&incoming.join("meta.json"))?.context("Not an image")?;
    let named: Vec<String> = read_json(&incoming.join("tags.json"))?.unwrap_or_default();
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&serde_json::to_string(&meta)?, &mut hash);
    let id = format!(
        "{:016x}{:048x}",
        std::hash::Hasher::finish(&hash),
        named.len()
    );
    let dir = images(fake).join(&id);
    let _ = remove_tree(&dir);
    fs::rename(&incoming, &dir)?;
    let mut all = tags(fake)?;
    for tag in &named {
        all.insert(tag.clone(), format!("sha256:{id}"));
    }
    set_tags(fake, &all)?;
    let mut out = std::io::stdout();
    writeln!(out, "Loaded image: {}", named.join(", "))?;
    Ok(())
}

/// The folder that stands for `reference` in the registry, holding one folder
/// named by the image's id.
fn pushed(reference: &str) -> Result<PathBuf> {
    let registry = std::env::var_os(super::REGISTRY_ENV)
        .with_context(|| format!("dial {reference}: connection refused"))?;
    Ok(PathBuf::from(registry).join(super::safe(reference)))
}

/// Copies `source` whole to `target`, which is there only once it is.
fn copy_tree(source: &Path, target: &Path) -> Result<()> {
    let parent = target.parent().context("No parent")?;
    fs::create_dir_all(parent)?;
    let part = parent.join(format!(".part-{}", std::process::id()));
    let status = std::process::Command::new("cp")
        .args(["-a", "--reflink=auto"])
        .args([source, &part])
        .status()
        .context("Run cp")?;
    ensure!(status.success(), "cp failed");
    // Another one may have put it there meanwhile.
    if fs::rename(&part, target).is_err() {
        remove_tree(&part)?;
    }
    ensure!(target.exists(), "{} was not copied", target.display());
    Ok(())
}

/// `push ROOT REFERENCE`: the image tagged so here, in the registry's folder.
pub fn push(fake: &Fake, reference: &str) -> Result<()> {
    let found = find(fake, reference)?
        .with_context(|| format!("An image does not exist locally with the tag: {reference}"))?;
    let folder = pushed(reference)?;
    let refuses = folder.parent().context("No parent")?.join("refuses");
    // A pipe there holds the push until a test has written to it, or nothing.
    let why = fs::read_to_string(refuses).unwrap_or_default();
    ensure!(why.trim().is_empty(), "{}", why.trim());
    let target = folder.join(found.id.trim_start_matches("sha256:"));
    if target.exists() {
        println!("Layer already exists");
        return Ok(());
    }
    copy_tree(&found.dir, &target)?;
    println!("Pushed {reference}");
    Ok(())
}

/// Has `reference` from the registry unless it is here: only from `repository`.
pub fn pull(fake: &Fake, repository: &str, reference: &str) -> Result<()> {
    ensure!(
        reference.starts_with(&format!("{repository}:")),
        "{reference} is not in {repository}, where this runtime pulls from"
    );
    if find(fake, reference)?.is_some() {
        return Ok(());
    }
    let id = fs::read_dir(pushed(reference)?)
        .ok()
        .and_then(|mut found| found.next()?.ok())
        .with_context(|| format!("{reference}: manifest unknown"))?;
    let name = id.file_name().to_string_lossy().into_owned();
    let dir = folder(fake, &name);
    if !dir.exists() {
        copy_tree(&id.path(), &dir)?;
    }
    let mut all = tags(fake)?;
    all.insert(tag_name(reference), format!("sha256:{name}"));
    set_tags(fake, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sandbox_stages_env_and_labels_follow_its_args() {
        let dockerfile = include_str!("../../../integrations/sandbox/Dockerfile");
        let meta = stage(
            dockerfile,
            STAGE,
            &[("CLAUDE_PROXY".into(), "token".into())],
        )
        .unwrap();
        let env: BTreeMap<_, _> = meta.env.iter().cloned().collect();
        assert_eq!(
            env["ANTHROPIC_UNIX_SOCKET"],
            "/run/vendetta-link/claude/claude.sock"
        );
        assert_eq!(env["VENDETTA_CLAUDE_PROXY"], "token");
        assert_eq!(env["CLAUDE_CONFIG_DIR"], "/home/agent/.claude");
        assert!(env["PATH"].starts_with("/usr/local/bin:"));
        assert_eq!(meta.labels["vendetta.claude-proxy"], "token");
        assert_eq!(meta.labels["dev.vendetta.sources"], "");
    }
}
