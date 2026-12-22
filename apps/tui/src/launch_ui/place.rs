//! Launch dialog builders, place/checkout resolution, provider/login/model settlement, and field list.

use super::*;

impl Dialog {
    pub fn new(project: String, cwd: String, profiles: Vec<Profile>) -> Self {
        Self {
            provider: crate::launch_options::default_provider(),
            project,
            cwd,
            profiles,
            profile: 0,
            model: String::new(),
            effort: 0,
            team_model: String::new(),
            team_effort: 0,
            login: None,
            field: 0,
            confirming: false,
            dispatched: false,
            window: false,
            terminal: None,
            server: String::new(),
            manager: false,
            members: Vec::new(),
            task: String::new(),
            first: false,
            receiver: None,
            cloning: Arc::default(),
            open: Arc::default(),
            error: String::new(),
            warning: String::new(),
            shared: None,
            projects: Vec::new(),
            place: None,
            folder_edited: false,
            provisional: true,
            sandboxes: Vec::new(),
            settled: None,
        }
    }

    /// The sandbox projects, whose agents start in their sandboxes.
    pub fn with_sandboxes(mut self, sandboxes: Vec<crate::sandboxes_ui::Project>) -> Self {
        self.sandboxes = sandboxes;
        self
    }

    /// The sandbox project the launch starts in, if it names one.
    pub(super) fn sandbox(&self) -> Option<&crate::sandboxes_ui::Project> {
        if self.window || self.shared.is_some() {
            return None;
        }
        let project = self.project.trim();
        self.sandboxes
            .iter()
            .find(|sandbox| sandbox.name == project)
    }

    /// What the review says the launch does, before `confirm` confirms it.
    pub(super) fn review(&self, provider: &str, confirm: &str) -> String {
        // Where it starts: the place picked, a sandbox project's sandbox
        // (here or on a host, which the project's Agents window shows), or
        // the project's Agents window here.
        let (place, shown) = self.whereabouts();
        let shown = if shown {
            ", shown in the project's Agents window"
        } else {
            ""
        };
        if self.manager {
            let members = match self.members.len() {
                0 => String::new(),
                1 => " of 1 agent".to_owned(),
                count => format!(" of {count} agents"),
            };
            let brief =
                "then sends it its brief: the manager instructions, its team, and your request";
            return match place {
                Some(place) => format!(
                    "Starts {provider} in {place} as a manager{members}{shown}, {brief}. {confirm} confirms."
                ),
                None => format!(
                    "Starts {provider} in the project's Agents window as a manager{members}, {brief}. {confirm} confirms."
                ),
            };
        }
        let first = if self.prompts() && !self.task.trim().is_empty() {
            ", then sends it your first message"
        } else {
            ""
        };
        match place {
            Some(place) => {
                format!("Starts {provider} in {place}{shown}{first}. {confirm} confirms.")
            }
            None => format!(
                "Starts {provider} in {}{first}. {confirm} confirms.",
                if self.window {
                    "a new terminal window"
                } else {
                    "the project's Agents window"
                },
            ),
        }
    }

    /// Where the launch starts other than here, in words, and whether that
    /// is a sandbox the project's Agents window shows.
    pub(super) fn whereabouts(&self) -> (Option<String>, bool) {
        if self.window {
            return (None, false);
        }
        if let Some((_, choice)) = self.elsewhere() {
            if makes_sandbox(choice) {
                return (Some(format!("a {}, made first", place_name(choice))), true);
            }
            let sandbox = self
                .sandboxes
                .iter()
                .find(|sandbox| sandbox.name == choice.place);
            let at = match sandbox {
                Some(sandbox) => format!("the place {}, {}", choice.place, sandbox.place()),
                None => choice.place.clone(),
            };
            let words = if choice.checkout.is_some() {
                format!("its checkout on {at}")
            } else {
                format!("a new clone on {at}, made first")
            };
            return (Some(words), sandbox.is_some());
        }
        match self.sandbox() {
            Some(sandbox) => (Some(sandbox.place()), true),
            None => (None, false),
        }
    }

