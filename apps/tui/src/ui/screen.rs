//! The screens and dialogs that open over the tree, through one trait: the
//! loop polls them, gives the open one its keys and pastes, and draws it.

use super::*;
use crate::keys::Keys;
use crossterm::event::KeyEvent;

/// What the chooser holds that screens read.
pub(crate) struct ScreenContext<'a> {
    pub(crate) keys: &'a Keys,
    pub(crate) hub: &'a crate::tasks_ui::Hub,
    pub(crate) schedules: &'a [vendetta_schedule::Record],
    pub(crate) runs: &'a [vendetta_schedule::Run],
    pub(crate) scheduler_running: bool,
}

/// What a key did to the screen that took it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Keyed {
    Stay,
    /// The screen closes and the tree takes the keys again.
    Close,
    /// The chooser exits.
    Quit,
}

pub(crate) trait Screen {
    /// Takes in what background work finished.
    fn poll(&mut self) {}
    /// A dispatched change is still out: the screen must stay open until it returns.
    fn busy(&self) -> bool;
    fn key(&mut self, key: KeyEvent, context: &ScreenContext, hosts: &Hosts) -> Keyed;
    fn paste(&mut self, text: &str);
    fn draw(&self, frame: &mut Frame, context: &ScreenContext);
}

impl App {
    /// The dialog floating over the tree, if one is open.
    pub(super) fn dialog(&self) -> Option<&dyn Screen> {
        (self
            .session_dialog
            .as_ref()
            .map(|dialog| dialog as &dyn Screen))
        .or_else(|| {
            self.launch_dialog
                .as_ref()
                .map(|dialog| dialog as &dyn Screen)
        })
        .or_else(|| {
            self.team_dialog
                .as_ref()
                .map(|dialog| dialog as &dyn Screen)
        })
    }

    /// The screen drawn in place of the tree, if one is open.
    pub(super) fn full_screen(&self) -> Option<&dyn Screen> {
        (self
            .tasks_screen
            .as_ref()
            .map(|screen| screen as &dyn Screen))
        .or_else(|| {
            self.schedule_manager
                .as_ref()
                .map(|screen| screen as &dyn Screen)
        })
        .or_else(|| {
            self.people_screen
                .as_ref()
                .map(|screen| screen as &dyn Screen)
        })
    }

    /// Every open screen.
    pub(super) fn screens(&self) -> impl Iterator<Item = &dyn Screen> {
        [
            self.session_dialog
                .as_ref()
                .map(|dialog| dialog as &dyn Screen),
            self.launch_dialog
                .as_ref()
                .map(|dialog| dialog as &dyn Screen),
            self.team_dialog
                .as_ref()
                .map(|dialog| dialog as &dyn Screen),
            self.tasks_screen
                .as_ref()
                .map(|screen| screen as &dyn Screen),
            self.schedule_manager
                .as_ref()
                .map(|screen| screen as &dyn Screen),
            self.people_screen
                .as_ref()
                .map(|screen| screen as &dyn Screen),
        ]
        .into_iter()
        .flatten()
    }

    /// Polls the full screens; a dialog's outcome is the loop's to act on.
    pub(super) fn poll_screens(&mut self) {
        let screens = [
            self.schedule_manager
                .as_mut()
                .map(|screen| screen as &mut dyn Screen),
            self.tasks_screen
                .as_mut()
                .map(|screen| screen as &mut dyn Screen),
            self.people_screen
                .as_mut()
                .map(|screen| screen as &mut dyn Screen),
        ];
        for screen in screens.into_iter().flatten() {
            screen.poll();
        }
    }

    pub(super) fn context(&self) -> ScreenContext<'_> {
        ScreenContext {
            keys: &self.config.keys,
            hub: &self.hub,
            schedules: &self.schedules,
            runs: &self.schedule_runs,
            scheduler_running: self.scheduler_running,
        }
    }

    /// The screen that takes the keys, a dialog before a full screen, with
    /// what it reads.
    pub(super) fn keyed_screen(&mut self) -> Option<(&mut dyn Screen, ScreenContext<'_>)> {
        let App {
            session_dialog,
            launch_dialog,
            team_dialog,
            tasks_screen,
            schedule_manager,
            people_screen,
            config,
            hub,
            schedules,
            schedule_runs,
            scheduler_running,
            ..
        } = self;
        let screen: &mut dyn Screen = if let Some(dialog) = session_dialog {
            dialog
        } else if let Some(dialog) = launch_dialog {
            dialog
        } else if let Some(dialog) = team_dialog {
            dialog
        } else if let Some(screen) = tasks_screen {
            screen
        } else if let Some(screen) = schedule_manager {
            screen
        } else if let Some(screen) = people_screen {
            screen
        } else {
            return None;
        };
        Some((
            screen,
            ScreenContext {
                keys: &config.keys,
                hub,
                schedules,
                runs: schedule_runs,
                scheduler_running: *scheduler_running,
            },
        ))
    }

    /// Closes the screen [`Self::keyed_screen`] gives.
    pub(super) fn close_keyed_screen(&mut self) {
        if self.session_dialog.take().is_none()
            && self.launch_dialog.take().is_none()
            && self.team_dialog.take().is_none()
            && self.tasks_screen.take().is_none()
            && self.schedule_manager.take().is_none()
        {
            self.people_screen = None;
        }
    }
}
