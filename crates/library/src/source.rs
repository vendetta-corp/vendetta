//! A skill source fetched and read, installing nothing: a repository folder
//! at a commit (`OWNER/REPO/FOLDER`, any git URL), or a folder of the
//! owner's read live. The files are scanned and the limits applied, so what
//! the owner reviews is what a later install keeps.
use crate::{
    File,
    discover::{self, Found},
    files,
    scan::{self, Flag},
};
use anyhow::{Context, Result, ensure};
use std::path::{Path, PathBuf};
use vendetta_base::install::fetch::{self, Staged};
use vendetta_base::source::Source;

/// One skill in a source, read whole.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub name: String,
    pub description: String,
    pub files: Vec<File>,
    pub hash: String,
    pub flags: Vec<Flag>,
    /// Where it was read: the folder to watch, for a live skill.
    pub folder: PathBuf,
    /// Its folder within the source as the owner named it, empty when the
    /// source is the skill: `--confirm` names a file by this joined with its
    /// path in the skill.
    pub within: String,
}

impl Candidate {
    /// A file of this skill as `--confirm` names it: relative to the source.
    pub fn confirm_path(&self, path: &str) -> String {
        confirm_path(&self.within, path)
    }

    /// The pairs of `confirm` (paths relative to the source) that name this
    /// skill's files, as paths within the skill.
    pub fn own(&self, confirm: &[(String, String)]) -> Vec<(String, String)> {
        confirm
            .iter()
            .filter_map(|(path, sha)| {
                let inner = if self.within.is_empty() {
                    path.as_str()
                } else {
                    path.strip_prefix(&self.within)?.strip_prefix('/')?
                };
                Some((inner.to_owned(), sha.clone()))
            })
            .collect()
    }
}

/// `path` in a skill whose folder is `within` the source, as `--confirm`
/// takes it.
pub fn confirm_path(within: &str, path: &str) -> String {
    if within.is_empty() {
        path.to_owned()
    } else {
        format!("{within}/{path}")
    }
}

/// A fetched source: the commit it was at, and the skills in it.
pub struct Fetched {
    /// As the owner gave it, without its login.
    pub text: String,
    /// As the library keeps it, its login too.
    pub given: String,
    pub git_ref: Option<String>,
    /// `None` for a folder read live.
    pub commit: Option<String>,
    pub skills: Vec<Candidate>,
    _staged: Option<Staged>,
}

fn candidates(found: Vec<Found>, root: &Path) -> Result<Vec<Candidate>> {
    found
        .into_iter()
        .map(|skill| {
            let within = skill
                .folder
                .strip_prefix(root)
                .with_context(|| format!("The skill {} lies outside the source", skill.name))?
                .to_str()
                .with_context(|| format!("The skill {}: its folder is not UTF-8", skill.name))?
                .to_owned();
            let files = files::read_folder(&skill.folder)
                .with_context(|| format!("The skill {}", skill.name))?;
            Ok(Candidate {
                hash: files::hash(&files),
                flags: scan::flags(&files),
                name: skill.name,
                description: skill.description,
                folder: skill.folder,
                within,
                files,
            })
        })
        .collect()
}

/// Fetches `source` into `staging` and reads its skills.
pub fn fetch(source: &Source, staging: &Path) -> Result<Fetched> {
    fetch::sweep(staging);
    std::fs::create_dir_all(staging)?;
    let staged = fetch::stage(source, staging, true)?;
    let root = staged.folder();
    let found = discover::find(&root, &staged.dir)
        .with_context(|| format!("In {} at {}", source.text, staged.short_commit()))?;
    Ok(Fetched {
        text: source.text.clone(),
        given: source.given(),
        git_ref: source.git_ref.clone(),
        commit: Some(staged.commit.clone()),
        skills: candidates(found, &root)?,
        _staged: Some(staged),
    })
}

/// A folder of the owner's, named by its absolute path (or `~/…`), read
/// where it is.
/// Refuses a name twice among what one install or import takes, before
/// anything is written: the second would fail after the first was.
pub fn unique<'a>(names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    for name in names {
        ensure!(
            seen.insert(name),
            "{name} is there twice: take one (`--skill`, or import one folder)"
        );
    }
    Ok(())
}

