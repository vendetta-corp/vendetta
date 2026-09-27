use super::*;

const PAGE: usize = 6;
const LIMIT: usize = 4096;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Receipt {
    destination: Destination,
    id: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Launch {
    destination: Destination,
    profile: Option<Value>,
    before: Vec<String>,
    placement: Option<[String; 3]>,
    #[serde(default)]
    launch_token: Option<String>,
    #[serde(default)]
    server_key: Option<String>,
    pub(super) completed: Option<String>,
}

#[derive(Clone)]
struct Project {
    name: String,
    cwd: PathBuf,
    handle: Option<String>,
}

#[derive(Clone, Copy)]
enum Step {
    Projects(usize),
    Text,
    Profiles(usize),
    Confirm,
}

pub(super) struct Wizard {
    destination: Destination,
    token: String,
    receipt: Option<String>,
    text_receipt: Option<String>,
    expires: Instant,
    projects: Vec<Project>,
    profiles: Vec<crate::session_profiles::Profile>,
    project: Option<Project>,
    profile: Option<usize>,
    step: Step,
}

fn nonce() -> Result<String> {
    let mut bytes = [0u8; 12];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn directory(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "Use an absolute directory path");
    let path = path.canonicalize()?;
    ensure!(
        path.is_dir() && path.to_str().is_some_and(|s| bounded(s, 4096)),
        "Use an existing directory"
    );
    Ok(path)
}

fn label(path: &Path) -> String {
    let mut name: String = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    if name.starts_with('-') {
        name.insert_str(0, "project");
    }
    if name.is_empty() {
        "project".into()
    } else {
        name
    }
}

impl Router {
    pub(crate) fn configure_sessions(&mut self, settings: crate::session_profiles::Settings) {
        self.sessions = settings;
    }

    fn open_session_wizard(&mut self, destination: &Destination) -> Result<()> {
        if self
            .state
            .session_launches
            .iter()
            .any(|launch| launch.destination == *destination && launch.completed.is_none())
        {
            return self.notice(destination, "A session launch is still unconfirmed. It will not be retried. Inspect the OMP terminal; discovery will finish only from its exact launch receipt.");
        }
        let sessions = self.call("list_tmux_sessions", json!({}))?;
        let entries = sessions["sessions"]
            .as_array()
            .context("Invalid tmux session list")?;
        ensure!(entries.len() <= LIMIT, "Too many tmux sessions");
        let mut projects = Vec::new();
        for entry in entries {
            let name = entry["tmux_session_name"]
                .as_str()
                .context("Missing session name")?;
            let handle = entry["id"].as_str().context("Missing session handle")?;
            let cwd = entry["cwd"].as_str().context("Missing session directory")?;
            ensure!(
                bounded(name, 256) && bounded(handle, 256),
                "Invalid session identity"
            );
            projects.push(Project {
                name: name.to_owned(),
                cwd: PathBuf::from(cwd),
                handle: Some(handle.to_owned()),
            });
        }
        for configured in &self.sessions.projects {
            let configured_cwd = directory(&configured.cwd)?;
            if projects.iter().any(|project| {
                project.name == configured.name
                    && directory(&project.cwd).is_ok_and(|cwd| cwd == configured_cwd)
            }) {
                continue;
            }
            projects.push(Project {
                name: configured.name.clone(),
                cwd: configured_cwd,
                handle: None,
            });
        }
        ensure!(projects.len() <= LIMIT, "Too many projects");
        if let Some(old) = &self.state.session_draft {
            ensure!(
                old == destination,
                "Finish or cancel the active session selection in its original destination"
            );
        }
        self.state.session_draft = Some(destination.clone());
        self.save()?;
        self.session_wizard = Some(Wizard {
            destination: destination.clone(),
            token: nonce()?,
            receipt: None,
            text_receipt: None,
            expires: Instant::now() + Duration::from_secs(900),
            projects,
            profiles: self.sessions.profiles.clone(),
            project: None,
            profile: None,
            step: Step::Projects(0),
        });
        self.show_session_wizard()
    }

    fn show_session_wizard(&mut self) -> Result<()> {
        let wizard = self
            .session_wizard
            .as_mut()
            .context("Session menu expired")?;
        wizard.token = nonce()?;
        wizard.receipt = None;
        let mut rows = Vec::new();
        let button = |text: String, action: String| json!([{"text":text,"callback_data":format!("w:{}:{action}", wizard.token)}]);
        let text = match wizard.step {
            Step::Projects(page) => {
                for (index, project) in wizard.projects.iter().enumerate().skip(page * PAGE).take(PAGE) {
                    rows.push(button(project.name.chars().take(64).collect(), format!("project-{index}")));
                }
                if page > 0 { rows.push(button("Previous".into(), format!("projects-{}", page - 1))); }
                if (page + 1) * PAGE < wizard.projects.len() { rows.push(button("Next".into(), format!("projects-{}", page + 1))); }
                rows.push(button("Type project/path".into(), "type".into()));
                "New OMP session — choose a project. Existing agents and topics are unchanged.".to_owned()
            }
            Step::Text => "New OMP session — reply to the project prompt with an existing project name or absolute directory path.".to_owned(),
            Step::Profiles(page) => {
                let mut text = "Choose launch-time capabilities. These stay fixed for this session.\n".to_owned();
                if wizard.profiles.is_empty() {
                    rows.push(button("default".into(), "profile-0".into()));
                    text.push_str("default — existing OMP environment");
                } else {
                    for (index, profile) in wizard.profiles.iter().enumerate().skip(page * PAGE).take(PAGE) {
                        rows.push(button(profile.name.chars().take(64).collect(), format!("profile-{index}")));
                        text.push_str(&format!("\n{} — {}", profile.name, profile.description.chars().take(240).collect::<String>()));
                    }
                    if page > 0 { rows.push(button("Previous".into(), format!("profiles-{}", page - 1))); }
                    if (page + 1) * PAGE < wizard.profiles.len() { rows.push(button("Next".into(), format!("profiles-{}", page + 1))); }
                }
                text
            }
            Step::Confirm => {
                let project = wizard.project.as_ref().context("Missing project")?;
                let profile = wizard.profile.and_then(|i| wizard.profiles.get(i));
                rows.push(button("Start".into(), "start".into()));
                format!("Start a separate OMP session?\nProject: {}\nDirectory: {}\nProfile: {}\n{}\nNo prompt will be sent. Setup or trust questions require manual approval in the terminal.", project.name, project.cwd.display(), profile.map_or("default", |p| p.name.as_str()), profile.map_or("Existing OMP environment", |p| p.description.as_str()))
            }
        };
        if !matches!(wizard.step, Step::Projects(_)) {
            rows.push(button("Back".into(), "back".into()));
        }
        rows.push(button("Cancel".into(), "cancel".into()));
        let destination = wizard.destination.clone();
        let mut parts = self.transport.render(&text, Format::Plain)?;
        ensure!(parts.len() == 1, "Invalid session menu rendering");
        parts[0].payload["reply_markup"] = json!({"inline_keyboard":rows});
        ensure!(
            !self.notice_pending(&destination),
            "Earlier menu delivery uncertain"
        );
        self.state.notices.push(NoticeIntent {
            destination: destination.clone(),
            chunk: 0,
        });
        self.save()?;
        let id = self.transport.send_tracked(&destination, &parts[0])?;
        ensure!(bounded(&id, 128), "Invalid menu receipt");
        self.state.session_receipts.push(Receipt {
            destination: destination.clone(),
            id: id.clone(),
        });
        self.state.retire_session_receipts();
        self.state.notices.pop();
        self.save()?;
        self.session_wizard.as_mut().unwrap().receipt = Some(id);
        if matches!(self.session_wizard.as_ref().unwrap().step, Step::Text) {
            let id = self.request_reply(&destination, "Enter an existing project name or absolute directory path. This is project selection, not an agent prompt.")?;
            self.state.session_receipts.push(Receipt {
                destination,
                id: id.clone(),
            });
            self.state.retire_session_receipts();
            self.save()?;
            // Keep the menu receipt for Back/Cancel; the text prompt is separately owned.
            self.session_wizard.as_mut().unwrap().text_receipt = Some(id);
        }
        Ok(())
    }

    pub(super) fn session_update(&mut self, update: &Incoming) -> Result<bool> {
        if self.transport.platform() != "telegram" {
            return Ok(false);
        }
        let command = matches!(
            commands::parse(
                update.text.as_deref().unwrap_or_default(),
                self.transport.bot_username()
            ),
            commands::Parsed::Slash {
                local: Some("session"),
                ..
            }
        );
        let callback = update
            .callback
            .as_ref()
            .filter(|c| c.data.starts_with("w:"));
        let receipt = update.reply_to.as_ref().is_some_and(|id| {
            self.state
                .session_receipts
                .iter()
                .any(|r| r.destination == update.destination && r.id == *id)
        });
        let active = self.state.session_draft.as_ref() == Some(&update.destination);
        if !command && callback.is_none() && !receipt && !active {
            return Ok(false);
        }
        if !update.authorized {
            return Ok(true);
        }
        if active
            && update.text.as_deref() == Some("/cancel")
            && update.callback.is_none()
            && update.photo.is_none()
            && update.voice.is_none()
        {
            self.session_wizard = None;
            self.state.session_draft = None;
            self.save()?;
            self.notice(
                &update.destination,
                "Session selection cancelled. Nothing was launched.",
            )?;
            return Ok(true);
        }
        if command {
            if update.photo.is_some()
                || update.voice.is_some()
                || update.reply_to.is_some()
                || update.callback.is_some()
            {
                self.notice(
                    &update.destination,
                    "Send /session separately from media and replies.",
                )?;
            } else {
                self.open_session_wizard(&update.destination)?;
            }
            return Ok(true);
        }
        let Some(mut wizard) = self.session_wizard.take() else {
            self.callback_notice(update, "Session menu expired. Use /session.");
            if receipt || active {
                self.notice(
                    &update.destination,
                    "Session menu expired. Nothing was sent. Use /session or /cancel.",
                )?;
            }
            return Ok(true);
        };
        if wizard.destination != update.destination || wizard.expires <= Instant::now() {
            if wizard.expires > Instant::now() {
                self.session_wizard = Some(wizard);
            }
            self.callback_notice(
                update,
                "Session menu expired or belongs to another destination.",
            );
            return Ok(true);
        }
        let mut launch = false;
        let mut cancel = false;
        let mut changed = false;
        if let Some(callback) = callback {
            let prefix = format!("w:{}:", wizard.token);
            if wizard.receipt.as_deref() == Some(&callback.message_id)
                && let Some(action) = callback.data.strip_prefix(&prefix)
            {
                match action {
                    "cancel" => cancel = true,
                    "back" => {
                        wizard.step = match wizard.step {
                            Step::Confirm => Step::Profiles(0),
                            _ => Step::Projects(0),
                        };
                        changed = true;
                    }
                    "type" if matches!(wizard.step, Step::Projects(_)) => {
                        wizard.step = Step::Text;
                        changed = true;
                    }
                    "start" if matches!(wizard.step, Step::Confirm) => launch = true,
                    _ => {
                        if let Some((kind, index)) = action.split_once('-')
                            && let Ok(index) = index.parse::<usize>()
                        {
                            match (kind, wizard.step) {
                                ("project", Step::Projects(page))
                                    if index / PAGE == page && index < wizard.projects.len() =>
                                {
                                    let mut project = wizard.projects[index].clone();
                                    match directory(&project.cwd) {
                                        Ok(cwd) => {
                                            project.cwd = cwd;
                                            wizard.project = Some(project);
                                            wizard.step = Step::Profiles(0);
                                            changed = true;
                                        }
                                        Err(_) => self.callback_notice(
                                            update,
                                            "Project directory is unavailable.",
                                        ),
                                    }
                                }
                                ("projects", Step::Projects(_))
                                    if index <= wizard.projects.len().saturating_sub(1) / PAGE =>
                                {
                                    wizard.step = Step::Projects(index);
                                    changed = true;
                                }
                                ("profiles", Step::Profiles(_))
                                    if index <= wizard.profiles.len().saturating_sub(1) / PAGE =>
                                {
                                    wizard.step = Step::Profiles(index);
                                    changed = true;
                                }
                                ("profile", Step::Profiles(page))
                                    if index / PAGE == page
                                        && (index < wizard.profiles.len()
                                            || (index == 0 && wizard.profiles.is_empty())) =>
                                {
                                    wizard.profile = Some(index);
                                    wizard.step = Step::Confirm;
                                    changed = true;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            self.callback_notice(
                update,
                if launch {
                    "Starting separate OMP session."
                } else if cancel {
                    "Cancelled."
                } else if changed {
                    "Updated."
                } else {
                    "Stale or invalid session control."
                },
            );
        } else if matches!(wizard.step, Step::Text)
            && update
                .reply_to
                .as_ref()
                .is_none_or(|id| wizard.text_receipt.as_ref() == Some(id))
            && update.photo.is_none()
            && update.voice.is_none()
            && update.reply_photo.is_none()
            && update.reply_voice.is_none()
        {
            let text = update.text.as_deref().unwrap_or_default().trim();
            let matches: Vec<_> = wizard
                .projects
                .iter()
                .filter(|p| p.name == text)
                .cloned()
                .collect();
            let project = if Path::new(text).is_absolute() {
                directory(Path::new(text)).ok().map(|cwd| Project {
                    name: label(&cwd),
                    cwd,
                    handle: None,
                })
            } else if matches.len() == 1 {
                let mut project = matches[0].clone();
                directory(&project.cwd).ok().map(|cwd| {
                    project.cwd = cwd;
                    project
                })
            } else {
                None
            };
            if let Some(project) = project {
                wizard.project = Some(project);
                wizard.step = Step::Profiles(0);
                changed = true;
            } else {
                self.notice(&update.destination, "Choose one unambiguous existing project name or an existing absolute directory. Nothing was sent to an agent.")?;
            }
        } else {
            self.notice(&update.destination, "Session selection is active. Use its buttons or Cancel; media and prompts are not sent to any agent.")?;
        }
        if cancel {
            self.state.session_draft = None;
            self.save()?;
            return Ok(true);
        }
        if launch {
            self.launch_session(wizard)?;
            return Ok(true);
        }
        self.session_wizard = Some(wizard);
        if changed {
            self.show_session_wizard()?;
        }
        Ok(true)
    }

    fn launch_session(&mut self, wizard: Wizard) -> Result<()> {
        self.state.session_launches.retain(|launch| {
            launch.completed.as_ref().is_none_or(|key| {
                !self
                    .state
                    .topics
                    .iter()
                    .any(|topic| &topic.conversation_key == key)
            })
        });
        ensure!(
            self.state.session_launches.len() < 128,
            "Session launch journal is full"
        );
        let project = wizard.project.context("Missing project")?;
        let cwd = directory(&project.cwd)?;
        let before = self
            .discover()?
            .into_iter()
            .map(|a| a.process_key)
            .collect();
        let profile = Some(wizard.profile.and_then(|i| wizard.profiles.get(i))
            .map(|p| json!({"name":p.name,"description":p.description,"skills":p.skills,"tools":p.tools,"model":p.model}))
            .unwrap_or_else(|| json!({"name":"default","description":"Existing OMP environment","skills":null,"tools":null,"model":null})));
        let mut args =
            json!({"provider":"omp", "project":project.name, "cwd":cwd, "session_profile":profile});
        if let Some(handle) = project.handle {
            args["tmux_session"] = json!(handle);
        } else {
            args["new_session_name"] = json!(project.name);
        }
        self.state.session_launches.push(Launch {
            destination: wizard.destination.clone(),
            profile,
            before,
            placement: None,
            launch_token: None,
            server_key: None,
            completed: None,
        });
        self.state.session_draft = None;
        self.save()?;
        // The claim is durable before dispatch. Any error, including malformed receipts,
        // leaves an unknown outcome and must never lead to another create_agent call.
        let result = self.call("create_agent", args)?;
        let field = |key: &str| -> Result<String> {
            let s = result[key].as_str().context("Missing launch placement")?;
            ensure!(bounded(s, 128), "Invalid launch placement");
            Ok(s.to_owned())
        };
        let placement = [field("tmux_session_id")?, field("window")?, field("pane")?];
        let launch_token = field("launch_token")?;
        let server_key = result["server_key"]
            .as_str()
            .filter(|s| bounded(s, 4096))
            .context("Missing launch server identity")?
            .to_owned();
        ensure!(
            result["provider"] == "omp"
                && result["target"]
                    == format!("{}:{}.{}", placement[0], placement[1], placement[2]),
            "Launch placement mismatch"
        );
        self.state.session_launches.last_mut().unwrap().placement = Some(placement);
        self.state.session_launches.last_mut().unwrap().launch_token = Some(launch_token);
        self.state.session_launches.last_mut().unwrap().server_key = Some(server_key);
        self.save()?;
        self.notice(&wizard.destination, "OMP launch requested. A separate topic will appear only after exact session identification. No prompt was sent; inspect the terminal for any setup or trust questions.")
    }

    pub(super) fn pending_session_launch(&self, agent: &Agent) -> bool {
        self.state
            .session_launches
            .iter()
            .any(|launch| launch.completed.is_none() && launch.matches_agent(agent))
    }

    pub(super) fn complete_session_launches(&mut self, agents: &[Agent]) -> Result<()> {
        for index in 0..self.state.session_launches.len() {
            let launch = &self.state.session_launches[index];
            if launch.completed.is_some() {
                continue;
            }
            let (Some(token), Some(server)) = (&launch.launch_token, &launch.server_key) else {
                // Legacy and uncertain receipts cannot identify a process safely.
                continue;
            };
            let matches: Vec<_> = agents
                .iter()
                .filter(|a| launch.matches_agent(a) && !a.session_id.is_empty())
                .collect();
            let [agent] = matches.as_slice() else {
                continue;
            };
            if !unique(agents, agent) {
                continue;
            }
            if let Some(profile) = launch.profile.clone() {
                let bound = self.call(
                    "bind_session_profile",
                    json!({"id":agent.id,"session_profile":profile,
                        "expected_launch_token":token,"expected_server_key":server}),
                );
                // A process can disappear or be replaced between discovery and binding.
                // Keep its durable no-replay claim, without blocking unrelated topics.
                if !bound.is_ok_and(|bound| bound["bound"] == true && bound["id"] == agent.id) {
                    continue;
                }
            }
            self.state.session_launches[index].completed = Some(agent.conversation_key.clone());
            self.save()?;
        }
        Ok(())
    }
}

impl Launch {
    fn matches_agent(&self, agent: &Agent) -> bool {
        let (Some(placement), Some(token), Some(server)) =
            (&self.placement, &self.launch_token, &self.server_key)
        else {
            return false;
        };
        agent.provider == "omp"
            && agent.tmux_session_id == placement[0]
            && agent.window == placement[1]
            && agent.pane == placement[2]
            && agent.launch_token.as_ref() == Some(token)
            && agent.server_key.as_ref() == Some(server)
            && !self.before.contains(&agent.process_key)
    }
}

impl State {
    fn retire_session_receipts(&mut self) {
        // Unmatched reply_to messages remain guarded by the normal question-reply path.
        let retired = self.session_receipts.len().saturating_sub(LIMIT);
        self.session_receipts.drain(..retired);
    }

    pub(super) fn validate_sessions(&self) -> Result<()> {
        ensure!(
            self.session_receipts.len() <= LIMIT && self.session_launches.len() <= 128,
            "Invalid session journal limits"
        );
        ensure!(
            self.session_draft.as_ref().is_none_or(valid_destination),
            "Invalid session draft destination"
        );
        for receipt in &self.session_receipts {
            ensure!(
                valid_destination(&receipt.destination) && bounded(&receipt.id, 128),
                "Invalid session receipt"
            );
        }
        for launch in &self.session_launches {
            ensure!(
                valid_destination(&launch.destination)
                    && launch.before.len() <= MAX_TOPICS
                    && launch.before.iter().all(|key| bounded(key, 4096))
                    && launch
                        .placement
                        .as_ref()
                        .is_none_or(|p| p.iter().all(|s| bounded(s, 128)))
                    && launch.launch_token.as_ref().is_none_or(|s| bounded(s, 128))
                    && launch.server_key.as_ref().is_none_or(|s| bounded(s, 4096))
                    && launch.launch_token.is_some() == launch.server_key.is_some()
                    && launch
                        .completed
                        .as_ref()
                        .is_none_or(|key| bounded(key, 4096)),
                "Invalid session launch identity"
            );
            if let Some(profile) = &launch.profile {
                let _: crate::session_profiles::Profile = serde_json::from_value(profile.clone())?;
            }
        }
        Ok(())
    }
}
