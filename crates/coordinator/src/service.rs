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

const NOTIFY_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>dev.vendetta.notify</string>
    <key>ProgramArguments</key>
    <array><string>@VENDETTA@</string><string>notify</string><string>run</string></array>
    <key>EnvironmentVariables</key>
    <dict><key>PATH</key><string>@PATH@</string></dict>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>ThrottleInterval</key><integer>5</integer>
    <key>ExitTimeOut</key><integer>35</integer>
    <key>AbandonProcessGroup</key><true/>
</dict>
</plist>
"#;

const SCHEDULE_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>dev.vendetta.schedule</string>
    <key>ProgramArguments</key>
    <array><string>@VENDETTA@</string><string>schedule</string><string>run</string></array>
    <key>EnvironmentVariables</key>
    <dict><key>PATH</key><string>@PATH@</string></dict>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>ThrottleInterval</key><integer>5</integer>
    <key>ExitTimeOut</key><integer>35</integer>
    <key>AbandonProcessGroup</key><true/>
</dict>
</plist>
"#;

const NOTIFY: Service = Service {
    program: "vendetta",
    unit: "vendetta-notify.service",
    unit_text: include_str!("../../../integrations/vendetta-notify.service"),
    label: "dev.vendetta.notify",
    plist: NOTIFY_PLIST,
};

const SCHEDULE: Service = Service {
    program: "vendetta",
    unit: "vendetta-schedule.service",
    unit_text: include_str!("../../../integrations/vendetta-schedule.service"),
    label: "dev.vendetta.schedule",
    plist: SCHEDULE_PLIST,
};

/// Enables and starts this computer's worker services (`vendetta-notify` and
/// `vendetta-schedule`); `None` without a user service manager.
pub fn start_worker_services() -> Result<Option<Vec<String>>> {
    if vendetta_instance::var("VENDETTA_TEST_NO_SERVICE").is_ok() {
        return Ok(None);
    }
    let mut started = Vec::new();
    for service in [&NOTIFY, &SCHEDULE] {
        match service.start()? {
            Some(line) => started.push(line),
            None => return Ok(None),
        }
    }
    Ok(Some(started))
}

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
         \x20 Open http://127.0.0.1:8742 on this computer, and pair it with the link\n\
         \x20 `vendetta app pair` prints.\n\
         \x20 To reach it from your other devices over TLS: on this host's worker, set\n\
         \x20 [plugins.tailscale] web = \"vendetta-web\", or use your own proxy to 127.0.0.1:8742.\n\
         \x20 Name its address in [plugins.app] web_address, so your hosts accept it."
    );
    Ok(())
}

/// Before `vendetta-web` is removed: ends it and has it start no more.
pub fn web_stop() -> Result<()> {
    WEB.stop()
}

impl Service {
    /// Ends the service and has it start no more; its file stays. Nothing without that file here.
    fn stop(&self) -> Result<()> {
        if vendetta_instance::var("VENDETTA_TEST_NO_SERVICE").is_ok() {
            return Ok(());
        }
        if cfg!(target_os = "macos") {
            let (plist, _, service) = self.agent()?;
            if plist.exists() {
                end_agent(&service);
                run("launchctl", &["disable", &service])?;
            }
            return Ok(());
        }
        if self.unit_path()?.exists() && user_manager() {
            run("systemctl", &["--user", "disable", "--now", self.unit])?;
        }
        Ok(())
    }

    fn unit_path(&self) -> Result<PathBuf> {
        Ok(config_home()?.join("systemd/user").join(self.unit))
    }

    /// The launchd agent's file, its domain, and its name there.
    fn agent(&self) -> Result<(PathBuf, String, String)> {
        let home =
            PathBuf::from(vendetta_protocol_rt::dirs::var_os("HOME").context("HOME is not set")?);
        let label = self.label;
        // SAFETY: getuid has no preconditions.
        let domain = format!("gui/{}", unsafe { libc::getuid() });
        let service = format!("{domain}/{label}");
        let plist = home.join(format!("Library/LaunchAgents/{label}.plist"));
        Ok((plist, domain, service))
    }

    /// Enables and (re)starts the service; `None` without a user service manager.
    pub(crate) fn start(&self) -> Result<Option<String>> {
        if vendetta_instance::var("VENDETTA_TEST_NO_SERVICE").is_ok() {
            return Ok(None);
        }
        if cfg!(target_os = "macos") {
            return self.launchd().map(Some);
        }
        if !user_manager() {
            return Ok(None);
        }
        place(&self.unit_path()?, self.unit_text)?;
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
        let (plist, domain, service) = self.agent()?;
        let binary = crate::update::layout::Layout::new()?.bin.join(self.program);
        let path = vendetta_instance::var("PATH").unwrap_or_default();
        place(&plist, &self.render_plist(&binary.to_string_lossy(), &path))?;
        // The agent is placed disabled; enabling it lasts across logins.
        run("launchctl", &["enable", &service])?;
        end_agent(&service);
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

/// Whether systemd runs services of this user's own here.
fn user_manager() -> bool {
    vendetta_instance::command("systemctl")
        .args(["--user", "show-environment"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Ends a launchd agent; one that does not run is no error.
fn end_agent(service: &str) {
    let _ = vendetta_instance::command("launchctl")
        .args(["bootout", service])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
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
    #[test]
    fn a_stopped_service_starts_no_more() {
        let folder = tempfile::tempdir().unwrap();
        let (bin, calls) = (folder.path().join("bin"), folder.path().join("calls"));
        std::fs::create_dir(&bin).unwrap();
        for manager in ["systemctl", "launchctl"] {
            let path = bin.join(manager);
            std::fs::write(
                &path,
                format!("#!/bin/sh\necho \"$*\" >> '{}'\n", calls.display()),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        }
        let instance = vendetta_instance::Instance::new("service-stop");
        instance.set_var("HOME", folder.path());
        instance.set_var("XDG_CONFIG_HOME", folder.path().join("config"));
        instance.set_var("PATH", bin.as_os_str());
        instance.run(|| {
            web_stop().unwrap();
            assert!(!calls.exists(), "it was never set up here");
            let mac = cfg!(target_os = "macos");
            let file = if mac {
                WEB.agent().unwrap().0
            } else {
                WEB.unit_path().unwrap()
            };
            assert!(file.starts_with(folder.path()));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "").unwrap();
            web_stop().unwrap();
            let calls = std::fs::read_to_string(&calls).unwrap();
            let last = calls.lines().last().unwrap();
            if mac {
                assert!(calls.starts_with("bootout gui/"), "{calls}");
                assert!(last.starts_with("disable gui/") && last.ends_with("/dev.vendetta.web"));
            } else {
                assert_eq!(last, "--user disable --now vendetta-web.service");
            }
        });
    }
}
