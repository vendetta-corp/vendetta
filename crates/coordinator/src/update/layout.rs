//! Where an install is (`VENDETTA_INSTALL_PREFIX`, else `~/.local`) and what it
//! holds: `integrations/binaries.txt`, compiled in, as units a release places
//! whole: an executable in its bin folder, or a folder under its data folder.
//! Its `unit` lines, services install.sh places, and its `gone` lines, old
//! executables install.sh removes, are no release's.

use anyhow::{Context, Result, bail, ensure};
use std::path::{Component, Path, PathBuf};

/// Names the install's prefix instead of `~/.local`, as tests do.
pub(crate) const PREFIX_ENV: &str = "VENDETTA_INSTALL_PREFIX";
const LIST: &str = include_str!("../../../../integrations/binaries.txt");
/// A release's paths of the data folder start with this.
const DATA: &str = "share/vendetta/";

pub struct Layout {
    pub bin: PathBuf,
    /// `share/vendetta`'s place: the prefix's, else `$XDG_DATA_HOME/vendetta`.
    pub data: PathBuf,
    /// Releases unpacked, the current one's name, and what a rollback restores.
    pub releases: PathBuf,
}

impl Layout {
    pub fn new() -> Result<Self> {
        if let Some(prefix) =
            vendetta_instance::var_os(PREFIX_ENV).filter(|prefix| !prefix.is_empty())
        {
            let prefix = PathBuf::from(prefix);
            ensure!(
                prefix.is_absolute(),
                "{PREFIX_ENV} must be an absolute path"
            );
            return Ok(Self::at(&prefix, prefix.join("share/vendetta")));
        }
        let home = PathBuf::from(vendetta_instance::var_os("HOME").context("HOME is not set")?);
        let data = vendetta_instance::var_os("XDG_DATA_HOME")
            .filter(|data| !data.is_empty())
            .map_or_else(|| home.join(".local/share"), PathBuf::from)
            .join("vendetta");
        Ok(Self::at(&home.join(".local"), data))
    }

    fn at(prefix: &Path, data: PathBuf) -> Self {
        Self {
            bin: prefix.join("bin"),
            data,
            releases: prefix.join("lib/vendetta/releases"),
        }
    }

    /// Where a unit (`bin/NAME`, `share/vendetta/PATH`) is installed.
    pub fn target(&self, unit: &str) -> PathBuf {
        match unit.strip_prefix(DATA) {
            Some(rest) => self.data.join(rest),
            None => self.bin.join(unit.strip_prefix("bin/").unwrap_or(unit)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `bin/NAME` or `share/vendetta/PATH`.
    pub unit: String,
    /// A folder, replaced whole.
    pub folder: bool,
    /// Runs `NAME install` once placed.
    pub install: bool,
    pub optional: bool,
}

/// The list's entries, in the order they are placed.
pub fn entries() -> Vec<Entry> {
    parse(LIST).expect("integrations/binaries.txt is valid")
}

fn parse(text: &str) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        let (kind, name) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        ensure!(plain(name), "binaries.txt: {line:?} names no plain path");
        // A service install.sh places outside the install, or an executable it
        // removes; a release carries neither.
        if matches!(kind, "unit" | "gone") {
            ensure!(
                !name.contains('/') && words.next().is_none(),
                "binaries.txt: {line:?} is `unit FILE` or `gone NAME`"
            );
            continue;
        }
        let mut entry = match kind {
            "bin" if !name.contains('/') => Entry {
                unit: format!("bin/{name}"),
                folder: false,
                install: false,
                optional: false,
            },
            "data" => Entry {
                unit: format!("{DATA}{name}"),
                folder: true,
                install: false,
                optional: false,
            },
            _ => bail!(
                "binaries.txt: {line:?} is not `bin NAME`, `data PATH`, `unit FILE`, or `gone NAME`"
            ),
        };
        for flag in words {
            match flag {
                "install" => entry.install = true,
                "optional" => entry.optional = true,
                flag if flag.starts_with("from=") => {}
                flag => bail!("binaries.txt: unknown flag {flag:?}"),
            }
        }
        entries.push(entry);
    }
    Ok(entries)
}

/// A relative path of plain components only.
pub fn plain(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && Path::new(path)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
}

/// The unit a release's file belongs to: the listed folder holding it, or
/// `bin/NAME`, an executable, listed or not: a newer release may carry one
/// this build's list does not know. `None` for a path no unit holds.
pub fn unit_of(entries: &[Entry], path: &str) -> Option<Entry> {
    if !plain(path) {
        return None;
    }
    if let Some(name) = path.strip_prefix("bin/") {
        return (!name.is_empty() && !name.contains('/')).then(|| {
            entries
                .iter()
                .find(|entry| entry.unit == path)
                .cloned()
                .unwrap_or(Entry {
                    unit: path.to_owned(),
                    folder: false,
                    install: false,
                    optional: false,
                })
        });
    }
    entries
        .iter()
        .find(|entry| {
            entry.folder
                && path
                    .strip_prefix(&entry.unit)
                    .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
        })
        .cloned()
}

/// The platform a release runs on, as `x86_64-linux`.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_parses_with_vendetta_after_the_harnesses_that_must_move_first() {
        let entries = entries();
        let position = |unit: &str| entries.iter().position(|entry| entry.unit == unit).unwrap();
        assert!(position("bin/vendetta-harness-claude") < position("bin/vendetta"));
        assert!(entries[position("bin/vendetta-harness-codex")].install);
        assert!(entries[position("bin/vendetta-hud")].optional);
        assert!(entries[position("share/vendetta/web")].folder);
        assert!(parse("bin a/b").is_err());
        assert!(parse("bin x odd").is_err());
        assert!(parse("data ../x").is_err());
        assert!(
            !entries
                .iter()
                .any(|entry| entry.unit.contains("coordinator"))
        );
        assert!(parse("unit a/b.service").is_err());
        assert!(parse("unit a.service install").is_err());
    }

    #[test]
    fn files_belong_to_one_listed_unit_or_none() {
        let entries = entries();
        let unit = |path| unit_of(&entries, path).map(|entry| entry.unit);
        let some = |unit: &str| Some(unit.to_owned());
        assert_eq!(unit("bin/vendetta"), some("bin/vendetta"));
        assert_eq!(
            unit("bin/vendetta-new-plugin"),
            some("bin/vendetta-new-plugin")
        );
        assert_eq!(
            unit("share/vendetta/web/index.html"),
            some("share/vendetta/web")
        );
        assert_eq!(
            unit("share/vendetta/marketplace/vendetta/gym/app.json"),
            some("share/vendetta/marketplace/vendetta")
        );
        for path in [
            "bin/vendetta/x",
            "bin/",
            "share/vendetta/web",
            "share/vendetta/webx/a",
            "share/vendetta/marketplace/local/a",
            "share/vendetta/web/../../x",
            "/bin/vendetta",
            "etc/passwd",
        ] {
            assert_eq!(unit(path), None, "{path}");
        }
    }

    #[test]
    fn units_land_in_bin_or_the_data_folder() {
        let layout = Layout::at(Path::new("/p"), PathBuf::from("/d/vendetta"));
        assert_eq!(layout.target("bin/vendetta"), Path::new("/p/bin/vendetta"));
        assert_eq!(
            layout.target("share/vendetta/web"),
            Path::new("/d/vendetta/web")
        );
        assert_eq!(layout.releases, Path::new("/p/lib/vendetta/releases"));
    }
}
