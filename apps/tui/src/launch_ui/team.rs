//! Existing manager team model and effort dialog (`TeamDialog`).

use super::*;

/// The fields of a manager's "Team model & effort".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TeamInput {
    Provider,
    Model,
    Effort,
}

type Reply = Result<serde_json::Value, String>;

/// "Team model & effort": what the agents an existing manager creates run
/// on, one provider at a time, read from and saved to its team.
pub struct TeamDialog {
    /// The manager's conversation.
    pub(crate) manager: String,
    pub(super) name: String,
    /// Its project, whose workflows' team settings Default shows.
    pub(super) project: String,
    /// The provider's id; empty while the worker lists none to launch.
    pub(super) provider: String,
    /// The provider's team model; empty leaves it to the config.
    pub(super) model: String,
    /// Its team effort; empty leaves it to the config.
    pub(super) effort: String,
    pub(super) field: usize,
    /// Each provider's choice, as `team` or the last save gave them; `None`
    /// until the worker answers.
    pub(super) choices: Option<serde_json::Value>,
    pub(super) loading: Option<mpsc::Receiver<Reply>>,
    pub(super) saving: Option<mpsc::Receiver<Reply>>,
    pub(super) error: String,
}

/// Runs one worker call on the chooser's connection, off its thread.
fn call(
    terminals: &Terminals,
    method: &'static str,
    arguments: serde_json::Value,
) -> mpsc::Receiver<Reply> {
    let terminals = terminals.clone();
    crate::background(move || {
        crate::server::shared(terminals.socket())
            .and_then(|server| server.call(method, arguments))
            .map_err(|error| error.to_string())
    })
}

impl TeamDialog {
    /// The dialog for `manager`, named `name`, on the default provider; its
    /// fields fill once the worker reads its team.
    pub fn new(manager: String, name: String, project: String) -> Self {
        Self {
            manager,
            name,
            project,
            provider: crate::launch_options::default_provider(),
            model: String::new(),
            effort: String::new(),
            field: 0,
            choices: None,
            loading: None,
            saving: None,
            error: String::new(),
        }
    }

    /// Reads the manager's team from the worker.
    pub fn load(mut self, terminals: &Terminals) -> Self {
        self.loading = Some(call(
            terminals,
            "team",
            serde_json::json!({"manager": self.manager}),
        ));
        self
    }

    /// Whether a save is under way, which nothing cancels.
    pub(crate) fn busy(&self) -> bool {
        self.saving.is_some()
    }

    pub(super) fn provider(&self) -> &str {
        &self.provider
    }

    /// What runs where it chooses nothing, and the efforts beside its model.
    fn offer(&self) -> KitLaunchOffer {
        crate::launch_options::team_offer(self.provider(), &self.model, &self.project)
    }

    /// The effort chosen, where its model takes it.
    fn chosen_effort(&self, offer: &KitLaunchOffer) -> Option<&String> {
        Some(&self.effort).filter(|effort| offer.efforts.contains(effort))
    }

    pub(super) fn inputs(&self) -> Vec<TeamInput> {
        let offer = self.offer();
        let mut inputs = vec![TeamInput::Provider];
        if offer.default.model.is_some() || !self.model.is_empty() {
            inputs.push(TeamInput::Model);
        }
        if offer.default.effort.is_some() {
            inputs.push(TeamInput::Effort);
        }
        inputs
    }

    pub(super) fn input(&self) -> TeamInput {
        let inputs = self.inputs();
        inputs[self.field.min(inputs.len() - 1)]
    }

    /// Takes the team's choices and shows the provider's.
    pub(super) fn take_choices(&mut self, choices: serde_json::Value) {
        self.choices = Some(choices);
        self.prefill();
    }

    /// The fields from the selected provider's choice.
    pub(super) fn prefill(&mut self) {
        let choice = &self.choices.as_ref().unwrap_or(&serde_json::Value::Null)[&self.provider];
        let part = |name: &str| choice[name].as_str().unwrap_or_default().to_owned();
        let (model, effort) = (part("model"), part("effort"));
        self.model = model;
        self.effort = effort;
    }