    /// Offers the places of the records `list_projects` lists.
    pub fn with_projects(mut self, projects: Vec<ListedProject>) -> Self {
        self.projects = projects;
        self
    }

    /// The record it starts in: the one named as the Project, else the one
    /// whose checkout here holds the folder. Chats has no places to offer.
    pub(super) fn record(&self) -> Option<&ListedProject> {
        if self.window || self.shared.is_some() {
            return None;
        }
        let name = self.project.trim();
        let folder = self.cwd.trim().trim_end_matches('/');
        self.projects
            .iter()
            .filter(|listed| !listed.record.chats && !listed.places.is_empty())
            .find(|listed| !name.is_empty() && listed.record.name == name)
            .or_else(|| {
                (name.is_empty() && !folder.is_empty()).then_some(())?;
                self.projects.iter().find(|listed| {
                    !listed.record.chats
                        && !listed.places.is_empty()
                        && listed
                            .record
                            .checkouts
                            .iter()
                            .any(|checkout| checkout.own_host() && inside(folder, &checkout.path))
                })
            })
    }

    /// The place it starts on, and what that place offers.
    pub(super) fn place(&self) -> Option<(&ListedProject, &PlaceChoice)> {
        let record = self.record()?;
        // A place picked for another project gives way to this one's default,
        // and a default its places do not list to the first, as the apps.
        let find = |place: &str| record.places.iter().find(|choice| choice.place == place);
        let choice = self
            .place
            .as_deref()
            .and_then(find)
            .or_else(|| find(&record.record.default_place))
            .or_else(|| record.places.first())?;
        Some((record, choice))
    }

    /// Whether it starts other than in a folder here: by the project's id, in
    /// its checkout on another place or a clone of it, or in a clone here
    /// when this host has no checkout and the folder, which the owner did not
    /// type, is not here (another worker's checkout).
    pub(super) fn elsewhere(&self) -> Option<(&ListedProject, &PlaceChoice)> {
        self.place().filter(|(_, choice)| {
            choice.place != HOST
                || (choice.checkout.is_none()
                    && choice.clonable
                    && choice.reason.is_none()
                    && !self.folder_edited
                    && !std::path::Path::new(self.cwd.trim()).is_dir())
        })
    }

    /// The folder within its checkout here, which it starts in there too.
    pub(super) fn subdir(&self) -> Option<String> {
        let record = self.record()?;
        let folder = self.cwd.trim().trim_end_matches('/');
        record
            .record
            .checkouts
            .iter()
            .filter(|checkout| checkout.own_host())
            .find_map(|checkout| {
                folder
                    .strip_prefix(checkout.path.trim_end_matches('/'))?
                    .strip_prefix('/')
                    .filter(|rest| !rest.is_empty())
                    .map(str::to_owned)
            })
    }

    /// Picks the next place, or the one before.
    pub(super) fn cycle_place(&mut self, backwards: bool) {
        let Some(record) = self.record() else {
            return;
        };
        let places: Vec<String> = record.places.iter().map(|c| c.place.clone()).collect();
        let current = self.place().map(|(_, choice)| choice.place.clone());
        let index = current
            .and_then(|current| places.iter().position(|place| *place == current))
            .unwrap_or(0);
        let next = cycled(index, places.len(), backwards);
        let default = record.record.default_place.clone();
        self.place = places.get(next).filter(|place| **place != default).cloned();
    }

    /// Here, with a folder the owner did not type outside its checkout here
    /// (a sandbox's pane's, say): that checkout.
    pub(super) fn here_instead(&self) -> Option<String> {
        if self.folder_edited || self.in_checkout_here() {
            return None;
        }
        self.place()
            .filter(|(_, choice)| choice.place == HOST)
            .and_then(|(_, choice)| choice.checkout.clone())
    }