pub fn read_live(text: &str) -> Result<Fetched> {
    let folder = expand(text)?;
    ensure!(
        folder.is_absolute() && folder.is_dir(),
        "A live skill is a folder, named by its absolute path"
    );
    let text = folder.display().to_string();
    Ok(Fetched {
        given: text.clone(),
        text,
        git_ref: None,
        commit: None,
        skills: candidates(discover::find(&folder, &folder)?, &folder)?,
        _staged: None,
    })
}

fn expand(text: &str) -> Result<PathBuf> {
    match text.strip_prefix("~/") {
        Some(rest) => Ok(PathBuf::from(
            vendetta_protocol_rt::dirs::var_os("HOME").context("No HOME")?,
        )
        .join(rest)),
        None => Ok(PathBuf::from(text)),
    }
}

impl Fetched {
    /// Refused when the source is at another commit than the owner saw.
    pub fn at(&self, expected: &str) -> Result<()> {
        let commit = self.commit.as_deref().unwrap_or_default();
        ensure!(
            expected.len() >= 7 && commit.starts_with(expected),
            "changed: {} is at {} now, not the {expected} you saw: review it again",
            self.text,
            &commit[..commit.len().min(12)]
        );
        Ok(())
    }

    /// The skills named, or all when none are; a name it lacks refuses.
    pub fn pick(&self, names: &[String]) -> Result<Vec<&Candidate>> {
        if names.is_empty() {
            return Ok(self.skills.iter().collect());
        }
        names
            .iter()
            .map(|name| {
                self.skills
                    .iter()
                    .find(|skill| &skill.name == name)
                    .with_context(|| {
                        format!(
                            "{} has no skill {name}: it holds {}",
                            self.text,
                            self.skills
                                .iter()
                                .map(|skill| skill.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    })
            })
            .collect()
    }
}

/// A flagged file of `skill` the owner did not confirm refuses it;
/// `confirm` names files relative to the source.
pub fn confirmed(skill: &Candidate, confirm: &[(String, String)]) -> Result<()> {
    let own = skill.own(confirm);
    let open = scan::unconfirmed(&skill.flags, &own);
    if let Some(flag) = open.first() {
        anyhow::bail!(
            "flagged: {} of {} {}: confirm it with --confirm {}:{}",
            flag.path,
            skill.name,
            flag.reason,
            skill.confirm_path(&flag.path),
            flag.sha256
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_taken_twice_is_refused_before_anything_is_written() {
        assert!(unique(["a", "b"].into_iter()).is_ok());
        let error = unique(["a", "b", "a"].into_iter()).unwrap_err();
        assert!(error.to_string().contains("a is there twice"), "{error}");
    }
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    }

    fn repo(dir: &Path, text: &str) -> String {
        std::fs::create_dir_all(dir.join("skills/pass")).unwrap();
        std::fs::write(dir.join("skills/pass/SKILL.md"), text).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        git(dir, &["add", "."]);
        git(dir, &["commit", "-q", "-m", "x"]);
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn source(text: &str) -> Source {
        Source::parse(text, None).unwrap()
    }

    #[test]
    fn a_repository_folder_is_read_at_its_commit_and_refused_once_it_moved() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin");
        let first = repo(&origin, "---\nname: pass\ndescription: d\n---\nv1");
        let text = format!("{}//skills", origin.display());
        let staging = dir.path().join("staging");
        let fetched = fetch(&source(&text), &staging).unwrap();
        assert_eq!(fetched.commit.as_deref(), Some(first.as_str()));
        assert_eq!(fetched.skills.len(), 1);
        assert_eq!(fetched.skills[0].name, "pass");
        fetched.at(&first[..12]).unwrap();
        std::fs::write(
            origin.join("skills/pass/SKILL.md"),
            "---\nname: pass\n---\nv2",
        )
        .unwrap();
        git(&origin, &["commit", "-qam", "y"]);
        let moved = fetch(&source(&text), &staging).unwrap();
        let error = moved.at(&first).unwrap_err().to_string();
        assert!(error.starts_with("changed:"), "{error}");
        assert!(moved.pick(&["nope".into()]).is_err());
        assert_eq!(moved.pick(&[]).unwrap().len(), 1);
    }

    #[test]
    fn a_refusal_names_the_source_without_its_user_info() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin");
        repo(&origin, "---\nname: pass\ndescription: d\n---\nv1");
        let url = "https://me:invented-pw@git.example.test/o/skills.git";
        let shown = "https://git.example.test/o/skills.git";
        let gitconfig = dir.path().join("gitconfig");
        std::fs::write(
            &gitconfig,
            format!(
                "[url \"file://{}\"]\n\tinsteadOf = {url}\n",
                origin.display()
            ),
        )
        .unwrap();
        let instance = vendetta_instance::Instance::new("skill-source");
        instance.set_var("XDG_DATA_HOME", dir.path().join("data"));
        instance.set_var("GIT_CONFIG_GLOBAL", &gitconfig);
        instance.run(|| {
            let staging = dir.path().join("staging");
            let fetched = fetch(&source(&format!("{url}//skills")), &staging).unwrap();
            let moved = fetched.at(&"0".repeat(40)).unwrap_err();
            let lacking = fetched.pick(&["nope".into()]).unwrap_err();
            // A folder that holds no skill.
            std::fs::create_dir(origin.join("empty")).unwrap();
            std::fs::write(origin.join("empty/notes.md"), "").unwrap();
            git(&origin, &["add", "."]);
            git(&origin, &["commit", "-qm", "empty"]);
            let none = fetch(&source(&format!("{url}//empty")), &staging)
                .err()
                .unwrap();
            for error in [moved, lacking, none] {
                let error = format!("{error:#}");
                assert!(error.contains(shown), "{error}");
                assert!(!error.contains("invented-pw"), "{error}");
            }
        });
    }

    #[test]
    fn a_flagged_file_installs_only_confirmed_by_path_and_digest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("mine")).unwrap();
        std::fs::write(dir.path().join("mine/SKILL.md"), "---\nname: mine\n---\n").unwrap();
        std::fs::write(dir.path().join("mine/.env"), "A=1").unwrap();
        let live = read_live(&dir.path().join("mine").display().to_string()).unwrap();
        assert!(live.commit.is_none());
        let skill = &live.skills[0];
        assert_eq!(skill.flags.len(), 1);
        assert!(
            confirmed(skill, &[])
                .unwrap_err()
                .to_string()
                .starts_with("flagged:")
        );
        let sha = skill.flags[0].sha256.clone();
        confirmed(skill, &[(".env".into(), sha)]).unwrap();
        assert!(read_live("relative/dir").is_err());
    }

