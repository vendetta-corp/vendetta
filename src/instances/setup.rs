//! A person's folder, as the admin writes it: their config, which the admin
//! owns (the tables Muxscope sets are written again on every add and update;
//! anything else in the file is kept), what they take from the admin, and
//! their address. Nothing here runs as anyone else.

use anyhow::{Context, Result, ensure};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// A GitHub OAuth App client ID: public, letters, digits, and dots.
pub(crate) fn valid_client_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.')
}

/// The Master's container project in every person's Muxscope.
pub(crate) const MASTER: &str = "master";

/// Everything a person's config says that the admin decides.
pub(crate) struct Person<'a> {
    pub(crate) name: &'a str,
    pub(crate) admin: &'a str,
    pub(crate) root: &'a Path,
    pub(crate) links: &'a Path,
    /// Their `XDG_RUNTIME_DIR`, where the tmux socket they never use is named.
    pub(crate) runtime: &'a Path,
    pub(crate) port: u16,
    pub(crate) public_url: &'a str,
    /// The admin's `[machines]`, for the image, runtime, and Claude proxy mode.
    pub(crate) machines: &'a crate::machines::Settings,
    pub(crate) limits: &'a crate::person::Limits,
    pub(crate) github_client_id: Option<&'a str>,
}

impl Person<'_> {
    /// Where new and cloned projects of theirs are made.
    pub(crate) fn checkouts(&self) -> PathBuf {
        self.root.join("home/projects")
    }

    /// The tables Muxscope owns in their config.
    fn tables(&self) -> Result<toml::Table> {
        let settings = crate::person::Settings {
            name: self.name.into(),
            admin: self.admin.into(),
            root: self.root.into(),
            links: self.links.into(),
        };
        let mut machines = toml::Table::new();
        machines.insert("runtime".into(), "podman".into());
        if self.machines.runtime == crate::machines::Kind::Podman
            && let Some(path) = &self.machines.runtime_path
        {
            machines.insert("runtime_path".into(), path.display().to_string().into());
        }
        machines.insert("image".into(), self.machines.image.clone().into());
        machines.insert("prefix".into(), format!("muxscope.{}.", self.name).into());
        machines.insert("memory".into(), self.limits.memory.clone().into());
        machines.insert("cpus".into(), self.limits.cpus.into());
        machines.insert("pids".into(), i64::from(self.limits.pids).into());
        machines.insert("max_projects".into(), (self.limits.machines as i64).into());
        machines.insert(
            "checkouts".into(),
            self.checkouts().display().to_string().into(),
        );
        machines.insert(
            "claude_proxy".into(),
            self.machines.claude_proxy.name().into(),
        );
        let text = format!(
            "[master]\nproject = \"{MASTER}\"\n\n\
             [plugins.messaging.app]\nlisten = \"127.0.0.1:{}\"\npublic_url = \"{}\"\n\n\
             [plugins.host-tmux]\nenabled = false\nsocket = {:?}\n",
            self.port,
            self.public_url,
            self.runtime.join("tmux.sock").display().to_string(),
        );
        let mut tables: toml::Table = toml::from_str(&text)?;
        tables.insert("person".into(), toml::Value::try_from(settings)?);
        tables.insert("machines".into(), machines.into());
        if let Some(id) = self.github_client_id.filter(|id| valid_client_id(id)) {
            let mut github = toml::Table::new();
            github.insert("client_id".into(), id.into());
            tables
                .get_mut("plugins")
                .and_then(toml::Value::as_table_mut)
                .context("plugins")?
                .insert("github".into(), github.into());
        }
        Ok(tables)
    }
}

