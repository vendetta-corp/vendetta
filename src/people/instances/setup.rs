//! A person's folder, as the admin writes it: their config, which the admin
//! owns (the tables Vendetta sets are written again on every add and update;
//! anything else in the file is kept), what they take from the admin, and
//! their address. Nothing here runs as anyone else.

use anyhow::{Context, Result};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The Master's container project in every person's Vendetta.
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
    pub(crate) machines: &'a crate::people::machines::Settings,
    pub(crate) limits: &'a crate::people::person::Limits,
    /// Settings their copies of the admin's plugins take, by plugin, as
    /// those plugins declare them (`inherit`, docs/protocol.md "Providers").
    pub(crate) inherited: &'a toml::Table,
    /// The plugin serving the apps (`serves_apps`): its table's `listen` and
    /// `public_url` are their endpoint.
    pub(crate) apps: &'a str,
    /// They have a Master; without, `[master] project` is empty.
    pub(crate) master: bool,
}

impl Person<'_> {
    /// Where new and cloned projects of theirs are made.
    pub(crate) fn checkouts(&self) -> PathBuf {
        self.root.join("home/projects")
    }

    /// The tables Vendetta owns in their config.
    fn tables(&self) -> Result<toml::Table> {
        let settings = crate::people::person::Settings {
            name: self.name.into(),
            admin: self.admin.into(),
            root: self.root.into(),
            links: self.links.into(),
        };
        let mut machines = toml::Table::new();
        machines.insert("runtime".into(), "podman".into());
        if self.machines.runtime == crate::people::machines::Kind::Podman
            && let Some(path) = &self.machines.runtime_path
        {
            machines.insert("runtime_path".into(), path.display().to_string().into());
        }
        machines.insert("image".into(), self.machines.image.clone().into());
        machines.insert("prefix".into(), format!("vendetta.{}.", self.name).into());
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
        if !self.machines.instructions.trim().is_empty() {
            machines.insert(
                "instructions".into(),
                self.machines.instructions.clone().into(),
            );
        }
        let text = format!(
            "[master]\nproject = \"{}\"\n{}\n\
             [plugins.{}]\nlisten = \"127.0.0.1:{}\"\npublic_url = \"{}\"\n\n\
             [plugins.dashboard]\n\n\
             [plugins.host-tmux]\nenabled = false\nsocket = {:?}\n",
            if self.master { MASTER } else { "" },
            // Off, their Master's project is kept for it, out of their lists.
            if self.master {
                String::new()
            } else {
                format!("kept = \"{MASTER}\"\n")
            },
            self.apps,
            self.port,
            self.public_url,
            self.runtime.join("tmux.sock").display().to_string(),
        );
        let mut tables: toml::Table = toml::from_str(&text)?;
        tables.insert("person".into(), toml::Value::try_from(settings)?);
        tables.insert("machines".into(), machines.into());
        let plugins = tables
            .get_mut("plugins")
            .and_then(toml::Value::as_table_mut)
            .context("plugins")?;
        for (plugin, inherited) in self.inherited {
            let Some(inherited) = inherited.as_table() else {
                continue;
            };
            // What Vendetta sets in a table wins over what a plugin declares.
            let table = plugins
                .entry(plugin.clone())
                .or_insert_with(|| toml::Table::new().into())
                .as_table_mut()
                .context("a plugin table")?;
            for (key, value) in inherited {
                table.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        Ok(tables)
    }
}

/// `current` with Vendetta's tables set: each one it owns replaced whole,
/// the apps' plugin's `listen` and `public_url` set and the rest of its table kept,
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
        crate::people::person::state_home(person.root),
        crate::people::person::state_directory(person.root),
        crate::people::person::config_home(person.root),
        crate::people::person::config_home(person.root).join("vendetta"),
        person.root.join("home"),
        person.checkouts(),
    ] {
        private_folder(&folder)?;
    }
    let path = crate::people::person::config_file(person.root);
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
    let path = crate::people::person::config_file(person.root);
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
    let state = crate::people::person::state_directory(root);
    private_folder(&state)?;
    write_replacing(&state.join(SHARED), &serde_json::to_string(&modes)?, 0o600)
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

    fn person<'a>(
        root: &'a Path,
        machines: &'a crate::people::machines::Settings,
        limits: &'a crate::people::person::Limits,
        inherited: &'a toml::Table,
    ) -> Person<'a> {
        Person {
            name: "ana",
            admin: "georgi",
            root,
            links: Path::new("/run/user/1000/vendetta/links"),
            runtime: Path::new("/run/user/1000/vendetta/people/ana"),
            port: 8744,
            public_url: "wss://h.ts.net:8744/v1",
            machines,
            limits,
            inherited,
            apps: "chats",
            master: true,
        }
    }

    #[test]
    fn the_config_is_the_admins_and_keeps_the_rest() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("people/ana");
        let machines = crate::people::machines::Settings {
            image: "vendetta-machine".into(),
            instructions: "Pull before you start.\nPush when done.".into(),
            ..Default::default()
        };
        let limits = crate::people::person::Limits::default();
        let inherited: toml::Table = toml::from_str(
            "[github]\nclient_id = \"Iv1.abc\"\n[host-tmux]\nsocket = \"/elsewhere\"\n",
        )
        .unwrap();
        let ana = person(&root, &machines, &limits, &inherited);
        assert!(write_person(&ana).unwrap());
        assert!(!write_person(&ana).unwrap(), "nothing changes twice");
        assert!(person_current(&ana));
        let path = crate::people::person::config_file(&root);
        let text = fs::read_to_string(&path).unwrap();
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        let settings = config.person.unwrap();
        assert_eq!(
            (settings.name.as_str(), settings.admin.as_str()),
            ("ana", "georgi")
        );
        assert_eq!(config.machines.prefix, "vendetta.ana.");
        assert_eq!(config.machines.checkouts, root.join("home/projects"));
        assert_eq!(
            config.machines.instructions,
            "Pull before you start.\nPush when done."
        );
        assert_eq!(config.master.project, MASTER);
        assert!(!config.plugins["host-tmux"].enabled);
        assert!(config.plugins["dashboard"].enabled);
        let app = config.plugins["chats"].settings::<toml::Table>().unwrap();
        assert_eq!(app["listen"].as_str(), Some("127.0.0.1:8744"));
        assert_eq!(
            config.plugins["github"].settings::<toml::Table>().unwrap()["client_id"].as_str(),
            Some("Iv1.abc")
        );
        // A table Vendetta sets keeps its own values.
        assert_ne!(
            config.plugins["host-tmux"]
                .settings::<toml::Table>()
                .unwrap()["socket"]
                .as_str(),
            Some("/elsewhere")
        );
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // What the admin added by hand stays; what Vendetta owns comes back.
        let edited = text.replace("prefix = \"vendetta.ana.\"", "prefix = \"x-\"")
            + "\n[plugins.ntfy]\nenabled = false\nurl = \"https://ntfy.sh/t\"\n";
        fs::write(&path, &edited).unwrap();
        assert!(!person_current(&ana));
        assert!(write_person(&ana).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("ntfy.sh/t") && text.contains("vendetta.ana."),
            "{text}"
        );
        // Without a Master, `[master] project` is empty.
        let off = Person {
            master: false,
            ..person(&root, &machines, &limits, &inherited)
        };
        assert!(!person_current(&off));
        assert!(write_person(&off).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        let config: crate::config::Config = toml::from_str(&text).unwrap();
        assert_eq!(config.master.project, "");
        assert_eq!(config.master.kept, MASTER);
        // Nothing is inherited that no plugin declares.
        let none = toml::Table::new();
        let without = person(&root, &machines, &limits, &none);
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
            shared(&crate::people::person::state_directory(folder.path())),
            Some(modes)
        );
    }
}
