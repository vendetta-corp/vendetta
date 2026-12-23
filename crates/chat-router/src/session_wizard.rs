//! Interactive session-creation wizard state machine and paging.

use super::*;

const PAGE: usize = 6;
const LIMIT: usize = 4096;
const MENU_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    destination: Destination,
    pub(super) id: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Launch {
    destination: Destination,
    profile: Option<Value>,
    /// The provider of a launch without a profile; a profile names its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<String>,
    before: Vec<String>,
    placement: Option<[String; 3]>,
    #[serde(default)]
    launch_token: Option<String>,
    #[serde(default)]
    server_key: Option<String>,
    #[serde(default)]
    pub(super) auto_bind: bool,
    #[serde(default)]
    initial_claimed: bool,
    pub(super) completed: Option<String>,
}

#[derive(Clone)]
pub struct Project {
    name: String,
    /// None for a new chat: the worker makes its folder in Chats.
    cwd: Option<PathBuf>,
}

#[derive(Clone, Copy)]
enum Step {
    Projects(usize),
    Text,
    Providers,
    Profiles(usize),
    Confirm,
}

pub struct Wizard {
    destination: Destination,
    token: String,
    /// The menu on screen; none while its send is unconfirmed: its buttons
    /// count all the same, and it is shown again.
    receipt: Option<String>,
    text_receipt: Option<String>,
    #[cfg(feature = "testing")]
    pub expires: Instant,
    #[cfg(not(feature = "testing"))]
    pub(crate) expires: Instant,
    projects: Vec<Project>,
    profiles: Vec<vendetta_protocol::Profile>,
    project: Option<Project>,
    profile: Option<usize>,
    /// What the worker launches, the configured default first.
    providers: Vec<ProviderId>,
    provider: ProviderId,
    /// The worker's harnesses when the wizard opened: names and profiles.
    harnesses: vendetta_protocol::Harnesses,
    step: Step,
    auto_bind: bool,
}