/// `current` with Muxscope's tables set: each one it owns replaced whole,
/// `plugins.messaging.app`'s two fields set and the rest of that table kept,
/// every other table kept.
pub(crate) fn config_with(current: Option<&str>, person: &Person) -> Result<String> {
    let mut config: toml::Table = match current {
        Some(raw) => toml::from_str(raw).context("Their config.toml must parse")?,
        None => toml::Table::new(),
    };
    let tables = person.tables()?;
    for key in ["person", "machines", "master"] {
        config.insert(key.into(), tables[key].clone());
    }
    let plugins = config
        .entry("plugins")
        .or_insert_with(|| toml::Table::new().into())
        .as_table_mut()
        .context("plugins is not a table")?;
    for (name, table) in tables["plugins"].as_table().context("plugins")? {
        let theirs = plugins
            .entry(name.clone())
            .or_insert_with(|| toml::Table::new().into())
            .as_table_mut()
            .with_context(|| format!("plugins.{name} is not a table"))?;
        for (key, value) in table.as_table().context("a plugin table")? {
            theirs.insert(key.clone(), value.clone());
        }
    }
    Ok(toml::to_string(&config)?)
}

/// Their folder and config: made, or brought to what the admin decides now.
/// Returns whether the config changed.
pub(crate) fn write_person(person: &Person) -> Result<bool> {
    for folder in [
        person.root.to_path_buf(),
        crate::person::state_home(person.root),
        crate::person::state_directory(person.root),
        crate::person::config_home(person.root),
        crate::person::config_home(person.root).join("muxscope"),
        person.root.join("home"),
        person.checkouts(),
    ] {
        private_folder(&folder)?;
    }
    let path = crate::person::config_file(person.root);
    let current = match fs::read_to_string(&path) {
        Ok(raw) => Some(raw),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let text = config_with(current.as_deref(), person)?;
    // It must load as their worker loads it.
    let parsed: crate::config::Config = toml::from_str(&text).context("Their config")?;
    parsed.person.context("[person]")?.validate()?;
    if current.as_deref() == Some(text.as_str()) {
        return Ok(false);
    }
    write_replacing(&path, &text, 0o600)?;
    Ok(true)
}

/// Whether their config is what `write_person` would write.
pub(crate) fn person_current(person: &Person) -> bool {
    let path = crate::person::config_file(person.root);
    let Ok(current) = fs::read_to_string(&path) else {
        return false;
    };
    config_with(Some(&current), person).is_ok_and(|text| text == current)
}

fn private_folder(path: &Path) -> Result<()> {
    fs::create_dir_all(path).with_context(|| format!("Make {}", path.display()))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

/// Where a person's worker reads what it takes from the admin: in its state
/// folder.
pub(crate) const SHARED: &str = "shared.json";

/// What a person takes from the admin, as their worker reads it: absent for
/// the admin and anyone else, so nothing is taken.
pub(crate) fn shared(state: &Path) -> Option<super::registry::Modes> {
    let bytes = fs::read(state.join(SHARED)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Writes what they take from the admin where their worker reads it.
pub(crate) fn share(root: &Path, modes: super::registry::Modes) -> Result<()> {
    let state = crate::person::state_directory(root);
    private_folder(&state)?;
    write_replacing(&state.join(SHARED), &serde_json::to_string(&modes)?, 0o600)
}

/// `text` with `[plugins.messaging.app]`'s `public_url` line set to `url`,
/// every other byte kept; `None` when that table has no such line.
pub(crate) fn with_public_url(text: &str, url: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len() + url.len());
    let mut inside = false;
    let mut done = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == "[plugins.messaging.app]";
        } else if inside
            && !done
            && trimmed
                .strip_prefix("public_url")
                .is_some_and(|rest| rest.trim_start().starts_with('='))
        {
            let ending = if line.ends_with('\n') { "\n" } else { "" };
            out.push_str(&format!("public_url = \"{url}\"{ending}"));
            done = true;
            continue;
        }
        out.push_str(line);
    }
    let parsed: toml::Table = toml::from_str(&out).ok()?;
    let set = parsed
        .get("plugins")
        .and_then(|v| v.get("messaging"))
        .and_then(|v| v.get("app"))
        .and_then(|v| v.get("public_url"))
        .and_then(toml::Value::as_str)
        == Some(url);
    (done && set).then_some(out)
}

/// Their app endpoint's address, which their `app pair` and page links read.
pub(crate) fn set_url(root: &Path, url: &str) -> Result<()> {
    ensure!(
        url.starts_with("wss://") && !url.contains(['"', '\\', '\n']),
        "A public_url is a wss:// address"
    );
    let path = crate::person::config_file(root);
    let text = fs::read_to_string(&path).context("Read their config.toml")?;
    let changed = with_public_url(&text, url)
        .context("Their config has no [plugins.messaging.app] public_url line")?;
    if changed != text {
        write_replacing(&path, &changed, 0o600)?;
    }
    Ok(())
}

/// Write a file through a temporary beside it, so readers see old or new.
pub(crate) fn write_replacing(path: &Path, text: &str, mode: u32) -> Result<()> {
    let directory = path.parent().context("No parent")?;
    fs::create_dir_all(directory)?;
    let temporary: PathBuf = directory.join(format!(
        ".{}.tmp",
        path.file_name().unwrap().to_string_lossy()
    ));
    fs::write(&temporary, text)?;
    fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
    fs::rename(&temporary, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_url_line_changes_and_nothing_else() {
        let text = "# mine\n[plugins.messaging.app]\nlisten = \"127.0.0.1:8744\"\npublic_url = \"wss://a:8744/v1\"  # x\n\n[other]\npublic_url = \"keep\"\n";
        let changed = with_public_url(text, "wss://n.t.ts.net/v1").unwrap();
        assert_eq!(
            changed,
            "# mine\n[plugins.messaging.app]\nlisten = \"127.0.0.1:8744\"\npublic_url = \"wss://n.t.ts.net/v1\"\n\n[other]\npublic_url = \"keep\"\n"
        );
        assert_eq!(
            with_public_url("[plugins.messaging.app]\nlisten = \"x\"\n", "wss://n/v1"),
            None
        );
    }

    fn person<'a>(
        root: &'a Path,
        machines: &'a crate::machines::Settings,
        limits: &'a crate::person::Limits,
        github: Option<&'a str>,
    ) -> Person<'a> {
        Person {
            name: "ana",
            admin: "georgi",
            root,
            links: Path::new("/run/user/1000/muxscope/links"),
            runtime: Path::new("/run/user/1000/muxscope/people/ana"),
            port: 8744,
            public_url: "wss://h.ts.net:8744/v1",
            machines,
            limits,
            github_client_id: github,
        }
    }

    #[test]
    fn the_config_is_the_admins_and_keeps_the_rest() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("people/ana");
        let machines = crate::machines::Settings {
            image: "muxscope-machine".into(),
            ..Default::default()
        };
        let limits = crate::person::Limits::default();
        let ana = person(&root, &machines, &limits, Some("Iv1.abc"));
        assert!(write_person(&ana).unwrap());
        assert!(!write_person(&ana).unwrap(), "nothing changes twice");
        assert!(person_current(&ana));
        let path = crate::person::config_file(&root);
        let text = fs::read_to_string(&path).unwrap();
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        let settings = config.person.unwrap();
        assert_eq!(
            (settings.name.as_str(), settings.admin.as_str()),
            ("ana", "georgi")
        );
        assert_eq!(config.machines.prefix, "muxscope.ana.");
        assert_eq!(config.machines.checkouts, root.join("home/projects"));
        assert_eq!(config.master.project, MASTER);
        assert!(!config.plugins["host-tmux"].enabled);
        assert!(config.plugins.contains_key("github"));
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // What the admin added by hand stays; what Muxscope owns comes back.
        let edited = text.replace("prefix = \"muxscope.ana.\"", "prefix = \"x-\"")
            + "\n[plugins.ntfy]\nenabled = false\nurl = \"https://ntfy.sh/t\"\n";
        fs::write(&path, &edited).unwrap();
        assert!(!person_current(&ana));
        assert!(write_person(&ana).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("ntfy.sh/t") && text.contains("muxscope.ana."),
            "{text}"
        );
        // Another admin's GitHub app is never written without one.
        let without = person(&root, &machines, &limits, None);
        let tables = without.tables().unwrap();
        assert!(tables["plugins"].get("github").is_none());
    }

    #[test]
    fn share_writes_the_marker_the_worker_reads() {
        let folder = tempfile::tempdir().unwrap();
        let modes = super::super::registry::Modes {
            claude: super::super::registry::Mode::Own,
            ..Default::default()
        };
        share(folder.path(), modes).unwrap();
        assert_eq!(
            shared(&crate::person::state_directory(folder.path())),
            Some(modes)
        );
    }
}
