//! Launch dialog rendering and `Screen` implementation.

use super::*;
use vendetta_kit::start::start_view;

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
        let here = self.here_instead();
        let elsewhere = self.elsewhere().map(|(_, choice)| {
            let at = if choice.kind == Some(PlaceKind::Sandbox) {
                "in the sandbox".to_owned()
            } else if launch::is_new_run(&choice) {
                "in the run".to_owned()
            } else if choice.place == AUTO {
                return match choice.reason {
                    Some(_) => "on this computer".to_owned(),
                    None => "on the next of your computers".to_owned(),
                };
            } else if choice.place == HOST {
                "here".to_owned()
            } else {
                format!("on {}", choice.place)
            };
            if !launch::starts(&choice, self.chat()) {
                return format!("none {at}");
            }
            if self.chat() {
                return format!("a new folder {at}");
            }
            let checkout = choice.checkout.as_deref().unwrap_or("a new clone");
            match self.subdir() {
                Some(subdir) => format!("{}/{subdir} {at}", checkout.trim_end_matches('/')),
                None => format!("{checkout} {at}"),
            }
        });
        let started = self.started();
        // Until the options are read.
        let read = |value: Option<String>| value.unwrap_or_else(|| "…".to_owned());
        let effort = read(started.pick.effort.or(started.default.effort.clone()));
        let team = &started.team_default;
        let team_effort = started.team.effort;
        let team_effort = read(team_effort.or_else(|| team.effort.as_deref().map(team_default)));
        let provider = crate::harnesses::name(&self.provider);
        let form = self.form();
        let view = form.place.as_ref();
        let place = view.map_or_else(String::new, |view| {
            let words = place_words(view, self.by_folder() || form.run.is_some());
            if self.launch_project().default_place == view.place {
                format!("{words} · default")
            } else {
                words
            }
        });
        let place_off = view.is_some_and(|view| !view.starts);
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
        let on = |input| focused.is_some_and(|index| inputs[index] == input);
        let team_model = or_type(
            read(team.model.as_ref().map(|_| team_default(&team.model_label))),
            on(Input::TeamModel),
        );
        let unpicked = match self.profile_model() {
            Some(model) => {
                crate::launch_options::model_name(&self.provider, &model).unwrap_or(model)
            }
            None => {
                let default = &started.default;
                read(default.model.as_ref().map(|_| default.model_label.clone()))
            }
        };
        let unpicked = or_type(unpicked, on(Input::Model));
        // A suggested model shows by its name; a typed one as typed.
        let model_name = crate::launch_options::model_name(&self.provider, &self.model);
        let team_model_name = crate::launch_options::model_name(&self.provider, &self.team_model);
        let request = if self.manager {
            "Request"
        } else {
            "First message"
        };
        let fields: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(index, input)| match input {
                Input::Type if self.group => {
                    dialog::Field::choice("Type", "Group · several agents in one chat")
                }
                Input::Type if self.window && self.offers_group => {
                    dialog::Field::choice("Type", "Agent")
                }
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
                Input::Place => dialog::Field::choice("Place", &place).muted(place_off),
                Input::RunName => {
                    let hint = form.run.as_ref().map_or("", |run| &run.placeholder);
                    dialog::Field::text("Run", &self.run_name).hint(hint)
                }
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
                Input::Model if self.model.is_empty() => dialog::Field::choice("Model", &unpicked),
                Input::Model if model_name.is_some() => {
                    dialog::Field::choice("Model", model_name.as_deref().unwrap_or_default())
                }
                Input::Model => dialog::Field::text("Model", &self.model),
                Input::Effort => dialog::Field::choice("Effort", &effort),
                Input::Headless => dialog::Field::choice(
                    "Terminal",
                    if form.headless.as_ref().is_some_and(|c| c.headless) {
                        "Headless"
                    } else {
                        "Regular"
                    },
                ),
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
        let status = if let Some(start) = self.making() {
            let view = start_view(&start, vendetta_protocol::now_ms_i64());
            let far = view.detail.map(|far| format!(" {far}")).unwrap_or_default();
            Some((
                format!(
                    "{}{far}\nEsc closes this; keep the chooser open until the agent starts.",
                    view.title
                ),
                dialog::Tone::Info,
            ))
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
        } else if let Some(problem) = form.run.as_ref().and_then(|run| run.problem.clone()) {
            Some((problem, dialog::Tone::Bad))
        } else if place_off || self.project_gone() {
            // Said at once: nothing starts there, or it went away with the form open.
            form.refused
                .clone()
                .map(|refused| (refused, dialog::Tone::Bad))
        } else {
            self.run_note().map(|note| (note, dialog::Tone::Info))
        };
        let width = dialog::width_for(frame.area().width, 76);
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
            (false, false, _) if self.group => "New group".to_owned(),
            (false, false, _) => "New agent".to_owned(),
        };
        let headless_at = inputs.iter().position(|input| *input == Input::Headless);
        let headless_note = headless_at
            .and(form.headless.as_ref())
            .map(|choice| choice.note.as_str());
        let field_height = fields.len() as u16 + u16::from(headless_note.is_some());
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
        let mut field_lines = dialog::fields(&fields, focused, editing, areas[0].width);
        if let (Some(at), Some(note)) = (headless_at, headless_note) {
            let line = Line::styled(format!("  {note}"), Style::default().fg(dialog::MUTED));
            field_lines.insert((at + 1).min(field_lines.len()), line);
        }
        frame.render_widget(Paragraph::new(field_lines), areas[0]);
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
        } else if self.again().is_some() {
            dialog::action_hints(
                keys,
                &[(Action::Confirm, "retry"), (Action::Cancel, "close")],
            )
        } else if self.dispatched {
            dialog::action_hints(keys, &[(Action::Cancel, "close; inspect before retrying")])
        } else if self.confirming() {
            dialog::action_hints(
                keys,
                &[(Action::Confirm, "launch"), (Action::Cancel, "cancel")],
            )
        } else if self.group {
            let choices = keys.pair(Action::Collapse, Action::Expand);
            dialog::hints(&[
                (keys.label(Action::Confirm), "pick its agents"),
                (keys.label(Action::Cancel), "cancel"),
                (choices, "change choice"),
            ])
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
