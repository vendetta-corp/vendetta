//! tmux as a Muxscope host.
use crate::{Tmux, exact_id, input};
use anyhow::{Context, Result, ensure};
use muxscope_host::{
    Backend, Input, KeyPress, LaunchDestination, LaunchReceipt, Pane, Pin, Placement, Root, Scope,
    Screen, Session, TMUX, TerminalRef, Viewport,
};

/// Pane IDs, newest first, recorded by the focus hooks `muxscope-host-tmux` sets.
const FOCUS_OPTION: &str = "@muxscope-focus";

const VIEWPORTS: &str = "#{client_name}\t#{client_pid}\t#{pane_id}\t#{session_id}\t#{session_name}\t#{window_id}\t#{client_activity}\t#{client_width}\t#{client_height}\t#{client_termname}\t#{pane_tty}\t#{window_zoomed_flag}";

fn viewport(line: &str) -> Option<Viewport> {
    let fields: Vec<_> = line.split('\t').collect();
    let [
        id,
        pid,
        pane,
        session,
        session_name,
        window,
        activity,
        width,
        height,
        terminal,
        tty,
        zoomed,
    ] = fields[..]
    else {
        return None;
    };
    Some(Viewport {
        id: id.to_owned(),
        pid: pid.parse().ok()?,
        pane: pane.to_owned(),
        session: session.to_owned(),
        session_name: session_name.to_owned(),
        window: window.to_owned(),
        activity: activity.parse().ok()?,
        width: width.parse().ok()?,
        height: height.parse().ok()?,
        terminal: terminal.to_owned(),
        pane_tty: tty.to_owned(),
        zoomed: zoomed == "1",
    })
}

impl Backend for Tmux {
    fn kind(&self) -> String {
        TMUX.into()
    }

    fn persistent(&self) -> bool {
        true
    }

    fn server_key(&self) -> Result<String> {
        Tmux::server_key(self)
    }

