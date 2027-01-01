//! Launch dialog argument construction, dispatch, outcome polling, paste, and key handling.

use super::*;

impl Dialog {
    pub(super) fn arguments(&self) -> anyhow::Result<serde_json::Value> {
        anyhow::ensure!(
            !(self.manager && self.window),
            "A manager starts in its project's Agents tab, not a terminal window"
        );
        if self.asks_team() {
            checked_model(&self.team_model)
                .map_err(|error| anyhow::anyhow!("Team model: {error}"))?;
        }
        let form = self.form();
        if let Some(refused) = &form.refused {
            anyhow::bail!("{refused}");
        }
        anyhow::ensure!(
            form.runs == self.provider,
            "{} is no longer offered here",
            crate::harnesses::name(&self.provider)
        );
        // What the form shows, and where the chooser starts it.
        let mut value: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&form.create)?;
        let place = value
            .get("place")
            .and_then(|place| place.as_str())
            .map(str::to_owned);
        for field in ["project", "cwd", "group", "project_id", "place"] {
            value.remove(field);
        }
        if self.window {
            value.remove("placement");
        }
        // The profile's own, beside the effort shown, which is that model's.
        if self.profile_model().is_some() {
            value.remove("model");
            value.remove("effort");
            let started = self.started();
            if let Some(effort) = started.pick.effort.or(started.default.effort) {
                value.insert("effort".into(), effort.into());
            }
        }
        value.insert("provider".into(), self.provider.as_str().into());
        for (field, at) in self.destination(place)? {
            value.insert(field.into(), at.into());
        }
        let mut value = value.into();
        if self.shared.is_none() {
            self.launch_options(&mut value)?;
        }
        Ok(value)
    }

    /// Where it starts, as `create_agent` names it; `place` as the kit's form does.
    fn destination(&self, place: Option<String>) -> anyhow::Result<Vec<(&'static str, String)>> {
        if let Some(shared) = &self.shared {
            return Ok(vec![
                ("person", shared.person.clone()),
                ("project", shared.project.clone()),
            ]);
        }
        let project = self.project.trim();
        let cwd = self.cwd.trim();
        if !self.by_folder() {
            // By the project's id, in its checkout there or a clone.
            if let Some((record, choice)) = self.place() {
                let place = place.unwrap_or(choice.place);
                // The folder is this computer's: the one picked may lack it.
                let subdir = self.subdir().filter(|_| place != AUTO);
                let mut at = vec![("project_id", record.record.id.clone()), ("place", place)];
                at.extend(subdir.map(|subdir| ("subdir", subdir)));
                return Ok(at);
            }
            // Neither a project nor a folder: a chat in Chats.
            if self.chat() {
                return Ok(Vec::new());
            }
            // A sandbox's agent starts in its clone, which the worker chooses.
            return Ok(vec![("project", project.into()), ("cwd", cwd.into())]);
        }
        // Another worktree is filed under its record, whatever is typed.
        let filed = self.window || self.other_checkout();
        anyhow::ensure!(
            filed || !project.is_empty(),
            "Enter a project name, or clear the folder to start a chat"
        );
        let folder = std::path::Path::new(cwd);
        anyhow::ensure!(
            folder.is_absolute(),
            "Give the folder's full path, starting with /"
        );
        anyhow::ensure!(folder.is_dir(), "{cwd} is not an existing folder");
        // On this host, though a sandbox may have the project's name.
        let mut at = vec![("cwd", cwd.to_owned()), ("place", HOST.to_owned())];
        if self.window {
            at.push(("placement", "terminal".into()));
        }
        if !filed {
            at.push(("project", project.to_owned()));
        }
        Ok(at)
    }

    /// The rest of a launch's arguments: its terminal, profile, and a
    /// manager's members and request or an agent's first message.
    fn launch_options(&self, value: &mut serde_json::Value) -> anyhow::Result<()> {
        if let Some(terminal) = &self.terminal
            && value["placement"] != "headless"
        {
            value["terminal"] = terminal.clone().into();
        }
        if self.profile > 0 {
            let profile = self.profiles().nth(self.profile - 1).ok_or_else(|| {
                anyhow::anyhow!("Selected profile is unavailable for this provider")
            })?;
            anyhow::ensure!(
                profile.model.is_none() || self.model.trim().is_empty(),
                "The profile {} names its model; clear Model",
                profile.name
            );
            value["session_profile"] = serde_json::to_value(profile)?;
        }
        if self.manager {
            value["manager"] = true.into();
            if !self.members.is_empty() {
                value["members"] = self
                    .members
                    .iter()
                    .map(|member| member.key.as_str())
                    .collect::<Vec<_>>()
                    .into();
            }
            let task = self.task.trim();
            if !task.is_empty() {
                anyhow::ensure!(
                    task.len() <= MAX_TASK,
                    "The request is at most {} KiB",
                    MAX_TASK / 1024
                );
                value["task"] = task.into();
            }
        } else if self.prompts() {
            let prompt = self.task.trim();
            if !prompt.is_empty() {
                anyhow::ensure!(
                    prompt.len() <= MAX_TASK,
                    "The first message is at most {} KiB",
                    MAX_TASK / 1024
                );
                value["prompt"] = prompt.into();
            }
        }
        Ok(())
    }

    /// A launch is out, other than one whose place is being made, which goes
    /// on without the dialog.
    pub(crate) fn busy(&self) -> bool {
        self.receiver.is_some() && self.making().is_none()
    }

    /// The start under way, once its place is made first.
    pub(super) fn making(&self) -> Option<Start> {
        self.receiver.as_ref()?;
        self.making.lock().unwrap().start.clone()
    }

    /// What a failed launch asks for again, when it started nothing.
    pub(super) fn again(&self) -> Option<serde_json::Value> {
        if self.receiver.is_some() {
            return None;
        }
        self.making.lock().unwrap().again.clone()
    }

    #[cfg(test)]
    pub(crate) fn set_pending_for_test(
        &mut self,
        receiver: mpsc::Receiver<Result<Launched, String>>,
    ) {
        self.dispatched = true;
        self.receiver = Some(receiver);
    }

    /// The launch outcome once known; `Ok(None)` started in a terminal window.
    /// A manager that started without its brief keeps the dialog open to say so.
    pub fn outcome(&mut self) -> Option<Result<Option<LaunchedTarget>, String>> {
        let result = match self.receiver.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Launch worker disconnected".into()),
        };
        self.receiver = None;
        Some(match result {
            Ok(launched) => {
                if let Some(warning) = launched.warning {
                    self.warning = warning;
                }
                self.started_on = launched.on;
                Ok(launched.target)
            }
            // A refusal started nothing: its message, without its code.
            Err(error) => {
                self.error = match refused(&error) {
                    Some(said) => said.to_owned(),
                    None if self.again().is_some() => error.clone(),
                    None => {
                        format!("{error}\nLaunch may have started. Inspect before trying again.")
                    }
                };
                Err(error)
            }
        })
    }

    pub fn paste(&mut self, text: &str) {
        if self.dispatched || self.confirming() {
            return;
        }
        self.provisional = false;
        let input = self.input();
        match input {
            Input::Project if !self.window => self.project.push_str(&dialog::pasted_line(text)),
            Input::Folder => {
                self.folder_edited = true;
                self.cwd.push_str(&dialog::pasted_line(text));
            }
            Input::RunName => self.run_name.push_str(&dialog::pasted_line(text)),
            Input::Model => self.model.push_str(dialog::pasted_line(text).trim()),
            Input::TeamModel => self.team_model.push_str(dialog::pasted_line(text).trim()),
            // A request may span lines; other control characters never reach it.
            Input::Request => self.task.extend(
                text.replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .chars()
                    .map(|c| {
                        if c.is_control() && c != '\n' && c != '\t' {
                            ' '
                        } else {
                            c
                        }
                    }),
            ),
            _ => {}
        }
        self.typed(input);
    }

    /// `input` was typed in: another project or folder has its own places, and
    /// what was refused is asked again.
    fn typed(&mut self, input: Input) {
        if matches!(input, Input::Project | Input::Folder) {
            self.retarget(input);
            self.hold(input);
        }
        self.error.clear();
    }

    // Returns true only when the dialog can be dismissed. Dispatch is one-shot:
    // errors may be uncertain and must never turn Enter into a duplicate launch.
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, terminals: &Terminals) -> bool {
        let action = keys.action(key);
        if self.receiver.is_some() {
            return self.making().is_some()
                && matches!(action, Some(Action::Cancel | Action::Abort));
        }
        if matches!(action, Some(Action::Cancel | Action::Abort)) {
            return true;
        }
        if self.dispatched {
            if action == Some(Action::Confirm)
                && let Some(arguments) = self.again()
            {
                self.error.clear();
                self.dispatch(arguments, terminals);
            }
            return false;
        }
        // Anything but moving between fields is the owner's choice.
        if !matches!(action, Some(Action::NextProject | Action::PreviousProject)) {
            self.provisional = false;
        }
        if self.confirming() {
            if action == Some(Action::Confirm) {
                self.recheck();
                if let Some(arguments) = self.reviewed.clone() {
                    self.dispatch(arguments, terminals);
                }
            }
            return false;
        }
        let input = self.input();
        let editing = matches!(
            input,
            Input::Project
                | Input::RunName
                | Input::Folder
                | Input::Model
                | Input::TeamModel
                | Input::Request
        );
        if editing
            && let KeyCode::Char(c) = key.code
            && crate::keys::plain(&key)
        {
            self.paste(&c.to_string());
            return false;
        }
        let count = self.inputs().len();
        match action {
            Some(Action::Backspace | Action::ClearInput) if editing => {
                self.erase(input, action == Some(Action::ClearInput));
                self.typed(input);
            }
            Some(Action::NextProject) => self.field = (self.field + 1) % count,
            Some(Action::PreviousProject) => self.field = (self.field + count - 1) % count,
            Some(Action::Expand | Action::Down | Action::Collapse | Action::Up) => {
                let backwards = matches!(action, Some(Action::Collapse | Action::Up));
                self.error.clear();
                match input {
                    Input::Type if self.offers_group => self.cycle_type(backwards),
                    Input::Type if self.window => {
                        self.error = "A manager starts in its project's Agents tab, so this chooser, which starts agents in a new terminal window, cannot start one.".into();
                    }
                    Input::Type => self.manager = !self.manager,
                    Input::Provider => self.switch_provider(backwards),
                    Input::Place => {
                        self.cycle_place(backwards);
                        self.headless = None;
                        self.settle_place();
                    }
                    Input::Login => self.cycle_login(backwards),
                    Input::Headless => self.toggle_headless(),
                    Input::Model => {
                        let default = self.form().default.model;
                        let models = self.models();
                        self.model =
                            cycled_pick(ids(&models), default.as_deref(), &self.model, backwards);
                    }
                    Input::TeamModel => {
                        self.team_model =
                            cycled_pick(ids(&self.models()), None, &self.team_model, backwards);
                    }
                    Input::Effort => {
                        let started = self.started();
                        self.effort = cycled_pick(
                            &started.efforts,
                            started.default.effort.as_deref(),
                            &started.pick.effort.unwrap_or_default(),
                            backwards,
                        );
                    }
                    Input::TeamEffort => {
                        let form = self.form();
                        self.team_effort = cycled_pick(
                            &form.team_efforts,
                            None,
                            &form.team.effort.unwrap_or_default(),
                            backwards,
                        );
                    }
                    Input::Profile => {
                        self.profile = cycled(self.profile, self.profiles().count() + 1, backwards);
                    }
                    _ => {}
                }
                self.hold(input);
            }
            // The Chats view goes on.
            Some(Action::Confirm) if self.group => return true,
            Some(Action::Confirm) => match self.arguments() {
                Ok(arguments) => {
                    self.reviewed = Some(arguments);
                    self.error.clear();
                }
                Err(error) => self.error = error.to_string(),
            },
            _ => {}
        }
        false
    }

    /// Agent, manager, group: a manager not where agents start in a window.
    fn cycle_type(&mut self, backwards: bool) {
        let kinds: &[(bool, bool)] = match self.window {
            true => &[(false, false), (false, true)],
            false => &[(false, false), (true, false), (false, true)],
        };
        let now = kinds
            .iter()
            .position(|kind| *kind == (self.manager, self.group));
        (self.manager, self.group) = kinds[cycled(now.unwrap_or(0), kinds.len(), backwards)];
        let at = self.inputs().iter().position(|input| *input == Input::Type);
        self.field = at.unwrap_or(0);
    }

    /// Sends `arguments` on a thread of its own, which follows a place made first.
    fn dispatch(&mut self, mut arguments: serde_json::Value, terminals: &Terminals) {
        // What does not start where it lands is left out, not refused.
        arguments["fit"] = true.into();
        let terminals = terminals.clone();
        // A first message waits for the agent to take input too.
        let waits = self.manager || arguments.get("prompt").is_some();
        let server = self.server.clone();
        let open: Weak<()> = Arc::downgrade(&self.open);
        self.making = Arc::default();
        let making = self.making.clone();
        let manager = self.manager;
        self.dispatched = true;
        self.receiver = Some(crate::background(move || {
            // A manager's launch waits for it to take its brief, on a
            // connection of its own so the chooser's calls never wait.
            let create = |server: &crate::server::Server| {
                vendetta_protocol::rpc::projects::create_after_job(
                    |method, arguments| {
                        if method != "create_agent" {
                            return server.call(method, arguments);
                        }
                        let mut held = making.lock().unwrap();
                        held.again = None;
                        // Its place is made: what is left is the agent's start.
                        if let Some(start) = &mut held.start {
                            (start.step, start.steps) = (None, Vec::new());
                            start.since_ms = vendetta_protocol::now_ms_i64();
                        }
                        drop(held);
                        let answer = server.call(method, arguments.clone());
                        making.lock().unwrap().answered(arguments, &answer, manager);
                        answer
                    },
                    arguments,
                    PLACE_POLL,
                    |job| {
                        if let Some(start) = &mut making.lock().unwrap().start {
                            at_step(start, job);
                        }
                    },
                )
            };
            let value = if waits {
                crate::server::dedicated(terminals.socket()).and_then(|server| create(&server))
            } else {
                crate::server::shared(terminals.socket()).and_then(|server| create(&server))
            };
            value
                .and_then(|value| {
                    launched(&value, |key| {
                        // Closed while its place was made: nothing opens under the owner.
                        anyhow::ensure!(open.upgrade().is_some(), "The dialog closed");
                        crate::sandboxes_ui::focus(terminals.socket(), &server, key)
                    })
                })
                .map_err(|error| error.to_string())
        }));
    }

    /// Removes the last character of `input`'s text, or `all` of it.
    fn erase(&mut self, input: Input, all: bool) {
        let text = match input {
            Input::Folder => {
                self.folder_edited = true;
                &mut self.cwd
            }
            Input::RunName => &mut self.run_name,
            Input::Model => &mut self.model,
            Input::TeamModel => &mut self.team_model,
            Input::Request => &mut self.task,
            Input::Project if !self.window => &mut self.project,
            _ => return,
        };
        if all {
            text.clear();
        } else {
            text.pop();
        }
    }
}