    /// The checkout here that holds the folder, the innermost of several.
    pub(super) fn checkout_of_folder(&self) -> Option<&str> {
        let folder = self.cwd.trim().trim_end_matches('/');
        self.record()?
            .record
            .checkouts
            .iter()
            .filter(|checkout| checkout.own_host() && inside(folder, &checkout.path))
            .map(|checkout| checkout.path.trim_end_matches('/'))
            .max_by_key(|path| path.len())
    }

    /// A folder the owner did not type, in another of the project's
    /// checkouts here (a worktree an agent runs in): the checkout a start
    /// here takes, as the worker picks it, at the same folder within it
    /// when it has that folder.
    pub fn at_main_checkout(mut self) -> Self {
        if self.folder_edited {
            return self;
        }
        let Some(record) = self.record() else {
            return self;
        };
        let (Some(main), Some(from)) = (record.checkout_here(), self.checkout_of_folder()) else {
            return self;
        };
        let main = main.trim_end_matches('/');
        if main == from {
            return self;
        }
        let folder = self.cwd.trim().trim_end_matches('/');
        let within = folder[from.len()..].trim_start_matches('/');
        let moved = std::path::Path::new(main).join(within);
        self.cwd = if !within.is_empty() && moved.is_dir() {
            moved.display().to_string()
        } else {
            main.to_owned()
        };
        self
    }

    /// Whether the owner typed a folder in a checkout here other than the
    /// one a launch by the project's id would take: it starts there, by folder.
    pub(super) fn typed_other_checkout(&self) -> bool {
        self.folder_edited
            && self.checkout_of_folder().is_some_and(|from| {
                self.record()
                    .and_then(|record| record.checkout_here())
                    .is_some_and(|main| main.trim_end_matches('/') != from)
            })
    }

    /// Whether the folder is in the project's checkout here.
    pub(super) fn in_checkout_here(&self) -> bool {
        let folder = self.cwd.trim().trim_end_matches('/');
        self.record().is_some_and(|record| {
            record
                .record
                .checkouts
                .iter()
                .any(|checkout| checkout.own_host() && inside(folder, &checkout.path))
        })
    }

    /// Whether it starts a chat: in a host, with neither a project nor a
    /// folder, so the worker gives it a new folder in Chats.
    pub(super) fn chat(&self) -> bool {
        !self.window
            && self.shared.is_none()
            && self.project.trim().is_empty()
            && self.cwd.trim().is_empty()
    }

    /// Start in another person's shared project, in their sandbox: only the
    /// provider, model, and effort are this person's to choose.
    pub fn in_shared(mut self, shared: SharedProject) -> Self {
        self.shared = Some(shared);
        self
    }

    /// Launch in the terminal the chooser opened from.
    pub fn in_terminal(mut self, terminal: String) -> Self {
        self.terminal = Some(terminal);
        self
    }

    /// Open what starts in a sandbox through its attach pane on `server`.
    pub fn on_server(mut self, server: String) -> Self {
        self.server = server;
        self
    }

    /// Launch outside tmux; the project is then the git root of the cwd.
    pub fn in_window(mut self) -> Self {
        self.window = true;
        self
    }

    /// Start a manager of `members`, the tagged agents; the type is fixed.
    pub fn managing(mut self, members: Vec<Member>) -> Self {
        self.manager = true;
        self.members = members;
        self
    }

    /// Whether this launch starts a manager.
    /// Opened with a page's `draft` (`new_agent`): the first message,
    /// focused, starts as it, for the owner to finish. An agent in a
    /// terminal window or a shared project takes no first message here.
    pub fn with_draft(mut self, draft: String) -> Self {
        self.first = true;
        self.task = draft;
        if let Some(index) = self
            .inputs()
            .iter()
            .position(|input| *input == Input::Request)
        {
            self.field = index;
        }
        self
    }

    /// An ordinary agent's launch that sends its first message.
    pub(super) fn prompts(&self) -> bool {
        self.first && !self.manager && !self.window && self.shared.is_none()
    }

