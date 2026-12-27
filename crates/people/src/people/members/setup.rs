//! A person's folder, as the admin writes it: their config, which the admin
//! owns (the tables Vendetta sets are written again on every add and update;
//! anything else in the file is kept), and their address. Nothing here runs as anyone else.

use anyhow::{Context, Result};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Everything a person's config says that the admin decides.
pub struct Person<'a> {
    pub name: &'a str,
    pub admin: &'a str,
    pub root: &'a Path,
    pub links: &'a Path,
    /// Their `XDG_RUNTIME_DIR`, where the tmux socket they never use is named.
    pub runtime: &'a Path,
    pub port: u16,
    pub public_url: &'a str,
    /// The admin's `[sandboxes]`, for the image, runtime, and Claude proxy mode.
    pub sandboxes: &'a vendetta_base::settings::sandboxes::Settings,
    pub limits: &'a vendetta_base::settings::person::Limits,
    /// Settings their copies of the admin's plugins take, by plugin, as
    /// those plugins declare them (`inherit`, docs/protocol.md "Providers").
    pub inherited: &'a toml::Table,
    /// The plugin serving the apps (`serves_apps`): its table's `listen` and
    /// `public_url` are their endpoint.
    pub apps: &'a str,
    /// The admin's own `web_address` there, whose page their endpoint takes too.
    pub web_address: Option<&'a str>,
    /// They have a Master; without, their config has no `[master.start]`.
    pub master: bool,
}

