//! Launch dialog rendering and `Screen` implementation.

use super::*;

impl Dialog {
    pub fn draw(&self, frame: &mut Frame, keys: &Keys) {
        let profile = self
            .profile
            .checked_sub(1)
            .and_then(|index| self.profiles().nth(index))
            .map_or("Existing environment", |profile| profile.name.as_str());
        let terminal_project = format!(
            "{} · new terminal window",
            vendetta_protocol_rt::project(&self.cwd)
        );
        let shared_project = self.shared.as_ref().map_or_else(String::new, |shared| {
            format!("{} · {}'s sandbox", shared.project, shared.by)
        });
        let place = self.place().map(|(record, choice)| {
            let on = self.computer(&choice);
            let mut words = place_words(&choice, on.as_deref(), self.by_folder());
            if choice.place == record.record.default_place {
                words.push("default".into());
            }
            (choice, words)
        });
        // Filled in once the labels beside it say its room.
        let place_text;
        let refused = self
            .place()
            .is_some_and(|(_, choice)| !launch::starts(&choice, false));
        let here = self.here_instead();
        let elsewhere = self.elsewhere().map(|(_, choice)| {
            let at = if choice.kind == Some(PlaceKind::Sandbox) {
                "in the sandbox".to_owned()
            } else {
                format!("on {}", choice.place)
            };
            if !launch::starts(&choice, false) {
                // One not made has no folder to speak of.
                let made = choice.checkout.is_some() || choice.kind != Some(PlaceKind::Sandbox);
                return if made {
                    format!("none {at}")
                } else {
                    String::new()
                };
            }
            let checkout = choice.checkout.as_deref().unwrap_or("a new clone");
            match self.subdir() {
                Some(subdir) => format!("{}/{subdir} {at}", checkout.trim_end_matches('/')),
                None => format!("{checkout} {at}"),
            }
        });
        let effort =
            effort_name(&self.provider, self.effort).unwrap_or_else(|| "Default".to_owned());
        let fallback = crate::launch_options::team(&self.provider, self.project.trim());
        let team_effort = effort_name(&self.provider, self.team_effort)
            .unwrap_or_else(|| team_default(fallback.effort.as_deref()));
        let provider = crate::harnesses::name(&self.provider);
        let form = self.form();
        let harness_denied = form
            .harnesses
            .iter()
            .find(|harness| harness.id == self.provider)
            .and_then(|harness| harness.reason.clone());
        let provider_value = harness_denied.as_deref().map_or_else(
            || provider.clone(),
            |reason| cannot_start(&provider, reason),
        );
        let login = form.logins.iter().find(|login| login.selected);
        let login_value = login.map_or_else(String::new, |login| match &login.reason {
            Some(reason) => cannot_use(&login.label, reason),
            None => login.label.clone(),
        });
        // With nothing allowed here, the row says so rather than naming one.
        let none_allowed =
            !form.logins.is_empty() && form.logins.iter().all(|login| !login.allowed);
        let login_value = if none_allowed {
            "None allowed here".to_owned()
        } else {
            login_value
        };
        let editing = !self.confirming() && !self.dispatched;
        let inputs = self.inputs();
        let focused = editing.then(|| self.field.min(inputs.len() - 1));
        let team_model = default_model(
            fallback.model.as_deref(),
            focused.is_some_and(|index| inputs[index] == Input::TeamModel),
        );
        // A suggested model shows by its name; a typed one as typed.
        let model_name = crate::launch_options::model_name(&self.provider, &self.model);
        let team_model_name = crate::launch_options::model_name(&self.provider, &self.team_model);
        let request = if self.manager {
            "Request"
        } else {
            "First message"
        };
        let mut fields: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(index, input)| match input {
                Input::Type if self.window => {
                    dialog::Field::fixed("Type", "Agent · managers start in an Agents tab")
                }
                Input::Type => {
                    dialog::Field::choice("Type", if self.manager { "Manager" } else { "Agent" })
                }
                Input::Provider => dialog::Field::choice("Provider", &provider_value)
                    .muted(harness_denied.is_some()),
                Input::Login if form.logins.len() == 1 && !none_allowed => {
                    dialog::Field::fixed("Login", &login_value)
                }
                Input::Login => dialog::Field::choice("Login", &login_value)
                    .muted(none_allowed || login.is_some_and(|login| !login.allowed)),
                Input::Project if self.window => dialog::Field::fixed("Project", &terminal_project),
                Input::Project if self.shared.is_some() => {
                    dialog::Field::fixed("Project", &shared_project)
                }
                Input::Project if self.chat() && focused != Some(index) => {
                    dialog::Field::fixed("Project", "Chats · or type a project")
                }
                Input::Project => dialog::Field::text("Project", &self.project),
                Input::Place => dialog::Field::choice("Place", "").muted(refused),
                Input::Folder if elsewhere.is_some() => {
                    dialog::Field::fixed("Folder", elsewhere.as_deref().unwrap_or_default())
                }
                Input::Folder if self.chat() && focused != Some(index) => {
                    dialog::Field::fixed("Folder", "a new folder in Chats")
                }
                Input::Folder => match &here {
                    Some(here) => dialog::Field::text("Folder", here).path(),
                    None => dialog::Field::text("Folder", &self.cwd).path(),
                },
                Input::Profile => dialog::Field::choice("Profile", profile),
                Input::Model if self.model.is_empty() && focused != Some(index) => {
                    dialog::Field::choice("Model", "Default")
                }
                Input::Model if self.model.is_empty() => {
                    dialog::Field::choice("Model", "Default · or type one")
                }
                Input::Model if model_name.is_some() => {
                    dialog::Field::choice("Model", model_name.as_deref().unwrap_or_default())
                }
                Input::Model => dialog::Field::text("Model", &self.model),
                Input::Effort => dialog::Field::choice("Effort", &effort),
                Input::TeamModel if self.team_model.is_empty() => {
                    dialog::Field::choice("Team model", &team_model)
                }
                Input::TeamModel if team_model_name.is_some() => dialog::Field::choice(
                    "Team model",
                    team_model_name.as_deref().unwrap_or_default(),
                ),
                Input::TeamModel => dialog::Field::text("Team model", &self.team_model),
                Input::TeamEffort => dialog::Field::choice("Team effort", &team_effort),
                Input::Request if self.task.is_empty() && focused != Some(index) => {
                    dialog::Field::fixed(request, "optional: what it should do first")
                }
                Input::Request => dialog::Field::text(request, &self.task),
            })
            .collect();
        let width = dialog::width_for(frame.area().width, 76);
        if let Some((choice, words)) = place
            && let Some(index) = inputs.iter().position(|input| *input == Input::Place)
        {
            let room = dialog::choice_width(&fields, width.saturating_sub(4));
            place_text = place_line(&choice, words, room);
            fields[index].value = dialog::Value::Choice(&place_text);
        }
        let mut members = Vec::new();
        if !self.members.is_empty() {
            members.push(dialog::heading("Manages"));
            for member in self.members.iter().take(LISTED_MEMBERS) {
                members.push(Line::styled(
                    format!("  {}", member.name),
                    Style::default().fg(dialog::FG),
                ));
            }
            if self.members.len() > LISTED_MEMBERS {
                members.push(Line::styled(
                    format!("  and {} more", self.members.len() - LISTED_MEMBERS),
                    Style::default().fg(dialog::MUTED),
                ));
            }
        }
        let status = if self.cloning() {
            let status = match self.place().map(|(_, choice)| choice) {
                Some(choice) if choice.kind == Some(PlaceKind::Sandbox) => {
                    let on = self.computer(&choice).unwrap_or_else(|| "this host".into());
                    format!(
                        "Making its sandbox on {on} first; it starts once that runs. Esc closes this; the sandbox and the launch go on."
                    )
                }
                place => format!(
                    "Cloning it on {} first; it starts once the clone is done. Esc closes this; the clone and the launch go on.",
                    place.map_or_else(|| "its place".to_owned(), |choice| choice.place)
                ),
            };
            Some((status, dialog::Tone::Info))
        } else if self.receiver.is_some() {
            Some((
                if self.manager {
                    "Starting the manager; it gets its brief once it takes input, within 30 seconds…"
                        .to_owned()
                } else if self.prompts() && !self.task.trim().is_empty() {
                    "Launching; it gets your first message once it takes input, within 30 seconds…"
                        .to_owned()
                } else {
                    "Launching; waiting for its receipt…".to_owned()
                },
                dialog::Tone::Info,
            ))
        } else if !self.warning.is_empty() {
            Some((self.warning.clone(), dialog::Tone::Warn))
        } else if !self.error.is_empty() {
            Some((self.error.clone(), dialog::Tone::Bad))
        } else if self.confirming() {
            Some((
                self.review(&provider, &keys.label(Action::Confirm)),
                dialog::Tone::Warn,
            ))
        } else if form.lost.is_some() || self.project_gone() || refused {
            // Said at once: it went away with the form open, or can't start.
            form.refused
                .clone()
                .map(|refused| (refused, dialog::Tone::Bad))
        } else {
            None
        };
        let status = status.map(|(text, tone)| dialog::status(&text, tone));
        let status_height = status.as_ref().map_or(0, |status| {
            status.line_count(width.saturating_sub(4)) as u16
        });
        let members_height = if members.is_empty() {
            0
        } else {
            members.len() as u16 + 1
        };
        let title = match (self.confirming(), self.manager, self.members.len()) {
            (true, true, _) => "Launch this manager?".to_owned(),
            (true, false, _) => "Launch this agent?".to_owned(),
            (false, true, 0) => "New manager".to_owned(),
            (false, true, 1) => "New manager for 1 agent".to_owned(),
            (false, true, count) => format!("New manager for {count} agents"),
            (false, false, _) => "New agent".to_owned(),
        };
        let field_height = fields.len() as u16;
        let inner = dialog::modal(
            frame,
            &title,
            width,
            field_height
                + members_height
                + 4
                + if status_height > 0 {
                    status_height + 1
                } else {
                    0
                },
        );
        let areas = Layout::vertical([
            Constraint::Length(field_height),
            Constraint::Length(members_height),
            Constraint::Length(1),
            Constraint::Length(status_height),
            Constraint::Min(u16::from(status_height > 0)),
            Constraint::Length(1),
        ])
        .split(inner);
        frame.render_widget(
            Paragraph::new(dialog::fields(&fields, focused, editing, areas[0].width)),
            areas[0],
        );
        if members_height > 0 {
            let area = areas[1];
            frame.render_widget(
                Paragraph::new(members),
                Rect::new(area.x, area.y + 1, area.width, area.height - 1),
            );
        }
        if let Some(status) = status {
            frame.render_widget(status, areas[3]);
        }
        let hints = if self.receiver.is_some() {
            dialog::hints(&[(String::from("…"), "waiting; do not retry")])
        } else if !self.warning.is_empty() {
            dialog::action_hints(keys, &[(Action::Cancel, "close")])
        } else if self.dispatched {
            dialog::action_hints(keys, &[(Action::Cancel, "close; inspect before retrying")])
        } else if self.confirming() {
            dialog::action_hints(
                keys,
                &[(Action::Confirm, "launch"), (Action::Cancel, "cancel")],
            )
        } else {
            let choices = keys.pair(Action::Collapse, Action::Expand);
            dialog::hints(&[
                (keys.label(Action::Confirm), "review"),
                (keys.label(Action::Cancel), "cancel"),
                (keys.label(Action::NextProject), "next field"),
                (choices, "change choice"),
            ])
        };
        frame.render_widget(Paragraph::new(hints), areas[5]);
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
