//! The chooser's project editor: a project record's name, colour, and
//! default place, saved through `project_set`.

use crate::terminal::Terminals;
use crate::{
    dialog,
    keys::{Action, Keys},
};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{prelude::*, widgets::Paragraph};
use std::sync::mpsc;
use vendetta_kit::launch::{self, PlaceView, RunWords};
use vendetta_protocol::rpc::projects::ListedProject;

/// The colours a project can have.
const COLORS: u32 = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Name,
    Color,
    Place,
}

const INPUTS: [Input; 3] = [Input::Name, Input::Color, Input::Place];

pub struct Dialog {
    project: ListedProject,
    /// The places that can be its default, as the kit lists them.
    places: Vec<PlaceView>,
    name: String,
    color: u32,
    place: String,
    /// The place it was opened with.
    set: String,
    field: usize,
    receiver: Option<mpsc::Receiver<Result<serde_json::Value, String>>>,
    error: String,
}

impl Dialog {
    pub fn new(
        project: ListedProject,
        runs: Vec<RunWords>,
        sandboxes: &[crate::sandboxes_ui::Project],
    ) -> Self {
        let listed = crate::launch_ui::launch_project(&project, runs);
        let place = listed.default_place.clone();
        let mut places = crate::launch_ui::on_hosts(listed, sandboxes).views();
        places.retain(|place| place.can_be_default);
        Self {
            places,
            name: project.record.name.clone(),
            color: project.record.color % COLORS,
            set: place.clone(),
            place,
            project,
            field: 0,
            receiver: None,
            error: String::new(),
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.receiver.is_some()
    }

    /// The `project_set` arguments: the id and each field changed.
    fn arguments(&self) -> anyhow::Result<Option<serde_json::Value>> {
        let name = self.name.trim();
        anyhow::ensure!(!name.is_empty(), "Give the project a name");
        let record = &self.project.record;
        let mut value = serde_json::json!({"id": record.id});
        if name != record.name {
            value["name"] = name.into();
        }
        if self.color != record.color % COLORS {
            value["color"] = self.color.into();
        }
        if self.place != self.set {
            value["default_place"] = self.place.clone().into();
        }
        Ok((value.as_object().is_some_and(|fields| fields.len() > 1)).then_some(value))
    }

    /// Whether it saved; an error keeps it open to say so.
    pub fn outcome(&mut self) -> Option<bool> {
        let result = match self.receiver.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("The worker did not answer".into()),
        };
        self.receiver = None;
        match result {
            Ok(_) => Some(true),
            Err(error) => {
                self.error = format!("Not saved: {error}");
                Some(false)
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        if self.receiver.is_none() && INPUTS[self.field] == Input::Name {
            self.name.push_str(&dialog::pasted_line(text));
            self.error.clear();
        }
    }

    fn cycle_place(&mut self, backwards: bool) {
        let places = &self.places;
        if places.is_empty() {
            return;
        }
        let index = places
            .iter()
            .position(|view| view.place == self.place)
            .unwrap_or(0);
        let next = if backwards {
            crate::select::previous(index, places.len())
        } else {
            crate::select::next(index, places.len())
        };
        self.place = places[next].place.clone();
    }

    /// Returns true when the dialog closes.
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, terminals: &Terminals) -> bool {
        if self.receiver.is_some() {
            return false;
        }
        let action = keys.action(key);
        if matches!(action, Some(Action::Cancel | Action::Abort)) {
            return true;
        }
        let input = INPUTS[self.field];
        if input == Input::Name
            && let KeyCode::Char(c) = key.code
            && crate::keys::plain(&key)
        {
            self.paste(&c.to_string());
            return false;
        }
        match action {
            Some(Action::NextProject) => self.field = (self.field + 1) % INPUTS.len(),
            Some(Action::PreviousProject) => {
                self.field = (self.field + INPUTS.len() - 1) % INPUTS.len();
            }
            Some(Action::Backspace) if input == Input::Name => {
                self.name.pop();
            }
            Some(Action::ClearInput) if input == Input::Name => self.name.clear(),
            Some(Action::Expand | Action::Down | Action::Collapse | Action::Up) => {
                let backwards = matches!(action, Some(Action::Collapse | Action::Up));
                match input {
                    Input::Color => {
                        self.color = (self.color + if backwards { COLORS - 1 } else { 1 }) % COLORS;
                    }
                    Input::Place => self.cycle_place(backwards),
                    Input::Name => {}
                }
            }
            Some(Action::Confirm) => match self.arguments() {
                Ok(None) => return true,
                Ok(Some(arguments)) => {
                    let terminals = terminals.clone();
                    self.error.clear();
                    self.receiver = Some(crate::background(move || {
                        crate::server::shared(terminals.socket())
                            .and_then(|server| server.call("project_set", arguments))
                            .map_err(|error| error.to_string())
                    }));
                }
                Err(error) => self.error = error.to_string(),
            },
            _ => {}
        }
        false
    }

    pub fn draw(&self, frame: &mut Frame, keys: &Keys) {
        let color = vendetta_kit::colors::project_color_name(self.color);
        let place = self
            .places
            .iter()
            .find(|view| view.place == self.place)
            .map_or_else(
                || launch::place_title(&self.place),
                |view| match view.detail.as_str() {
                    "" => view.name.clone(),
                    detail => format!("{} · {detail}", view.name),
                },
            );
        let fields = [
            dialog::Field::text("Name", &self.name),
            dialog::Field::choice("Colour", color),
            dialog::Field::choice("Default place", &place),
        ];
        let status = if self.receiver.is_some() {
            Some(dialog::status("Saving…", dialog::Tone::Info))
        } else if !self.error.is_empty() {
            Some(dialog::status(&self.error, dialog::Tone::Bad))
        } else {
            None
        };
        let width = dialog::width_for(frame.area().width, 76);
        let status_height = status.as_ref().map_or(0, |status| {
            status.line_count(width.saturating_sub(4)) as u16
        });
        let inner = dialog::modal(
            frame,
            &format!("Project {}", self.project.record.name),
            width,
            // Its borders, the fields, a blank line, the status, and the hints.
            fields.len() as u16 + 4 + status_height,
        );
        let areas = Layout::vertical([
            Constraint::Length(fields.len() as u16),
            Constraint::Length(1),
            Constraint::Length(status_height),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(inner);
        let editing = self.receiver.is_none();
        frame.render_widget(
            Paragraph::new(dialog::fields(
                &fields,
                editing.then_some(self.field),
                editing,
                areas[0].width,
            )),
            areas[0],
        );
        // The colour's own swatch at the end of its row.
        {
            let swatch = Rect::new(
                areas[0].x + areas[0].width.saturating_sub(3),
                areas[0].y + 1,
                2,
                1,
            );
            frame.render_widget(
                Paragraph::new("■").style(
                    Style::default().fg(crate::plugin_page::project_color(self.color as u8)),
                ),
                swatch,
            );
        }
        if let Some(status) = status {
            frame.render_widget(status, areas[2]);
        }
        let hints = if self.receiver.is_some() {
            dialog::hints(&[(String::from("…"), "saving")])
        } else {
            dialog::hints(&[
                (keys.label(Action::Confirm), "save"),
                (keys.label(Action::Cancel), "cancel"),
                (keys.label(Action::NextProject), "next field"),
                (keys.pair(Action::Collapse, Action::Expand), "change choice"),
            ])
        };
        frame.render_widget(Paragraph::new(hints), areas[4]);
    }
}

impl crate::ui::Screen for Dialog {
    fn busy(&self) -> bool {
        Dialog::busy(self)
    }

    fn key(
        &mut self,
        key: KeyEvent,
        context: &crate::ui::ScreenContext,
        terminals: &Terminals,
    ) -> crate::ui::Keyed {
        if !Dialog::key(self, key, context.keys, terminals) {
            crate::ui::Keyed::Stay
        } else if context.keys.action(key) == Some(Action::Abort) {
            crate::ui::Keyed::Quit
        } else {
            crate::ui::Keyed::Close
        }
    }

    fn paste(&mut self, text: &str) {
        Dialog::paste(self, text);
    }

    fn draw(&self, frame: &mut Frame, context: &crate::ui::ScreenContext) {
        Dialog::draw(self, frame, context.keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn project() -> ListedProject {
        serde_json::from_value(serde_json::json!({
            "id": "git:https://git.example.dev/u/repo", "name": "repo", "color": 4,
            "places": [{"place": "host", "os": "linux"},
                       {"place": "lab", "os": "linux", "tags": ["gpu"], "clonable": true}]
        }))
        .unwrap()
    }

    fn press(dialog: &mut Dialog, code: KeyCode) -> bool {
        dialog.key(
            KeyEvent::new(code, KeyModifiers::empty()),
            &Keys::default(),
            &crate::terminal::tests::terminals("/unused".into()),
        )
    }

    #[test]
    fn the_editor_sets_only_what_changed() {
        let mut dialog = Dialog::new(project(), Vec::new(), &[]);
        assert_eq!(dialog.arguments().unwrap(), None);
        // Nothing changed: Enter closes without a call.
        assert!(press(
            &mut Dialog::new(project(), Vec::new(), &[]),
            KeyCode::Enter
        ));
        press(&mut dialog, KeyCode::Backspace);
        dialog.paste("x");
        press(&mut dialog, KeyCode::Tab);
        press(&mut dialog, KeyCode::Right);
        press(&mut dialog, KeyCode::Tab);
        press(&mut dialog, KeyCode::Right);
        assert_eq!(
            dialog.arguments().unwrap(),
            Some(
                serde_json::json!({"id": "git:https://git.example.dev/u/repo",
                "name": "repx", "color": 5, "default_place": "lab"})
            )
        );
        dialog.name.clear();
        assert!(dialog.arguments().is_err());
        // Colours wrap round the twelve.
        dialog.color = 0;
        dialog.field = 1;
        press(&mut dialog, KeyCode::Left);
        assert_eq!(dialog.color, 11);
    }

    /// A new run is asked for each time: never a default.
    #[test]
    fn auto_is_the_default_until_a_place_is_set_and_ends_that_again() {
        let mut project = project();
        project.auto = true;
        let chosen = |project: &ListedProject, code| {
            let mut dialog = Dialog::new(project.clone(), Vec::new(), &[]);
            assert_eq!(dialog.arguments().unwrap(), None);
            press(&mut dialog, KeyCode::Tab);
            press(&mut dialog, KeyCode::Tab);
            press(&mut dialog, code);
            dialog.arguments().unwrap().unwrap()["default_place"].clone()
        };
        // This computer, the record's own default all along, is set by picking it.
        assert_eq!(chosen(&project, KeyCode::Right), "host");
        project.record.pinned = true;
        assert_eq!(chosen(&project, KeyCode::Left), "auto");
    }

    #[test]
    fn a_new_run_is_no_default_place() {
        let mut listed = project();
        listed.places.insert(
            1,
            serde_json::from_value(
                serde_json::json!({"place": "github", "kind": "run", "clonable": true}),
            )
            .unwrap(),
        );
        let mut dialog = Dialog::new(listed, Vec::new(), &[]);
        dialog.field = 2;
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen.push(dialog.place.clone());
            press(&mut dialog, KeyCode::Right);
        }
        assert_eq!(seen, ["host", "lab", "host"]);
        let text =
            crate::test_support::screen(80, 24, |frame| dialog.draw(frame, &Keys::default()));
        assert!(text.contains("lab · Linux · gpu"), "{text}");
    }

    /// A sandbox reads as New agent's Place has it: with the host it is on.
    #[test]
    fn a_sandbox_names_the_host_it_is_on() {
        let mut listed = project();
        listed.record.default_place = "repo".into();
        listed.places.push(
            serde_json::from_value(
                serde_json::json!({"place": "repo", "kind": "sandbox", "os": "linux",
                    "checkout": "/src/repo"}),
            )
            .unwrap(),
        );
        let sandbox = crate::sandboxes_ui::Project {
            name: "repo".into(),
            on_host: Some("pi".into()),
            ..Default::default()
        };
        let dialog = Dialog::new(listed, Vec::new(), &[sandbox]);
        let text =
            crate::test_support::screen(80, 24, |frame| dialog.draw(frame, &Keys::default()));
        assert!(text.contains("Sandbox on pi"), "{text}");
    }

    #[test]
    fn the_editor_shows_every_field_and_its_hints() {
        let dialog = Dialog::new(project(), Vec::new(), &[]);
        let text =
            crate::test_support::screen(120, 40, |frame| dialog.draw(frame, &Keys::default()));
        for shown in ["Name", "Colour", "Default place", "choice"] {
            assert!(text.contains(shown), "{shown}: {text}");
        }
    }
}