impl Person<'_> {
    /// Where new and cloned projects of theirs are made.
    pub fn checkouts(&self) -> PathBuf {
        self.root.join("home/projects")
    }

    /// The tables Vendetta owns in their config.
    fn tables(&self) -> Result<toml::Table> {
        let settings = vendetta_base::settings::person::Settings {
            name: self.name.into(),
            admin: self.admin.into(),
            root: self.root.into(),
            links: self.links.into(),
        };
        let mut sandboxes = toml::Table::new();
        let people = crate::people::sandboxes::provisioner::people();
        sandboxes.insert("runtime".into(), people.clone().into());
        if self.sandboxes.runtime == people
            && let Some(path) = &self.sandboxes.runtime_path
        {
            sandboxes.insert("runtime_path".into(), path.display().to_string().into());
        }
        sandboxes.insert("image".into(), self.sandboxes.image.clone().into());
        sandboxes.insert("prefix".into(), format!("vendetta.{}.", self.name).into());
        sandboxes.insert("memory".into(), self.limits.memory.clone().into());
        sandboxes.insert("cpus".into(), self.limits.cpus.into());
        sandboxes.insert("pids".into(), i64::from(self.limits.pids).into());
        sandboxes.insert("max_projects".into(), (self.limits.sandboxes as i64).into());
        sandboxes.insert(
            "checkouts".into(),
            self.checkouts().display().to_string().into(),
        );
        sandboxes.insert(
            "claude_proxy".into(),
            self.sandboxes.claude_proxy.name().into(),
        );
        if !self.sandboxes.instructions.trim().is_empty() {
            sandboxes.insert(
                "instructions".into(),
                self.sandboxes.instructions.clone().into(),
            );
        }
        let text = format!(
            "{}\n\
             [plugins.{}]\nlisten = \"127.0.0.1:{}\"\npublic_url = \"{}\"\n\n\
             [plugins.dashboard]\n\n\
             [plugins.pictures]\n\n\
             [plugins.apps]\n\n\
             [plugins.terminal-tmux]\nenabled = false\nsocket = {:?}\n",
            // Their Master runs in their Chats sandbox project.
            if self.master {
                "[master.start]\n"
            } else {
                "[master]\n"
            },
            self.apps,
            self.port,
            self.public_url,
            self.runtime.join("tmux.sock").display().to_string(),
        );
        let mut tables: toml::Table = toml::from_str(&text)?;
        tables.insert("person".into(), toml::Value::try_from(settings)?);
        tables.insert("sandboxes".into(), sandboxes.into());
        let plugins = tables
            .get_mut("plugins")
            .and_then(toml::Value::as_table_mut)
            .context("plugins")?;
        if let Some(web_address) = self.web_address
            && let Some(app) = plugins
                .get_mut(self.apps)
                .and_then(|app| app.as_table_mut())
        {
            app.insert("web_address".into(), web_address.into());
        }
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
/// the apps' plugin's `listen`, `public_url` and `web_address` set and the rest of its table kept,
/// every other table kept.
pub(crate) fn config_with(current: Option<&str>, person: &Person) -> Result<String> {
    let mut config: toml::Table = match current {
        Some(raw) => toml::from_str(raw).context("Their config.toml must parse")?,
        None => toml::Table::new(),
    };
    let tables = person.tables()?;
    for key in ["person", "sandboxes", "master"] {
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
        if name == person.apps && person.web_address.is_none() {
            theirs.remove("web_address");
        }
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
    let parsed: vendetta_base::config::Config = toml::from_str(&text).context("Their config")?;
    parsed.person.context("[person]")?.validate()?;
    if current.as_deref() == Some(text.as_str()) {
        return Ok(false);
    }
    write_replacing(&path, &text, 0o600)?;
    Ok(true)
}

/// Sets the admin's `web_address` in their config at `path` and keeps the rest: what their worker
/// reads as it starts, before a `people update` writes the whole.
pub(super) fn write_web_address(path: &Path, apps: &str, web_address: &str) -> Result<()> {
    let mut config: toml::Table = toml::from_str(&fs::read_to_string(path)?)?;
    let app = config
        .get_mut("plugins")
        .and_then(|plugins| plugins.get_mut(apps))
        .and_then(toml::Value::as_table_mut)
        .context("Their config has no table for the apps' plugin")?;
    if app.get("web_address").and_then(toml::Value::as_str) == Some(web_address) {
        return Ok(());
    }
    app.insert("web_address".into(), web_address.into());
    write_replacing(path, &toml::to_string(&config)?, 0o600)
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

use vendetta_base::files::write_replacing;

#[cfg(test)]
mod tests {
    use super::*;

    fn person<'a>(
        root: &'a Path,
        sandboxes: &'a vendetta_base::settings::sandboxes::Settings,
        limits: &'a vendetta_base::settings::person::Limits,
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
            sandboxes,
            limits,
            inherited,
            apps: "chats",
            web_address: None,
            master: true,
        }
    }

    #[test]
    fn the_config_is_the_admins_and_keeps_the_rest() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("people/ana");
        let sandboxes = vendetta_base::settings::sandboxes::Settings {
            image: "vendetta-sandbox".into(),
            instructions: "Pull before you start.\nPush when done.".into(),
            ..Default::default()
        };
        let limits = vendetta_base::settings::person::Limits::default();
        let inherited: toml::Table = toml::from_str(
            "[github]\nclient_id = \"Iv1.abc\"\n[terminal-tmux]\nsocket = \"/elsewhere\"\n",
        )
        .unwrap();
        let ana = person(&root, &sandboxes, &limits, &inherited);
        assert!(write_person(&ana).unwrap());
        assert!(!write_person(&ana).unwrap(), "nothing changes twice");
        assert!(person_current(&ana));
        let path = crate::people::person::config_file(&root);
        let text = fs::read_to_string(&path).unwrap();
        let config: vendetta_base::config::Config = toml::from_str(&text).unwrap();
        let settings = config.person.unwrap();
        assert_eq!(
            (settings.name.as_str(), settings.admin.as_str()),
            ("ana", "georgi")
        );
        assert_eq!(config.sandboxes.prefix, "vendetta.ana.");
        assert_eq!(config.sandboxes.checkouts, root.join("home/projects"));
        assert_eq!(
            config.sandboxes.instructions,
            "Pull before you start.\nPush when done."
        );
        assert!(config.master.on());
        assert!(!config.plugins["terminal-tmux"].enabled);
        assert!(config.plugins["dashboard"].enabled);
        // Their own apps plugin: their sources, installs, and own apps.
        assert!(config.plugins["apps"].enabled);
        let app = config.plugins["chats"].settings::<toml::Table>().unwrap();
        assert_eq!(app["listen"].as_str(), Some("127.0.0.1:8744"));
        assert_eq!(
            config.plugins["github"].settings::<toml::Table>().unwrap()["client_id"].as_str(),
            Some("Iv1.abc")
        );
        // A table Vendetta sets keeps its own values.
        assert_ne!(
            config.plugins["terminal-tmux"]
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
        // Without a Master, there is no `[master.start]`.
        let off = Person {
            master: false,
            ..person(&root, &sandboxes, &limits, &inherited)
        };
        assert!(!person_current(&off));
        assert!(write_person(&off).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        let config: vendetta_base::config::Config = toml::from_str(&text).unwrap();
        assert!(!config.master.on());
        // The admin's web address comes, and goes with it.
        let address = |web_address| {
            let given = Person {
                web_address,
                ..person(&root, &sandboxes, &limits, &inherited)
            };
            write_person(&given).unwrap();
            let config: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
            let chats = &config["plugins"]["chats"];
            assert_eq!(chats["listen"].as_str(), Some("127.0.0.1:8744"));
            chats.get("web_address").cloned()
        };
        let web = "https://web.example";
        assert_eq!(address(Some(web)), Some(web.into()));
        assert_eq!(address(None), None);
        // Their worker takes it as it starts, and what an update then writes is the same.
        write_web_address(&path, "chats", web).unwrap();
        let given = Person {
            web_address: Some(web),
            ..person(&root, &sandboxes, &limits, &inherited)
        };
        assert!(!write_person(&given).unwrap());
        // Nothing is inherited that no plugin declares.
        let none = toml::Table::new();
        let without = person(&root, &sandboxes, &limits, &none);
        let tables = without.tables().unwrap();
        assert!(tables["plugins"].get("github").is_none());
    }
}