    fn panes(&self) -> Result<Vec<Pane>> {
        Tmux::panes(self)
    }

    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        Tmux::sessions(self)
    }

    fn capture(&self, pane: &TerminalRef, lines: u32) -> Result<String> {
        Tmux::capture(self, pane, lines)
    }

    fn screen(&self, pane: &TerminalRef, viewer_tty: Option<&str>) -> Result<Screen> {
        Tmux::at(pane)?.screen(&pane.target, viewer_tty)
    }

    fn pane_viewers(&self, pane: &TerminalRef) -> Result<String> {
        Tmux::pane_viewers(self, pane)
    }

    fn input_revision(&self, server: &str, pane: &str) -> Result<String> {
        Tmux::input_revision(self, server, pane)
    }

    fn input_revisions(&self) -> String {
        Tmux::input_revisions(self)
    }

    fn input(&self, pin: &Pin, what: &Input) -> Result<()> {
        let target = input::Target::new(pin)?;
        match what {
            Input::Key(key) => target.key(self, key.to_event().context("Unknown key")?),
            Input::Paste(text) => target.paste(self, text),
            Input::Submit(text) => target.submit(self, text),
        }
    }

    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
        Tmux::launch_project(self, destination)
    }

    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        Tmux::place(self, cwd, destination, command)
    }

    fn root(&self, location: &TerminalRef) -> Result<Root> {
        Tmux::root(self, location)
    }

    fn viewports(&self) -> Result<Vec<Viewport>> {
        if !self.server_running()? {
            return Ok(Vec::new());
        }
        let mut viewports: Vec<_> = self
            .call(&["list-clients", "-F", VIEWPORTS])?
            .lines()
            .filter_map(viewport)
            .collect();
        viewports.sort_by_key(|viewport| std::cmp::Reverse(viewport.activity));
        Ok(viewports)
    }

    fn current_viewport(&self, viewport: Option<&str>, pid: u32) -> Result<Option<String>> {
        Ok(self
            .navigation_client(viewport, pid)?
            .map(|client| client.into_owned()))
    }

    fn current_pane(&self, pid: u32) -> Result<Option<String>> {
        let Some((environment, pane)) = crate::pane_environment(pid) else {
            return Ok(None);
        };
        let Some((socket, _)) = environment
            .rsplit_once(',')
            .and_then(|(prefix, _)| prefix.rsplit_once(','))
        else {
            return Ok(None);
        };
        if Tmux::new(Some(socket.into()))?.socket != self.socket {
            return Ok(None);
        }
        Ok(pane.filter(|pane| !pane.is_empty()))
    }

    fn graphics_pass(&self) -> Result<bool> {
        let allowed = self.call(&["show-options", "-gv", "allow-passthrough"])?;
        Ok(matches!(allowed.trim(), "on" | "all"))
    }

    fn open(&self, viewport: Option<&str>, location: &TerminalRef) -> Result<()> {
        Tmux::open(self, viewport, location)
    }

    fn zoom(&self, viewport: Option<&str>, location: &TerminalRef, zoomed: bool) -> Result<()> {
        Tmux::zoom(self, viewport, location, zoomed)
    }

    fn fit(&self, location: &TerminalRef, width: u16, height: u16) -> Result<()> {
        Tmux::fit(self, location, width, height)
    }

    fn create_session(&self, name: &str, cwd: &str) -> Result<TerminalRef> {
        Tmux::create_session(self, name, cwd)
    }

    fn rename(&self, scope: Scope, location: &TerminalRef, name: &str) -> Result<()> {
        let target = location.target.as_str();
        let args: [&str; 5] = match scope {
            Scope::Session => ["rename-session", "-t", target, "--", name],
            Scope::Window => ["rename-window", "-t", target, "--", name],
            Scope::Pane => ["select-pane", "-t", target, "-T", name],
        };
        Tmux::at(location)?.call(&args)?;
        Ok(())
    }

    fn close(&self, scope: Scope, location: &TerminalRef) -> Result<()> {
        let command = match scope {
            Scope::Session => "kill-session",
            Scope::Window => "kill-window",
            Scope::Pane => "kill-pane",
        };
        Tmux::at(location)?.call(&[command, "-t", &location.target])?;
        Ok(())
    }

    fn popup(&self, viewport: &str, title: &str, command: &[&str]) -> Result<()> {
        Tmux::popup(self, viewport, title, command)
    }

    fn native_chooser(&self, _viewport: Option<&str>) -> Result<()> {
        self.call(&["choose-tree", "-NZ"])?;
        Ok(())
    }

    fn recent_panes(&self) -> Result<Vec<String>> {
        Ok(self
            .call(&["show-options", "-gqv", FOCUS_OPTION])?
            .split_whitespace()
            .map(str::to_owned)
            .collect())
    }

    fn press(&self, pane: &str, key: &KeyPress) -> Result<()> {
        ensure!(exact_id(pane, '%'), "Invalid pane");
        let keys = key
            .to_event()
            .and_then(input::encode)
            .context("Unknown key")?;
        let mut args = vec!["send-keys", "-t", pane];
        args.extend(keys.split_whitespace());
        self.call(&args)?;
        Ok(())
    }

    fn placement(&self, pid: u32, start: &str) -> Result<Option<Placement>> {
        let Some((server, session, pane)) = crate::hook_placement(pid) else {
            return Ok(None);
        };
        let shown = crate::hook_pane(&server, &session, &pane, pid, start);
        Ok(Some(Placement {
            server,
            session,
            pane,
            project: shown
                .as_ref()
                .map(|shown| shown.project.clone())
                .unwrap_or_default(),
            tab: shown
                .as_ref()
                .map(|shown| shown.tab.clone())
                .unwrap_or_default(),
            managed: shown.and_then(|shown| shown.managed),
        }))
    }

    fn attach_command(&self, location: &TerminalRef) -> Result<Option<Vec<String>>> {
        Tmux::at(location)?;
        let socket = self.socket.to_str().context("Non-UTF8 socket")?;
        Ok(Some(vec![
            "tmux".into(),
            "-u".into(),
            "-S".into(),
            socket.into(),
            "attach-session".into(),
            "-t".into(),
            location.target.clone(),
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_record_becomes_a_viewport() {
        let line = "/dev/pts/1\t42\t%3\t$1\tproject\t@2\t99\t120\t40\txterm-kitty\t/dev/pts/9\t1";
        let viewport = viewport(line).unwrap();
        assert_eq!(viewport.id, "/dev/pts/1");
        assert_eq!(viewport.pid, 42);
        assert_eq!(viewport.pane, "%3");
        assert_eq!(viewport.session_name, "project");
        assert_eq!(viewport.activity, 99);
        assert_eq!(viewport.terminal, "xterm-kitty");
        assert!(viewport.zoomed);
        assert!(super::viewport("short").is_none());
    }
}
