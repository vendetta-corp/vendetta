//! The terminal terminals as the chooser reaches them over their sockets
//! ([`vendetta_terminal::client::Terminals`]), and the pane that carries the agents
//! the worker placed in it.
use std::path::PathBuf;
pub(crate) use vendetta_terminal::{
    Input as Typed, KeyPress, Pin, TerminalRef,
    client::{Terminals, pinned},
    is_shell, validate_session,
};

/// A terminal pane with the agents the worker listed in it.
pub(crate) type Pane = vendetta_terminal::Pane<vendetta_protocol::agent::Agent>;

/// Every terminal of this user on the tmux server at `socket`.
pub(crate) fn terminals(socket: PathBuf) -> Terminals {
    Terminals::new(
        socket,
        vendetta_terminal::client::Settings {
            default_kind: Box::new(crate::launch_options::terminal),
            raise: Box::new(|pid| {
                let _ = crate::ui::focus_window(pid);
            }),
            discover: !cfg!(test),
            // The chooser launches through the worker; it never waits for one.
            expected: Box::new(|_| false),
            local: Vec::new(),
        },
    )
}

/// A terminal's key event as any terminal types it; `None` for a key no
/// terminal can be sent.
pub(crate) fn key_press(event: crossterm::event::KeyEvent) -> Option<KeyPress> {
    use crossterm::event::{KeyCode, KeyModifiers};
    let modifiers = event.modifiers;
    if modifiers.intersects(KeyModifiers::SUPER | KeyModifiers::HYPER | KeyModifiers::META) {
        return None;
    }
    let key = match event.code {
        KeyCode::Char(character) => character.to_string(),
        KeyCode::Enter => "enter".into(),
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "page_up".into(),
        KeyCode::PageDown => "page_down".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::BackTab => "backtab".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Insert => "insert".into(),
        KeyCode::F(number) => format!("f{number}"),
        KeyCode::Esc => "escape".into(),
        KeyCode::Null => "null".into(),
        _ => return None,
    };
    Some(KeyPress {
        key,
        ctrl: modifiers.contains(KeyModifiers::CONTROL),
        alt: modifiers.contains(KeyModifiers::ALT),
        shift: modifiers.contains(KeyModifiers::SHIFT),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Terminals for a unit test: tmux at `socket` in this process, never the
    /// terminals the owner runs.
    pub(crate) fn terminals(socket: PathBuf) -> Terminals {
        Terminals::new(
            socket.clone(),
            vendetta_terminal::client::Settings {
                default_kind: Box::new(|| vendetta_terminal::TMUX.to_owned()),
                raise: Box::new(|_| {}),
                discover: false,
                expected: Box::new(|_| false),
                local: vec![std::sync::Arc::new(vendetta_tmux::Tmux { socket })],
            },
        )
    }

    pub(crate) fn panes() -> Vec<Pane> {
        (0..3)
            .map(|i| Pane {
                server: "test,1".into(),
                session: "$1".into(),
                session_name: "project".into(),
                managed_project: None,
                attached: true,
                activity: 1,
                window: format!("@{}", i / 2),
                window_index: i / 2,
                window_name: format!("tab {}", i / 2),
                window_active: i == 0,
                id: format!("%{i}"),
                index: i % 2,
                active: i % 2 == 0,
                pid: 100 + i,
                command: "fish".into(),
                title: "Terminal title".into(),
                title_fixed: false,
                cwd: "/tmp/project".into(),
                dead: false,
                program: None,
                agents: vec![],
            })
            .collect()
    }

    #[test]
    fn a_terminals_keys_name_what_the_hosts_type() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let press = |code, modifiers| key_press(KeyEvent::new(code, modifiers)).unwrap();
        assert_eq!(
            press(KeyCode::Char('a'), KeyModifiers::CONTROL),
            KeyPress::ctrl('a')
        );
        assert_eq!(press(KeyCode::Char('界'), KeyModifiers::NONE).key, "界");
        let left = press(KeyCode::Left, KeyModifiers::ALT | KeyModifiers::CONTROL);
        assert_eq!(
            (left.key.as_str(), left.ctrl, left.alt, left.shift),
            ("left", true, true, false)
        );
        assert_eq!(press(KeyCode::F(12), KeyModifiers::NONE).key, "f12");
        assert!(press(KeyCode::BackTab, KeyModifiers::SHIFT).shift);
        assert!(key_press(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::SUPER)).is_none());
        assert!(key_press(KeyEvent::new(KeyCode::CapsLock, KeyModifiers::NONE)).is_none());
    }
}