    pub fn manager(&self) -> bool {
        self.manager
    }

    /// Whether the launch happened with a warning the dialog still shows.
    pub fn warned(&self) -> bool {
        !self.warning.is_empty()
    }

    /// Opened before the worker listed its harnesses: follows the default
    /// as they come up, until the owner changes anything.
    pub fn adopt_default_provider(&mut self) {
        if !self.provisional || self.confirming || self.dispatched {
            return;
        }
        let provider = crate::launch_options::default_provider();
        if !provider.is_empty() && provider != self.provider {
            self.seed_provider(&provider);
        }
    }

    pub fn seed_provider(&mut self, provider: &str) {
        self.provider = if crate::harnesses::launchable()
            .iter()
            .any(|id| id == provider)
        {
            provider.to_owned()
        } else {
            cycled_provider(provider, false)
        };
        self.profile = 0;
        self.model.clear();
        self.effort = 0;
        self.team_model.clear();
        self.team_effort = 0;
        self.login = None;
        self.settle_place();
    }

    /// Opened, its project changed, or the options read again: a pick
    /// denied on the place now moves to the allowed default. Stepping onto
    /// a denied pick leaves it, grayed, to refuse at review.
    pub fn settle(&mut self) {
        if self.confirming || self.dispatched {
            return;
        }
        let key = (self.placement_place(), crate::launch_options::generation());
        if self.settled.as_ref() != Some(&key) {
            self.settle_place();
        }
    }

    pub(super) fn efforts(&self) -> Vec<String> {
        crate::harnesses::efforts(&self.provider)
    }

    /// The place placement reads a start by: the place picked, a sandbox
    /// project's sandbox, else this host.
    pub(super) fn placement_place(&self) -> String {
        if let Some((_, choice)) = self.place() {
            return choice.place.clone();
        }
        match self.sandbox() {
            Some(sandbox) => sandbox.placement_key(),
            None => HOST.to_owned(),
        }
    }

    /// Why the harness may not start on the place, when placement denies it.
    pub(super) fn harness_denied(&self) -> Option<String> {
        if self.shared.is_some() || self.provider.is_empty() {
            return None;
        }
        crate::launch_options::denied(&self.placement_place(), &self.provider)
    }

    /// The Login row: the harness's logins on the place. A sandbox's agents
    /// take what its Sharing grants, and a shared project's its sharer's.
    pub(super) fn login_row(&self) -> crate::launch_options::LoginRow {
        if self.sandbox().is_some() || self.shared.is_some() {
            return Default::default();
        }
        crate::launch_options::login_row(&self.placement_place(), &self.provider)
    }

    /// The login it runs on: as picked, else the place's default.
    pub(super) fn login(&self) -> Option<crate::launch_options::LoginChoice> {
        let row = self.login_row();
        let pick = self.login.or(row.default)?;
        row.logins.into_iter().find(|login| login.pick == pick)
    }

    /// The login whose models the Model list offers.
    pub(super) fn model_login(&self) -> Option<crate::launch_options::Pick> {
        self.login().map(|login| login.pick)
    }

    /// Picks the next login on the row, or the one before; denied ones show,
    /// grayed, and refuse the launch.
    pub(super) fn cycle_login(&mut self, backwards: bool) {
        let row = self.login_row();
        if row.logins.is_empty() {
            return;
        }
        let current = self.login().map(|login| login.pick);
        let index = current
            .and_then(|pick| row.logins.iter().position(|login| login.pick == pick))
            .unwrap_or(0);
        let next = cycled(index, row.logins.len(), backwards);
        self.login = Some(row.logins[next].pick);
        self.keep_models();
    }

