//! Whether the owner is at the chooser, by the web client's rule (`isViewing`):
//! its terminal has the focus and it was used lately. A terminal that never
//! reports its focus (tmux without `focus-events`) is judged by use alone.
use super::ChatView;
use crossterm::event::{Event, KeyEventKind, MouseEventKind};
use std::time::{Duration, Instant};

/// How long after a key the owner is still taken to be there, as the web client.
const IN_USE: Duration = Duration::from_secs(120);

#[derive(Debug, Default)]
pub(crate) struct Presence {
    /// As the terminal last reported it; none where it never has.
    focused: Option<bool>,
    used: Option<Instant>,
}

impl Presence {
    /// Takes what an event says of the owner. Starting the chooser says
    /// nothing: a script may have.
    pub(crate) fn note(&mut self, event: &Event, now: Instant) {
        match event {
            Event::FocusLost => self.focused = Some(false),
            Event::FocusGained => {
                self.focused = Some(true);
                self.used = Some(now);
            }
            // Only a focused terminal is typed in, whatever it reported.
            Event::Key(key) if key.kind != KeyEventKind::Release => self.typed(now),
            Event::Paste(_) => self.typed(now),
            // The wheel turns in a window without the focus, too.
            Event::Mouse(mouse) if mouse.kind != MouseEventKind::Moved => self.used = Some(now),
            _ => {}
        }
    }

    fn typed(&mut self, now: Instant) {
        self.focused = self.focused.map(|_| true);
        self.used = Some(now);
    }

    /// Whether its terminal has the focus, or never says.
    pub(crate) fn in_front(&self) -> bool {
        self.focused != Some(false)
    }

    pub(crate) fn here(&self, now: Instant) -> bool {
        self.in_front()
            && self
                .used
                .is_some_and(|used| now.saturating_duration_since(used) < IN_USE)
    }
}

impl ChatView {
    /// Whether the owner is at the chooser, as its loop last saw.
    pub(crate) fn set_here(&mut self, here: bool) {
        self.here = here;
    }

    /// Whether the chooser's terminal is in front, however long it is only watched.
    pub(crate) fn set_in_front(&mut self, in_front: bool) {
        self.in_front = in_front;
    }

    /// The next frame draws no transcript, until it does.
    pub(crate) fn off_screen(&mut self) {
        self.transcript_area = ratatui::prelude::Rect::default();
        self.model.log.seen = false;
    }

    /// Asks for or stops `live_text` once a whole frame has drawn or focus changed.
    pub(crate) fn sync_live_text(&mut self) {
        let on_screen = self.in_front && !self.model.log.shown && !self.transcript_area.is_empty();
        self.model.sync_live_text(on_screen);
        self.flush();
    }

    /// Whether the owner sees the open chat: drawn in the last frame, and
    /// they are there.
    pub(super) fn looking(&self) -> bool {
        self.here
            && !self.model.log.shown
            && self.model.open.is_some()
            && !self.transcript_area.is_empty()
    }

    /// Marks the open chat read once the owner sees it: as it opens, and at
    /// its end as something `arrived` or as they come back to it. True when
    /// that changed what is unread.
    pub(crate) fn look(&mut self, arrived: bool) -> bool {
        let looking = self.looking();
        let looked = std::mem::replace(&mut self.looked, looking);
        if !looking {
            return false;
        }
        let opened = std::mem::take(&mut self.model.opened);
        if !opened && !((arrived || !looked) && self.at_bottom()) {
            return false;
        }
        let topic = self.model.open.clone().expect("looked at");
        let unread = self.model.unread(&topic) > 0;
        self.mark_read();
        unread
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};

    #[test]
    fn the_owner_is_there_while_focused_and_used_lately() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let key = Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        let mouse = |kind| {
            Event::Mouse(MouseEvent {
                kind,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            })
        };
        let mut presence = Presence::default();
        assert!(!presence.here(at(0)), "started, by whomever");
        // A terminal that reports no focus: recent keys alone.
        presence.note(&key, at(0));
        assert!(presence.here(at(119)));
        assert!(!presence.here(at(120)));
        presence.note(&mouse(MouseEventKind::Moved), at(121));
        assert!(!presence.here(at(121)), "the pointer passed over it");
        // One that does: out of focus at once, back with the focus.
        presence.note(&key, at(200));
        presence.note(&Event::FocusLost, at(201));
        assert!(!presence.here(at(201)));
        presence.note(&mouse(MouseEventKind::ScrollDown), at(202));
        assert!(!presence.here(at(202)), "a wheel needs no focus");
        presence.note(&Event::FocusGained, at(300));
        assert!(presence.here(at(300)));
        assert!(!presence.here(at(420)), "left focused and idle");
        // A key says it has the focus, whatever was reported.
        presence.note(&Event::FocusLost, at(500));
        presence.note(&key, at(501));
        assert!(presence.here(at(501)));
    }
}
