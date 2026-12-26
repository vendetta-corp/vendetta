//! A service of the user's own (the coordinator's, the web app's), enabled and started: the systemd
//! user unit, or the launchd agent, each placed from `integrations/` when missing.

use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};

pub(crate) struct Service {
    /// The program it runs, in the install's bin folder.
    pub(crate) program: &'static str,
    pub(crate) unit: &'static str,
    pub(crate) unit_text: &'static str,
    pub(crate) label: &'static str,
    pub(crate) plist: &'static str,
}

const WEB: Service = Service {
    program: "vendetta-web",
    unit: "vendetta-web.service",
    unit_text: include_str!("../../../integrations/vendetta-web.service"),
    label: "dev.vendetta.web",
    plist: include_str!("../../../integrations/dev.vendetta.web.plist"),
};

/// `vendetta web setup`.
pub fn web_setup() -> Result<()> {
    let program = crate::update::layout::Layout::new()?.bin.join(WEB.program);
    ensure!(
        program.is_file(),
        "{} is missing: vendetta plugin install web",
        program.display()
    );
    match WEB.start()? {
        Some(started) => println!("{started}"),
        None => println!("No user service manager here; start it with `vendetta-web`."),
    }
    println!(
        "\nNext:\n\
         \x20 Reach it from your devices over TLS: on this host's worker, set\n\
         \x20 [plugins.tailscale] web = \"vendetta\", or use your own proxy to 127.0.0.1:8742.\n\
         \x20 Name its address in [plugins.app] web_address, so your hosts accept it."
    );
    Ok(())
}

impl Service {
    /// Enables and (re)starts the service; `None` without a user service manager.
    pub(crate) fn start(&self) -> Result<Option<String>> {
        if cfg!(target_os = "macos") {
            return self.launchd().map(Some);
        }
        let user_manager = vendetta_instance::command("systemctl")
            .args(["--user", "show-environment"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if !user_manager {
            return Ok(None);
        }
        let unit = config_home()?.join("systemd/user").join(self.unit);
        place(&unit, self.unit_text)?;
        for args in [
            &["daemon-reload"][..],
            &["enable", self.unit],
            &["restart", self.unit],
        ] {
            run("systemctl", &[&["--user"][..], args].concat())?;
        }
        let unit = self.unit;
        Ok(Some(format!(
            "Started {unit}; it runs from login on. Stop it with `systemctl --user disable --now {unit}`."
        )))
    }

    fn launchd(&self) -> Result<String> {
        let label = self.label;
        let home =
            PathBuf::from(vendetta_protocol_rt::dirs::var_os("HOME").context("HOME is not set")?);
        let plist = home
            .join("Library/LaunchAgents")
            .join(format!("{label}.plist"));
        let binary = crate::update::layout::Layout::new()?.bin.join(self.program);
        let path = vendetta_instance::var("PATH").unwrap_or_default();
        place(&plist, &self.render_plist(&binary.to_string_lossy(), &path))?;
        // SAFETY: getuid has no preconditions.
        let domain = format!("gui/{}", unsafe { libc::getuid() });
        let service = format!("{domain}/{label}");
        // The agent is placed disabled; enabling it lasts across logins.
        run("launchctl", &["enable", &service])?;
        let _ = vendetta_instance::command("launchctl")
            .args(["bootout", &service])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        run(
            "launchctl",
            &["bootstrap", &domain, &plist.to_string_lossy()],
        )?;
        Ok(format!(
            "Started {label}; it runs from login on. Stop it with `launchctl bootout {service}` and `launchctl disable {service}`."
        ))
    }

    /// The launchd agent from its template, as install.sh renders it.
    fn render_plist(&self, binary: &str, path: &str) -> String {
        let xml = |text: &str| {
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        self.plist
            .replace("@VENDETTA@", &xml(binary))
            .replace("@PATH@", &xml(path))
    }
}

/// Writes a service file that is not there yet; install.sh's stays.
fn place(path: &Path, text: &str) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("Make {}", parent.display()))?;
    }
    vendetta_base::files::write_replacing(path, text, 0o644)
}

fn config_home() -> Result<PathBuf> {
    vendetta_base::config::default_path()
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .context("No config folder")
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let status = vendetta_instance::command(program)
        .args(args)
        .stdin(Stdio::null())
        .status()
        .with_context(|| format!("Run {program}"))?;
    ensure!(
        status.success(),
        "`{program} {}` failed ({status})",
        args.join(" ")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plist_names_the_program_escaped() {
        let plist = WEB.render_plist("/Users/a&b/.local/bin/vendetta-web", "/usr/bin:/bin");
        assert!(plist.contains("<string>/Users/a&amp;b/.local/bin/vendetta-web</string>"));
        assert!(plist.contains("<string>/usr/bin:/bin</string>"));
        assert!(plist.contains(WEB.label) && !plist.contains('@'));
    }
}