    /// A suggested model not on the login now goes back to default.
    pub(super) fn keep_models(&mut self) {
        let models = crate::launch_options::models(&self.provider);
        let offered = crate::launch_options::models_on(&self.provider, self.model_login());
        for model in [&mut self.model, &mut self.team_model] {
            let suggested = models.iter().any(|known| known.id == *model);
            if suggested && !offered.iter().any(|known| known.id == *model) {
                model.clear();
            }
        }
    }

    /// After the place changed: a harness denied there gives way to the
    /// default, else the first allowed; a login denied there to the default.
    pub(super) fn settle_place(&mut self) {
        if self.harness_denied().is_some() {
            let place = self.placement_place();
            let allowed =
                |provider: &String| crate::launch_options::denied(&place, provider).is_none();
            let default = crate::launch_options::default_provider();
            let launchable = crate::harnesses::launchable();
            let next = launchable
                .iter()
                .find(|provider| **provider == default && allowed(provider))
                .or_else(|| launchable.iter().find(|provider| allowed(provider)))
                .cloned();
            if let Some(next) = next {
                self.move_to_provider(next);
            }
        }
        if self.login().is_some_and(|login| login.denied.is_some()) {
            self.login = None;
            let row = self.login_row();
            if self.login().is_some_and(|login| login.denied.is_some()) {
                self.login = row
                    .logins
                    .iter()
                    .find(|login| login.denied.is_none())
                    .map(|login| login.pick);
            }
        }
        self.keep_models();
        self.settled = Some((self.placement_place(), crate::launch_options::generation()));
    }

    /// Switches provider, keeping the efforts when the new one has them too.
    /// Models and logins are each provider's own, so they go back to default.
    pub(super) fn switch_provider(&mut self, backwards: bool) {
        let next = cycled_provider(&self.provider, backwards);
        self.move_to_provider(next);
    }

    pub(super) fn move_to_provider(&mut self, new: String) {
        let old = std::mem::replace(&mut self.provider, new);
        let new = &self.provider;
        self.profile = 0;
        self.model.clear();
        self.team_model.clear();
        self.login = None;
        self.effort = effort_index(new, effort_name(&old, self.effort).as_deref());
        self.team_effort = effort_index(new, effort_name(&old, self.team_effort).as_deref());
    }

    /// Whether the dialog asks for a new manager's team model and effort.
    pub(super) fn asks_team(&self) -> bool {
        self.manager && !self.window
    }

    /// The configured session profiles for the provider, when it takes them.
    pub(super) fn profiles(&self) -> impl Iterator<Item = &Profile> {
        let takes = crate::harnesses::has(
            &self.provider,
            vendetta_protocol::Capability::SessionProfiles,
        );
        self.profiles
            .iter()
            .filter(move |p| takes && p.provider.as_str() == self.provider)
    }

    /// The fields shown: the type only when nothing was tagged, after the
    /// fields an ordinary launch has always had, and the request only for a
    /// manager.
    pub(super) fn inputs(&self) -> Vec<Input> {
        if self.shared.is_some() {
            let mut inputs = vec![Input::Provider, Input::Project, Input::Model];
            if !self.efforts().is_empty() {
                inputs.push(Input::Effort);
            }
            return inputs;
        }
        let mut inputs = vec![Input::Provider];
        if !self.login_row().logins.is_empty() {
            inputs.push(Input::Login);
        }
        inputs.push(Input::Project);
        if self.record().is_some() {
            inputs.push(Input::Place);
        }
        inputs.extend([Input::Folder, Input::Profile, Input::Model]);
        if !self.efforts().is_empty() {
            inputs.push(Input::Effort);
        }
        if self.members.is_empty() {
            inputs.push(Input::Type);
        }
        if self.asks_team() {
            inputs.push(Input::TeamModel);
            if !self.efforts().is_empty() {
                inputs.push(Input::TeamEffort);
            }
        }
        if self.manager || self.prompts() {
            inputs.push(Input::Request);
        }
        inputs
    }

    pub(super) fn input(&self) -> Input {
        let inputs = self.inputs();
        inputs[self.field.min(inputs.len() - 1)]
    }
}