pub(super) struct Initial {
    update: Incoming,
    pub(super) expires: Instant,
    confirmation: Option<(String, Option<String>, Agent)>,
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

/// Whether a session profile is for `provider`.
fn profile_for(profile: &vendetta_protocol::Profile, provider: &ProviderId) -> bool {
    profile.provider == *provider
}

impl Wizard {
    /// Its harness takes launch-time session profiles.
    fn profiles_apply(&self) -> bool {
        self.harnesses
            .has(self.provider.as_str(), Capability::SessionProfiles)
    }
}

pub fn label(path: &Path) -> String {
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
    pub(crate) fn configure_sessions(&mut self, settings: vendetta_protocol::SessionSettings) {
        self.sessions = settings;
    }

    /// The providers the worker launches, from its `launch_options`.
    pub(crate) fn configure_launch_providers(&mut self, providers: Vec<ProviderId>) {
        self.launch_providers = providers;
    }

    fn open_session_wizard(&mut self, destination: &Destination) -> Result<()> {
        if self
            .state
            .session_launches
            .iter()
            .any(|launch| launch.destination == *destination && launch.completed.is_none())
        {
            return self.insist(destination, "A session launch is still unconfirmed. It will not be retried. Inspect its terminal; discovery will finish only from its exact launch receipt.");
        }
        let mut providers = self.launch_providers.clone();
        if let Some(index) = providers
            .iter()
            .position(|p| Some(p) == self.default_provider.as_ref())
        {
            providers[..=index].rotate_right(1);
        }
        ensure!(
            !providers.is_empty(),
            "The worker offers no provider to launch"
        );
        // The running terminals' project sessions, beside the history's
        // projects; with no host running, the history's alone.
        let sessions = self
            .call("list_tmux_sessions", json!({}))
            .unwrap_or_else(|_| json!({"sessions": []}));
        let entries = sessions["sessions"]
            .as_array()
            .context("Invalid project session list")?;
        ensure!(entries.len() <= LIMIT, "Too many project sessions");
        let mut projects = Vec::new();
        let history = self.call("list_history", json!({}))?;
        for entry in history["entries"]
            .as_array()
            .context("Invalid project history")?
        {
            let Some(name) = entry["project"].as_str() else {
                continue;
            };
            let Some(cwd) = entry["cwd"].as_str() else {
                continue;
            };
            // Never a second agent in the Master's folder: it would be
            // taken for the Master.
            if entry["master"] != true
                && !vendetta_protocol_rt::is_master_directory(cwd)
                && !projects
                    .iter()
                    .any(|project: &Project| project.name == name)
                && bounded(name, 256)
                && directory(Path::new(cwd)).is_ok()
            {
                projects.push(Project {
                    name: name.into(),
                    cwd: Some(cwd.into()),
                });
            }
        }
        for entry in entries {
            let name = entry["tmux_session_name"]
                .as_str()
                .context("Missing session name")?;
            if projects.iter().any(|project| project.name == name) {
                continue;
            }
            let cwd = entry["cwd"].as_str().context("Missing session directory")?;
            ensure!(bounded(name, 256), "Invalid session identity");
            if vendetta_protocol_rt::is_master_directory(cwd) {
                continue;
            }
            projects.push(Project {
                name: name.to_owned(),
                cwd: Some(PathBuf::from(cwd)),
            });
        }
        // Chats first, then the order found.
        projects.sort_by_key(|project| project.name != vendetta_protocol::CHATS);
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
            expires: Instant::now() + MENU_IDLE_TIMEOUT,
            projects,
            profiles: self.sessions.profiles.clone(),
            project: None,
            profile: None,
            provider: providers[0].clone(),
            providers,
            harnesses: self.harnesses().clone(),
            step: Step::Projects(0),
            auto_bind: false,
        });
        self.show_session_wizard()
    }

    /// Shows the open menu again when it may not have arrived.
    pub(super) fn show_session_again(&mut self) -> Result<()> {
        let lost = self.session_wizard.as_ref().is_some_and(|wizard| {
            wizard.receipt.is_none() && !self.just_asked(notices::Ask::Session, &wizard.token)
        });
        if lost {
            self.show_session_menu()?;
        }
        Ok(())
    }

    /// The chats of the open menu and of the first messages kept for one.
    pub(super) fn session_chats(&mut self) -> impl Iterator<Item = &mut Destination> {
        let menu = self.session_wizard.iter_mut();
        let first = self.initial_sessions.iter_mut();
        menu.map(|menu| &mut menu.destination)
            .chain(first.map(|initial| &mut initial.update.destination))
    }

    /// Whether the session menu, or the question about a first message, with
    /// this token is open.
    pub(super) fn session_token_open(&self, token: &str) -> bool {
        self.session_wizard
            .as_ref()
            .is_some_and(|wizard| wizard.token == token)
            || self.initial_sessions.iter().any(|initial| {
                let confirmation = initial.confirmation.as_ref();
                confirmation.is_some_and(|(open, ..)| open == token)
            })
    }

    /// Whether `id` is a menu or prompt this router knows it sent.
    fn known_prompt(&self, id: &str) -> bool {
        let receipts = self.state.session_receipts.iter();
        receipts.map(|receipt| &receipt.id).any(|known| known == id)
            || self
                .state
                .topics
                .iter()
                .any(|topic| topic.question_menus.iter().any(|known| known == id))
    }

    fn show_session_wizard(&mut self) -> Result<()> {
        let wizard = self
            .session_wizard
            .as_mut()
            .context("Session menu expired")?;
        wizard.token = nonce()?;
        self.show_session_menu()
    }

    /// The open menu, under the token it has.
    fn show_session_menu(&mut self) -> Result<()> {
        let wizard = self
            .session_wizard
            .as_mut()
            .context("Session menu expired")?;
        wizard.receipt = None;
        let mut rows = Vec::new();
        let button = |text: String, action: String| json!([{"text":text,"callback_data":format!("w:{}:{action}", wizard.token)}]);
        let text = match wizard.step {
            Step::Projects(page) => {
                if page == 0 {
                    rows.push(button("New chat".into(), "chat".into()));
                }
                for (index, project) in wizard.projects.iter().enumerate().skip(page * PAGE).take(PAGE) {
                    rows.push(button(project.name.chars().take(64).collect(), format!("project-{index}")));
                }
                if page > 0 { rows.push(button("Previous".into(), format!("projects-{}", page - 1))); }
                if (page + 1) * PAGE < wizard.projects.len() { rows.push(button("Next".into(), format!("projects-{}", page + 1))); }
                rows.push(button("Type project/path".into(), "type".into()));
                "New agent session — choose a project. Existing agents and topics are unchanged.".to_owned()
            }
            Step::Text => "New agent session — reply to the project prompt with an existing project name or absolute directory path.".to_owned(),
            Step::Providers => {
                for provider in &wizard.providers {
                    rows.push(button(wizard.harnesses.name(provider.as_str()), format!("provider-{}", provider.as_str())));
                }
                "Choose the native provider. Authentication and permissions are unchanged.".to_owned()
            }
            Step::Profiles(page) => {
                let mut text = "Choose launch-time capabilities. These stay fixed for this session.\n".to_owned();
                rows.push(button("Existing environment".into(), "default".into()));
                let profiles: Vec<_> = wizard.profiles.iter().enumerate()
                    .filter(|(_, p)| profile_for(p, &wizard.provider)).collect();
                for (index, profile) in profiles.iter().skip(page * PAGE).take(PAGE) {
                    rows.push(button(profile.name.chars().take(64).collect(), format!("profile-{index}")));
                    text.push_str(&format!("\n{} — {}", profile.name, profile.description.chars().take(240).collect::<String>()));
                }
                if page > 0 { rows.push(button("Previous".into(), format!("profiles-{}", page - 1))); }
                if (page + 1) * PAGE < profiles.len() { rows.push(button("Next".into(), format!("profiles-{}", page + 1))); }
                text
            }
            Step::Confirm => {
                let project = wizard.project.as_ref().context("Missing project")?;
                let profile = wizard.profile.and_then(|i| wizard.profiles.get(i));
                rows.push(button("Start".into(), "start".into()));
                let capabilities = if wizard.profiles_apply() {
                    format!("Profile: {}\n{}\n", profile.map_or("Existing environment", |p| p.name.as_str()), profile.map_or("Inherit existing environment", |p| p.description.as_str()))
                } else {
                    String::new()
                };
                let directory = project.cwd.as_ref().map_or_else(|| "a new folder".to_owned(), |cwd| cwd.display().to_string());
                format!("Start a separate {} session?\nProject: {}\nDirectory: {directory}\n{capabilities}No prompt will be sent. Setup or trust questions require manual approval in the terminal.", wizard.harnesses.name(wizard.provider.as_str()), project.name)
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
        let token = wizard.token.clone();
        let id = self.say_tracked(&destination, 0, &parts[0])?;
        self.asked(notices::Ask::Session, &token, id.is_some());
        self.session_wizard.as_mut().unwrap().receipt = id.clone();
        let Some(id) = id else {
            return Ok(());
        };
        self.state.session_receipts.push(Receipt {
            destination: destination.clone(),
            id,
        });
        self.state.retire_session_receipts();
        self.save()?;
        if matches!(self.session_wizard.as_ref().unwrap().step, Step::Text) {
            let text = "Enter an existing project name or absolute directory path. This is project selection, not an agent prompt.";
            let Some(id) = self.request_reply(&destination, text)? else {
                // A name sent without replying to it counts too.
                return self.insist_while(&destination, text, notices::Stands::Session(token));
            };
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

    pub(super) fn expire_session_menu(&mut self) -> Result<Option<Destination>> {
        if self.state.session_draft.is_none()
            || self
                .session_wizard
                .as_ref()
                .is_some_and(|wizard| wizard.expires > Instant::now())
        {
            return Ok(None);
        }
        let destination = self.state.session_draft.take().unwrap();
        let wizard = self.session_wizard.take();
        self.initial_sessions
            .retain(|initial| initial.update.destination != destination);
        // Release the draft before any display operation. Lost edits are not replayed.
        self.save()?;
        if let Some(receipt) = wizard.and_then(|wizard| wizard.receipt) {
            self.active()?;
            let _ = self.effect()?.clear_keyboard(&destination, &receipt);
        }
        Ok(Some(destination))
    }

    pub(super) fn session_update(&mut self, update: &Incoming) -> Result<bool> {
        if self.initial_session_update(update)? {
            return Ok(true);
        }
        if !self.transport.capabilities().owner_chat {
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
        let expired_destination = if update.authorized {
            self.expire_session_menu()?
        } else {
            None
        };
        let expired_here = expired_destination.as_ref() == Some(&update.destination);
        if expired_here
            && (callback.is_some_and(|callback| {
                callback.data.ends_with(":cancel")
                    && self.state.session_receipts.iter().any(|receipt| {
                        receipt.destination == update.destination
                            && receipt.id == callback.message_id
                    })
            }) || (update.callback.is_none()
                && update.text.as_deref() == Some("/cancel")
                && update.photo.is_none()
                && update.document.is_none()
                && update.reply_document.is_none()
                && update.voice.is_none()))
        {
            self.callback_notice(update, "Cancelled.");
            self.notice(&update.destination, "Session selection cancelled. Nothing was launched. Send a new message to start again.")?;
            return Ok(true);
        }
        let active = self.state.session_draft.as_ref() == Some(&update.destination);
        let confirming = self.initial_sessions.iter().find_map(|initial| {
            let (token, ..) = initial.confirmation.as_ref()?;
            (initial.update.destination == update.destination && initial.expires > Instant::now())
                .then(|| token.clone())
        });
        if update.authorized
            && update.callback.is_none()
            && !command
            && let Some(token) = confirming
        {
            self.insist_while(
                &update.destination,
                "Choose Yes or No on the first-message confirmation before sending another prompt.",
                notices::Stands::Session(token),
            )?;
            return Ok(true);
        }
        let fresh = update.authorized
            && update.callback.is_none()
            && update.message_id.is_some()
            && (update.reply_to.is_none()
                || update.reply_photo.is_some()
                || update.reply_voice.is_some()
                || update.reply_document.is_some())
            && (update.text.is_some()
                || update.photo.is_some()
                || update.document.is_some()
                || update.voice.is_some())
            && self.valid_incoming_destination(&update.destination)
            && (update.destination.thread.is_some() || !self.has_master)
            && !self
                .state
                .topics
                .iter()
                .any(|topic| topic.destination.as_ref() == Some(&update.destination))
            && !self
                .state
                .session_launches
                .iter()
                .any(|launch| launch.destination == update.destination);
        if fresh && !command && !active && !receipt {
            ensure!(
                self.initial_sessions.len() < 128,
                "Too many pending first messages"
            );
            ensure!(
                std::iter::once(update).chain(&update.album).all(|member| {
                    member.text.as_ref().is_none_or(|text| text.len() <= 65536)
                        && member.reply_photo.as_ref().is_none_or(|reply| {
                            reply
                                .caption
                                .as_ref()
                                .is_none_or(|text| text.len() <= 65536)
                        })
                        && member.reply_document.as_ref().is_none_or(|reply| {
                            reply
                                .caption
                                .as_ref()
                                .is_none_or(|text| text.len() <= 65536)
                        })
                }),
                "First message is too large"
            );
            self.open_session_wizard(&update.destination)?;
            self.session_wizard.as_mut().unwrap().auto_bind = true;
            self.initial_sessions.push(Initial {
                update: update.clone(),
                expires: Instant::now() + Duration::from_secs(900),
                confirmation: None,
            });
            return Ok(true);
        }
        if expired_here && !command {
            self.callback_refusal(
                update,
                "Session menu expired. Send a new message to start again.",
            );
            self.insist(&update.destination, "Session menu expired. Nothing was sent. Send a new message to start again, or use /session.")?;
            return Ok(true);
        }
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
            && update.document.is_none()
            && update.reply_document.is_none()
            && update.voice.is_none()
        {
            let wizard = self.session_wizard.take();
            self.initial_sessions
                .retain(|initial| initial.update.destination != update.destination);
            self.state.session_draft = None;
            self.save()?;
            if let Some(receipt) = wizard.and_then(|wizard| wizard.receipt) {
                self.active()?;
                let _ = self.effect()?.clear_keyboard(&update.destination, &receipt);
            }
            self.notice(
                &update.destination,
                "Session selection cancelled. Nothing was launched.",
            )?;
            return Ok(true);
        }
        if command {
            if update.photo.is_some()
                || update.document.is_some()
                || update.reply_document.is_some()
                || update.voice.is_some()
                || update.reply_to.is_some()
                || update.callback.is_some()
            {
                self.insist(
                    &update.destination,
                    "Send /session separately from media and replies.",
                )?;
            } else {
                self.open_session_wizard(&update.destination)?;
            }
            return Ok(true);
        }
        let Some(mut wizard) = self.session_wizard.take() else {
            self.callback_refusal(update, "Session menu expired. Use /session.");
            if receipt || active {
                self.insist(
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
            self.callback_refusal(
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
            // The token is this view's alone, on whichever copy of it arrived.
            if let Some(action) = callback.data.strip_prefix(&prefix) {
                match action {
                    "cancel" => cancel = true,
                    "back" => {
                        wizard.step = match wizard.step {
                            Step::Confirm if wizard.profiles_apply() => Step::Profiles(0),
                            Step::Confirm => Step::Providers,
                            Step::Profiles(_) => Step::Providers,
                            _ => Step::Projects(0),
                        };
                        changed = true;
                    }
                    "chat" if matches!(wizard.step, Step::Projects(_)) => {
                        wizard.project = Some(Project {
                            name: vendetta_protocol::CHATS.into(),
                            cwd: None,
                        });
                        wizard.step = Step::Providers;
                        changed = true;
                    }
                    "type" if matches!(wizard.step, Step::Projects(_)) => {
                        wizard.step = Step::Text;
                        changed = true;
                    }
                    "start" if matches!(wizard.step, Step::Confirm) => launch = true,
                    _ if matches!(wizard.step, Step::Providers)
                        && let Some(provider) = action
                            .strip_prefix("provider-")
                            .and_then(|id| wizard.providers.iter().find(|p| **p == id))
                            .cloned() =>
                    {
                        wizard.provider = provider;
                        wizard.profile = None;
                        wizard.step = if wizard.profiles_apply() {
                            Step::Profiles(0)
                        } else {
                            Step::Confirm
                        };
                        changed = true;
                    }
                    "default" if matches!(wizard.step, Step::Profiles(_)) => {
                        wizard.profile = None;
                        wizard.step = Step::Confirm;
                        changed = true;
                    }
                    _ => {
                        if let Some((kind, index)) = action.split_once('-')
                            && let Ok(index) = index.parse::<usize>()
                        {
                            match (kind, wizard.step) {
                                ("project", Step::Projects(page))
                                    if index / PAGE == page && index < wizard.projects.len() =>
                                {
                                    let mut project = wizard.projects[index].clone();
                                    match project.cwd.as_deref().map(directory) {
                                        Some(Ok(cwd)) => {
                                            project.cwd = Some(cwd);
                                            wizard.project = Some(project);
                                            wizard.step = Step::Providers;
                                            changed = true;
                                        }
                                        _ => self.callback_refusal(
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
                                    if index
                                        <= wizard
                                            .profiles
                                            .iter()
                                            .filter(|p| profile_for(p, &wizard.provider))
                                            .count()
                                            .saturating_sub(1)
                                            / PAGE =>
                                {
                                    wizard.step = Step::Profiles(index);
                                    changed = true;
                                }
                                ("profile", Step::Profiles(page))
                                    if wizard
                                        .profiles
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, p)| profile_for(p, &wizard.provider))
                                        .skip(page * PAGE)
                                        .take(PAGE)
                                        .any(|(i, _)| i == index) =>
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
                    "Starting separate native session."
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
                .is_none_or(|id| match &wizard.text_receipt {
                    Some(prompt) => prompt == id,
                    // Its send was not confirmed: a prompt known as no other is it.
                    None => !self.known_prompt(id),
                })
            && update.photo.is_none()
            && update.document.is_none()
            && update.reply_document.is_none()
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
                directory(Path::new(text))
                    .ok()
                    .filter(|cwd| {
                        !cwd.to_str()
                            .is_some_and(vendetta_protocol_rt::is_master_directory)
                    })
                    .map(|cwd| Project {
                        name: label(&cwd),
                        cwd: Some(cwd),
                    })
            } else if matches.len() == 1 {
                let mut project = matches[0].clone();
                project
                    .cwd
                    .as_deref()
                    .and_then(|cwd| directory(cwd).ok())
                    .map(|cwd| {
                        project.cwd = Some(cwd);
                        project
                    })
            } else {
                None
            };
            if let Some(project) = project {
                wizard.project = Some(project);
                wizard.step = Step::Providers;
                changed = true;
            } else {
                let stands = notices::Stands::Session(wizard.token.clone());
                self.insist_while(&update.destination, "Choose one unambiguous existing project name or an existing absolute directory. Nothing was sent to an agent.", stands)?;
            }
        } else {
            let stands = notices::Stands::Session(wizard.token.clone());
            self.insist_while(&update.destination, "Session selection is active. Use its buttons or Cancel; media and prompts are not sent to any agent.", stands)?;
        }
        if cancel {
            self.initial_sessions
                .retain(|initial| initial.update.destination != update.destination);
            self.state.session_draft = None;
            self.save()?;
            if let Some(receipt) = wizard.receipt {
                self.active()?;
                let _ = self.effect()?.clear_keyboard(&update.destination, &receipt);
            }
            self.notice(
                &update.destination,
                "Session selection cancelled. Nothing was launched.",
            )?;
            return Ok(true);
        }
        if launch {
            self.launch_session(wizard)?;
            return Ok(true);
        }
        if changed {
            wizard.expires = Instant::now() + MENU_IDLE_TIMEOUT;
        }
        self.session_wizard = Some(wizard);
        if changed {
            self.show_session_wizard()?;
        }
        Ok(true)
    }

    fn launch_session(&mut self, wizard: Wizard) -> Result<()> {
        self.state.session_launches.retain(|launch| {
            (launch.auto_bind && launch.destination.thread.is_none())
                || launch.completed.as_ref().is_none_or(|key| {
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
        let profiles_apply = wizard.profiles_apply();
        let project = wizard.project.context("Missing project")?;
        let cwd = project.cwd.as_deref().map(directory).transpose()?;
        let before = self
            .discover()?
            .into_iter()
            .map(|a| a.process_key)
            .collect();
        // Where profiles exist, even inheritance gets a launch token, so a
        // replacement process cannot be bound by placement or provider alone.
        // Other providers are bound by their fresh pane on the host's server.
        let profile = profiles_apply
            .then(
                || match wizard.profile.and_then(|i| wizard.profiles.get(i)) {
                    Some(profile) => serde_json::to_value(profile),
                    None => serde_json::to_value(vendetta_protocol::Profile {
                        name: "default".into(),
                        description: "Existing environment".into(),
                        provider: wizard.provider.clone(),
                        skills: None,
                        tools: None,
                        model: None,
                    }),
                },
            )
            .transpose()?;
        // The worker places it on its launch host.
        // A new chat names neither project nor folder: the worker makes one in Chats.
        let mut args = json!({"provider":wizard.provider.as_str()});
        if let Some(cwd) = &cwd {
            args["project"] = json!(project.name);
            args["cwd"] = json!(cwd);
        }
        if let Some(profile) = &profile {
            args["session_profile"] = profile.clone();
        }
        self.state.session_launches.push(Launch {
            destination: wizard.destination.clone(),
            provider: profile
                .is_none()
                .then(|| wizard.provider.as_str().to_owned()),
            profile,
            before,
            placement: None,
            launch_token: None,
            server_key: None,
            completed: None,
            auto_bind: wizard.auto_bind,
            initial_claimed: false,
        });
        self.state.session_draft = None;
        self.save()?;
        // The claim is durable before dispatch. Any error, including malformed receipts,
        // leaves an unknown outcome and must never lead to another create_agent call.
        let result = match self.call("create_agent", args) {
            // A sandbox refusal (session profiles never run in sandboxes)
            // reached nothing: the launch is forgotten, and the owner told why.
            Err(error) if super::sandboxes::refused(&error).is_some() => {
                self.state.session_launches.pop();
                self.save()?;
                return self.insist(
                    &wizard.destination,
                    &format!("Nothing was launched. {error}"),
                );
            }
            result => result?,
        };
        let field = |key: &str| -> Result<String> {
            let s = result[key].as_str().context("Missing launch placement")?;
            ensure!(bounded(s, 128), "Invalid launch placement");
            Ok(s.to_owned())
        };
        let placement = [field("tmux_session_id")?, field("window")?, field("pane")?];
        let launch_token = match &self.state.session_launches.last().unwrap().profile {
            Some(_) => Some(field("launch_token")?),
            None => None,
        };
        let server_key = result["server_key"]
            .as_str()
            .filter(|s| bounded(s, 4096))
            .context("Missing launch server identity")?
            .to_owned();
        ensure!(
            result["provider"] == wizard.provider.as_str()
                && result["target"]
                    == format!("{}:{}.{}", placement[0], placement[1], placement[2]),
            "Launch placement mismatch"
        );
        self.state.session_launches.last_mut().unwrap().placement = Some(placement);
        self.state.session_launches.last_mut().unwrap().launch_token = launch_token;
        self.state.session_launches.last_mut().unwrap().server_key = Some(server_key);
        self.save()?;
        self.notice(&wizard.destination, if self.state.session_launches.last().unwrap().auto_bind {
            "Native launch requested. This topic will bind only after exact session identification. Your first message has not been sent; Yes/No will appear after binding. Setup or trust questions require manual approval in the terminal."
        } else {
            "Native launch requested. A separate topic will appear only after exact session identification. No prompt was sent; inspect the terminal for any setup or trust questions."
        })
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
            let Some(server) = &launch.server_key else {
                // Uncertain receipts cannot identify a process safely.
                continue;
            };
            let token = launch.launch_token.clone();
            let matches: Vec<_> = agents
                .iter()
                .filter(|a| launch.matches_agent(a) && !a.session_id.is_empty())
                .collect();
            let [agent] = matches.as_slice() else {
                continue;
            };
            if !unique(agents, agent)
                || agent.question_pending
                || !matches!(
                    agent.state,
                    AgentState::Idle | AgentState::Input | AgentState::Running
                )
            {
                continue;
            }
            let server = server.clone();
            let profile = launch.profile.clone();
            let checked = self.call(
                "read_agent",
                json!({"id":agent.id,"lines":1,"check_input":true}),
            );
            if !checked.is_ok_and(|value| {
                value["id"] == agent.id
                    && value["untrusted"] == true
                    && value["input_ready"] == true
                    && value["input_blocked_reason"].is_null()
            }) {
                continue;
            }
            let fresh = self.discover()?;
            let mut matching = fresh
                .iter()
                .filter(|candidate| self.state.session_launches[index].matches_agent(candidate));
            let Some(current) = matching.next() else {
                continue;
            };
            if matching.next().is_some()
                || !unique(&fresh, current)
                || current.id != agent.id
                || current.process_key != agent.process_key
                || current.conversation_key != agent.conversation_key
                || current.session_id != agent.session_id
                || current.question_pending
                || !matches!(
                    current.state,
                    AgentState::Idle | AgentState::Input | AgentState::Running
                )
            {
                continue;
            }
            if let Some(profile) = profile {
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

    pub(super) fn session_destination(&self, agent: &Agent) -> Option<Destination> {
        self.state
            .session_launches
            .iter()
            .find(|launch| {
                launch.auto_bind
                    && launch.completed.as_deref() == Some(agent.conversation_key.as_str())
                    && launch.matches_agent(agent)
            })
            .map(|launch| launch.destination.clone())
    }

    pub(super) fn offer_initial_sessions(&mut self, agents: &[Agent]) -> Result<()> {
        while let Some(index) = self
            .initial_sessions
            .iter()
            .position(|initial| initial.expires <= Instant::now())
        {
            let initial = self.initial_sessions.remove(index);
            self.insist(&initial.update.destination, "Your retained first message expired. It will not be submitted. Finish session selection or send a new prompt after binding.")?;
        }
        for index in 0..self.state.session_launches.len() {
            let launch = &self.state.session_launches[index];
            // Asked, and that not confirmed: the same question once more.
            let again = self.initial_sessions.iter().any(|initial| {
                let asked = initial.confirmation.as_ref();
                initial.update.destination == launch.destination
                    && asked.is_some_and(|(token, receipt, _)| {
                        receipt.is_none() && !self.just_asked(notices::Ask::Session, token)
                    })
            });
            if !launch.auto_bind || launch.initial_claimed && !again {
                continue;
            }
            let Some(agent) = agents.iter().find(|agent| {
                launch.completed.as_deref() == Some(agent.conversation_key.as_str())
                    && launch.matches_agent(agent)
                    && unique(agents, agent)
            }) else {
                continue;
            };
            let destination = launch.destination.clone();
            if !self.state.topics.iter().any(|topic| {
                topic.conversation_key == agent.conversation_key
                    && topic.process_key == agent.process_key
                    && topic.destination.as_ref() == Some(&destination)
                    && topic.pending.is_none()
                    && !topic.deleted
                    && !topic.superseded
            }) {
                continue;
            }
            // Claimed before display: only one question, by its token, is ever asked.
            self.state.session_launches[index].initial_claimed = true;
            self.save()?;
            let Some(initial_index) = self.initial_sessions.iter().position(|initial| {
                initial.update.destination == destination && initial.expires > Instant::now()
            }) else {
                self.insist(&destination, "Your first message expired or was lost on restart. Nothing was sent. Send a new prompt here.")?;
                continue;
            };
            let token = match self.initial_sessions[initial_index].confirmation.take() {
                Some((token, ..)) => token,
                None => nonce()?,
            };
            let mut parts = self.transport.render("Use your first message as the initial prompt? Yes submits its text, photo, file or voice and any replied-to media to this exact new agent. No sends nothing.", Format::Plain)?;
            ensure!(parts.len() == 1, "Initial prompt confirmation unavailable");
            parts[0].payload["reply_markup"] = json!({"inline_keyboard":[[
                {"text":"Yes","callback_data":format!("i:{token}:yes")},
                {"text":"No","callback_data":format!("i:{token}:no")}
            ]]});
            let receipt = self.say_tracked(&destination, 0, &parts[0])?;
            self.asked(notices::Ask::Session, &token, receipt.is_some());
            if let Some(id) = &receipt {
                self.state.session_receipts.push(Receipt {
                    destination,
                    id: id.clone(),
                });
                self.state.retire_session_receipts();
                self.save()?;
            }
            self.initial_sessions[initial_index].confirmation =
                Some((token, receipt, agent.clone()));
        }
        Ok(())
    }

    fn initial_session_update(&mut self, update: &Incoming) -> Result<bool> {
        let Some(callback) = update
            .callback
            .as_ref()
            .filter(|callback| callback.data.starts_with("i:"))
        else {
            return Ok(false);
        };
        if !update.authorized {
            return Ok(true);
        }
        let Some(index) = self.initial_sessions.iter().position(|initial| {
            initial.update.destination == update.destination
                && initial.confirmation.as_ref().is_some_and(|(token, ..)| {
                    callback.data == format!("i:{token}:yes")
                        || callback.data == format!("i:{token}:no")
                })
        }) else {
            self.callback_refusal(
                update,
                "First-message confirmation expired or invalid. This click sent nothing.",
            );
            return Ok(true);
        };
        let initial = self.initial_sessions.remove(index);
        if initial.expires <= Instant::now() {
            self.callback_refusal(update, "First message expired. Nothing was sent.");
            self.insist(
                &update.destination,
                "Your first message expired. Nothing was sent. Send a new prompt here.",
            )?;
            return Ok(true);
        }
        if callback.data.ends_with(":no") {
            self.callback_refusal(update, "No prompt sent.");
            self.notice(
                &update.destination,
                "First message discarded. No prompt was sent.",
            )?;
            return Ok(true);
        }
        let (_, _, agent) = initial.confirmation.unwrap();
        self.callback_notice(
            update,
            "Submitting the first message only to the confirmed agent.",
        );
        // Consume memory before entering guarded dispatch. Unknown outcomes never replay.
        let result = self.handle_input(&initial.update, Some(&agent));
        if let Err(error) = &result {
            delivery_event(DeliveryEvent::HandlerFailed, &initial.update, Some(error));
            self.insist(&update.destination, "First-message submission failed or its outcome is uncertain. It will not be replayed; inspect the agent before sending another prompt.")?;
        } else {
            delivery_event(DeliveryEvent::Handled, &initial.update, None);
        }
        result?;
        Ok(true)
    }
}

impl Launch {
    fn matches_agent(&self, agent: &Agent) -> bool {
        let (Some(placement), Some(server)) = (&self.placement, &self.server_key) else {
            return false;
        };
        // A profiled launch is bound by its token too.
        let provider = match &self.profile {
            Some(profile) => {
                if self.launch_token.is_none() {
                    return false;
                }
                profile.get("provider").and_then(Value::as_str)
            }
            None => self.provider.as_deref(),
        };
        provider.is_some_and(|provider| agent.provider == provider)
            // A launch's placement is a host pane, which no sandbox agent has.
            && agent.sandbox.is_none()
            && agent.tmux_session_id == placement[0]
            && agent.window == placement[1]
            && agent.pane == placement[2]
            && (self.profile.is_none() || agent.launch_token == self.launch_token)
            && agent.server_key.as_ref() == Some(server)
            && !self.before.contains(&agent.process_key)
    }
}

impl State {
    /// A root chat's completed launch at `destination` follows its topic from
    /// key `old` to `new`, so the binding still holds.
    pub(super) fn rekey_launch(&mut self, destination: &Destination, old: &str, new: &str) {
        for launch in &mut self.session_launches {
            if launch.destination == *destination && launch.completed.as_deref() == Some(old) {
                launch.completed = Some(new.to_owned());
            }
        }
    }

    pub(super) fn root_session_binding(&self, destination: &Destination, key: &str) -> bool {
        self.session_launches.iter().any(|launch| {
            launch.auto_bind
                && launch.destination == *destination
                && launch.completed.as_deref() == Some(key)
        })
    }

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
                    && (launch.launch_token.is_none() || launch.server_key.is_some())
                    && launch.profile.is_some() != launch.provider.is_some()
                    && launch
                        .completed
                        .as_ref()
                        .is_none_or(|key| bounded(key, 4096)),
                "Invalid session launch identity"
            );
            let Some(profile) = &launch.profile else {
                continue;
            };
            ensure!(profile.is_object(), "Invalid session launch profile");
            // A completed launch's profile was bound when it launched and is
            // never sent again; only a pending one must still be a profile
            // the worker takes. A finished record written under an earlier
            // profile form must not make the whole checkpoint unloadable.
            if launch.completed.is_none() {
                let profile: vendetta_protocol::Profile =
                    serde_json::from_value(profile.clone())
                        .context("Invalid pending session launch profile")?;
                profile.validate()?;
            }
        }
        Ok(())
    }
}