    /// The `set_team_choice` call for the shown provider: its whole pair, a
    /// default part left out.
    pub(super) fn arguments(&self) -> anyhow::Result<serde_json::Value> {
        let provider = self.provider();
        let mut value = serde_json::json!({"manager": self.manager, "provider": provider});
        if let Some(model) = checked_model(&self.model)? {
            value["model"] = model.into();
        }
        if let Some(effort) = self.chosen_effort(&self.offer()) {
            value["effort"] = effort.as_str().into();
        }
        Ok(value)
    }

    /// What a provider's agents run on, as a saved choice says.
    pub(super) fn described(&self, provider: &str, choice: &serde_json::Value) -> String {
        let model = choice["model"].as_str().unwrap_or_default();
        let offer = crate::launch_options::team_offer(provider, model, &self.project);
        let part = |name: &str, default: Option<String>| {
            let chosen = choice[name].as_str().map(str::to_owned);
            chosen.or_else(|| Some(format!("default ({})", default?)))
        };
        let default = offer.default;
        let named = default.model.map(|_| default.model_label);
        let model = part("model", named).map(|model| format!("model {model}"));
        let effort = part("effort", default.effort).map(|effort| format!("effort {effort}"));
        let parts: Vec<String> = [model, effort].into_iter().flatten().collect();
        if parts.is_empty() {
            return "its own settings".to_owned();
        }
        parts.join(", ")
    }