    #[test]
    fn a_flagged_file_is_confirmed_by_its_path_in_the_folder_installed() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["cloudflare", "other"] {
            let folder = dir.path().join("all").join(name);
            std::fs::create_dir_all(folder.join("references/turnstile")).unwrap();
            std::fs::write(folder.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
            std::fs::write(folder.join("references/turnstile/.env"), "A=1").unwrap();
        }
        let path = "references/turnstile/.env";

        // A folder holding several: the path starts with the skill's folder,
        // and the skill-relative one confirms nothing (it could be either's).
        let all = read_live(&dir.path().join("all").display().to_string()).unwrap();
        let skill = all.skills.iter().find(|s| s.name == "cloudflare").unwrap();
        let sha = skill.flags[0].sha256.clone();
        assert_eq!(skill.within, "cloudflare");
        let full = skill.confirm_path(path);
        assert_eq!(full, "cloudflare/references/turnstile/.env");
        let error = confirmed(skill, &[(path.into(), sha.clone())]).unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("--confirm {full}:{sha}")),
            "{error}"
        );
        confirmed(skill, &[(full.clone(), sha.clone())]).unwrap();
        let other = all.skills.iter().find(|s| s.name == "other").unwrap();
        assert!(confirmed(other, &[(full.clone(), sha.clone())]).is_err());
        assert_eq!(
            skill.own(&[(full, sha.clone())]),
            [(path.to_owned(), sha.clone())]
        );

        // A folder that is one skill: the path is the skill's own.
        let one = read_live(&dir.path().join("all/cloudflare").display().to_string()).unwrap();
        let skill = &one.skills[0];
        assert_eq!(skill.confirm_path(path), path);
        confirmed(skill, &[(path.into(), sha)]).unwrap();
    }
}