    /// A finished save's notice for the footer, which closes the dialog;
    /// the team read in, or a refusal, keeps it open.
    pub fn outcome(&mut self) -> Option<String> {
        let received =
            |receiver: &Option<mpsc::Receiver<Reply>>| match receiver.as_ref()?.try_recv() {
                Ok(reply) => Some(reply),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("the chooser lost its call to the worker".into()))
                }
            };
        if let Some(reply) = received(&self.loading) {
            self.loading = None;
            match reply {
                Ok(team) => self.take_choices(team["choices"].clone()),
                Err(error) => self.error = format!("Could not read its team: {error}"),
            }
        }
        let reply = received(&self.saving)?;
        self.saving = None;
        match reply {
            Ok(reply) => {
                let provider = self.provider();
                Some(format!(
                    "{}'s new {} agents run on {}.",
                    self.name,
                    crate::harnesses::name(provider),
                    self.described(provider, &reply["choices"][provider])
                ))
            }
            Err(error) => {
                self.error = format!("Not saved: {error}");
                None
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        if self.saving.is_none() && self.choices.is_some() && self.input() == TeamInput::Model {
            self.model.push_str(dialog::pasted_line(text).trim());
            self.error.clear();
        }
    }

    /// Returns true when the dialog closes; never while a save is under way.
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, terminals: &Terminals) -> bool {
        if self.saving.is_some() {
            return false;
        }
        let action = keys.action(key);
        if matches!(action, Some(Action::Cancel | Action::Abort)) {
            return true;
        }
        // Nothing changes before the team is known.
        if self.choices.is_none() {
            return false;
        }
        let input = self.input();
        if input == TeamInput::Model
            && let KeyCode::Char(c) = key.code
            && crate::keys::plain(&key)
        {
            self.paste(&c.to_string());
            return false;
        }
        let count = self.inputs().len();
        match action {
            Some(Action::NextProject) => {
                self.field = cycled(self.field.min(count - 1), count, false)
            }
            Some(Action::PreviousProject) => {
                self.field = cycled(self.field.min(count - 1), count, true);
            }
            Some(Action::Backspace) if input == TeamInput::Model => {
                self.model.pop();
            }
            Some(Action::ClearInput) if input == TeamInput::Model => self.model.clear(),
            Some(Action::Expand | Action::Down | Action::Collapse | Action::Up) => {
                let backwards = matches!(action, Some(Action::Collapse | Action::Up));
                match input {
                    TeamInput::Provider => {
                        self.provider = cycled_provider(
                            crate::harnesses::launchable(),
                            &self.provider,
                            backwards,
                        );
                        self.prefill();
                    }
                    TeamInput::Model => {
                        self.model = cycled_pick(
                            ids(&crate::launch_options::models(self.provider())),
                            None,
                            &self.model,
                            backwards,
                        );
                    }
                    TeamInput::Effort => {
                        let offer = self.offer();
                        let current = self.chosen_effort(&offer).cloned().unwrap_or_default();
                        self.effort = cycled_pick(&offer.efforts, None, &current, backwards);
                    }
                }
                self.error.clear();
            }
            Some(Action::Confirm) => match self.arguments() {
                Ok(arguments) => {
                    self.error.clear();
                    self.saving = Some(call(terminals, "set_team_choice", arguments));
                }
                Err(error) => self.error = error.to_string(),
            },
            _ => {}
        }
        false
    }

    pub fn draw(&self, frame: &mut Frame, keys: &Keys) {
        let provider = self.provider();
        let offer = self.offer();
        let default = &offer.default;
        let inputs = self.inputs();
        let loaded = self.choices.is_some();
        let editing = loaded && self.saving.is_none();
        let focused = editing.then(|| self.field.min(inputs.len() - 1));
        let model = or_type(
            team_default(&default.model_label),
            focused.is_some_and(|index| inputs[index] == TeamInput::Model),
        );
        let chosen = self.chosen_effort(&offer).cloned();
        let effort = chosen
            .or_else(|| default.effort.as_deref().map(team_default))
            .unwrap_or_default();
        let provider_name = crate::harnesses::name(provider);
        let model_name = crate::launch_options::model_name(provider, &self.model);
        let mut fields = vec![dialog::Field::fixed("Manager", &self.name)];
        fields.extend(inputs.iter().map(|input| match input {
            TeamInput::Provider => dialog::Field::choice("Provider", &provider_name),
            TeamInput::Model if !loaded => dialog::Field::fixed("Model", "…"),
            TeamInput::Model if self.model.is_empty() => dialog::Field::choice("Model", &model),
            TeamInput::Model if model_name.is_some() => {
                dialog::Field::choice("Model", model_name.as_deref().unwrap_or_default())
            }
            TeamInput::Model => dialog::Field::text("Model", &self.model),
            TeamInput::Effort if !loaded => dialog::Field::fixed("Effort", "…"),
            TeamInput::Effort => dialog::Field::choice("Effort", &effort),
        }));
        let (status, tone) = if self.saving.is_some() {
            ("Saving…".to_owned(), dialog::Tone::Info)
        } else if !self.error.is_empty() {
            (self.error.clone(), dialog::Tone::Bad)
        } else if self.loading.is_some() {
            ("Reading its team…".to_owned(), dialog::Tone::Info)
        } else {
            (
                format!(
                    "The {} agents {} creates run on these unless it names its own; Default is the configuration's.",
                    crate::harnesses::name(provider),
                    self.name
                ),
                dialog::Tone::Info,
            )
        };
        let width = dialog::width_for(frame.area().width, 76);
        let status = dialog::status(&status, tone);
        let status_height = status.line_count(width.saturating_sub(4)) as u16;
        let field_height = fields.len() as u16;
        let inner = dialog::modal(
            frame,
            "Team model & effort",
            width,
            field_height + status_height + 5,
        );
        let areas = Layout::vertical([
            Constraint::Length(field_height),
            Constraint::Length(1),
            Constraint::Length(status_height),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        frame.render_widget(
            Paragraph::new(dialog::fields(
                &fields,
                focused.map(|index| index + 1),
                editing,
                areas[0].width,
            )),
            areas[0],
        );
        frame.render_widget(status, areas[2]);
        let hints = if self.saving.is_some() {
            dialog::hints(&[(String::from("…"), "saving")])
        } else if !loaded {
            dialog::action_hints(keys, &[(Action::Cancel, "close")])
        } else {
            let choices = keys.pair(Action::Collapse, Action::Expand);
            dialog::hints(&[
                (keys.label(Action::Confirm), "save"),
                (keys.label(Action::Cancel), "cancel"),
                (keys.label(Action::NextProject), "next field"),
                (choices, "change choice"),
            ])
        };
        frame.render_widget(Paragraph::new(hints), areas[4]);
    }
}

impl crate::ui::Screen for TeamDialog {
    fn busy(&self) -> bool {
        TeamDialog::busy(self)
    }

    fn key(
        &mut self,
        key: KeyEvent,
        context: &crate::ui::ScreenContext,
        terminals: &Terminals,
    ) -> crate::ui::Keyed {
        if !TeamDialog::key(self, key, context.keys, terminals) {
            crate::ui::Keyed::Stay
        } else {
            crate::ui::Keyed::Close
        }
    }

    fn paste(&mut self, text: &str) {
        TeamDialog::paste(self, text);
    }

    fn draw(&self, frame: &mut Frame, context: &crate::ui::ScreenContext) {
        TeamDialog::draw(self, frame, context.keys);
    }
}
