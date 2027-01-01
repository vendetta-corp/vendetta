//! Launch dialog builders, place/checkout resolution, provider/login/model settlement, and field list.

use super::*;

impl Dialog {
    pub fn new(project: String, cwd: String, profiles: Vec<Profile>) -> Self {
        Self {
            picked: crate::launch_options::default_provider(),
            seeded: String::new(),
            provider: crate::launch_options::default_provider(),
            project,
            cwd,
            profiles,
            profile: 0,
            model: String::new(),
            effort: String::new(),
            team_model: String::new(),
            team_effort: String::new(),
            login: None,
            headless: None,
            field: 0,
            reviewed: None,
            dispatched: false,
            window: false,
            terminal: None,
            server: String::new(),
            manager: false,
            members: Vec::new(),
            task: String::new(),
            first: false,
            receiver: None,
            making: Arc::default(),
            open: Arc::default(),
            error: String::new(),
            warning: String::new(),
            started_on: None,
            opens_chat: false,
            offers_group: false,
            group: false,
            shared: None,
            projects: Vec::new(),
            runs: Vec::new(),
            run_workers: Vec::new(),
            place: None,
            run_name: String::new(),
            gone: None,
            sandbox_gone: false,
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

    /// The sandbox project of this worker's the launch starts in: one named
    /// as the Project that no record lists, whose places say so themselves.
    pub(super) fn sandbox(&self) -> Option<&crate::sandboxes_ui::Project> {
        if self.window || self.shared.is_some() || self.record().is_some() {
            return None;
        }
        self.sandbox_here(self.project.trim())
    }

    /// This worker's sandbox `name`.
    pub(super) fn sandbox_here(&self, name: &str) -> Option<&crate::sandboxes_ui::Project> {
        own_sandbox(&self.sandboxes, name)
    }

    /// The computer a sandbox place is on, by name; none for this one.
    pub(super) fn computer(&self, place: &ProjectPlace) -> Option<String> {
        place
            .on
            .clone()
            .or_else(|| self.sandbox_here(&place.place)?.on_host.clone())
    }

    /// What the review says the launch does, before `confirm` confirms it.
    pub(super) fn review(&self, provider: &str, confirm: &str) -> String {
        // Where it starts: the place picked, a sandbox project's sandbox
        // (here or on a host, which the project's Agents window shows), or
        // the project's Agents window here.
        let (place, shown) = self.whereabouts();
        // The kit says whether a run is made first or joined.
        let confirm = match self.run_note() {
            Some(note) => format!("{note}. {confirm}"),
            None => confirm.to_owned(),
        };
        let shown = if shown {
            ", shown in the project's Agents window"
        } else {
            ""
        };
        let headless = self.form().headless.is_some_and(|c| c.headless);
        if self.manager {
            let members = match self.members.len() {
                0 => String::new(),
                1 => " of 1 agent".to_owned(),
                count => format!(" of {count} agents"),
            };
            let brief =
                "then sends it its brief: the manager instructions, its team, and your request";
            return match place {
                Some(place) if headless => format!(
                    "Starts {provider} headless in {place} as a manager{members}{shown}, {brief}. {confirm} confirms."
                ),
                Some(place) => format!(
                    "Starts {provider} in {place} as a manager{members}{shown}, {brief}. {confirm} confirms."
                ),
                None if headless => format!(
                    "Starts {provider} headless (without a terminal) as a manager{members}, {brief}. {confirm} confirms."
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
            Some(place) if headless => {
                format!("Starts {provider} headless in {place}{shown}{first}. {confirm} confirms.")
            }
            Some(place) => {
                format!("Starts {provider} in {place}{shown}{first}. {confirm} confirms.")
            }
            None if headless => {
                format!(
                    "Starts {provider} headless (without a terminal){first}. {confirm} confirms."
                )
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

    /// What the kit says a start on the new run picked does first.
    pub(super) fn run_note(&self) -> Option<String> {
        let form = self.form();
        form.run.is_some().then_some(form.note)
    }

    /// Where the launch starts other than here, in words, and whether that
    /// is a sandbox the project's Agents window shows.
    pub(super) fn whereabouts(&self) -> (Option<String>, bool) {
        if self.window {
            return (None, false);
        }
        if let Some(shared) = &self.shared {
            return (Some(format!("{}'s sandbox", shared.by)), false);
        }
        if let Some((_, choice)) = self.elsewhere() {
            let sandbox = choice.kind == Some(PlaceKind::Sandbox);
            // The host's window shows this worker's sandboxes only.
            let shown = sandbox && choice.on.is_none();
            let on = match self.computer(&choice) {
                Some(on) => format!("the host {on}"),
                None => "this host".to_owned(),
            };
            if launch::is_new_run(&choice) {
                let named = launch::typed_run(&choice.place, &self.run_name);
                return (
                    Some(named.unwrap_or_else(|| "a run of its own".into())),
                    false,
                );
            }
            let place = &choice.place;
            let words = match (sandbox, choice.checkout.is_some()) {
                (true, true) => {
                    let name = place.rsplit('/').next().unwrap_or(place);
                    format!("its checkout in the sandbox {name} on {on}")
                }
                (true, false) => format!("a new sandbox on {on}, made first"),
                _ if place == AUTO && choice.reason.is_some() => "this computer".into(),
                _ if place == AUTO => "the next of your computers".into(),
                (false, true) => format!("its checkout on {place}"),
                (false, false) if place == HOST => "a new clone here, made first".into(),
                (false, false) => format!("a new clone on {place}, made first"),
            };
            return (Some(words), shown);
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

    /// With the kinds of run those places make, and the workers that are runs.
    pub fn with_runs(mut self, runs: Vec<RunWords>, workers: Vec<String>) -> Self {
        (self.runs, self.run_workers) = (runs, workers);
        self
    }

    /// Takes the lists as the worker gives them now. What the dialog starts in
    /// stays: a renamed project by its new name, and one no longer listed, or
    /// a place of it, as it was, starting nothing. A review whose start
    /// changed goes back to the form.
    pub fn relist(
        &mut self,
        projects: &[ListedProject],
        sandboxes: Option<&[crate::sandboxes_ui::Project]>,
        (runs, run_workers): (Vec<RunWords>, Vec<String>),
    ) {
        // The worker always lists Chats: none is not read yet.
        let projects = Some(projects).filter(|projects| !projects.is_empty());
        if self.dispatched
            || self.window
            || self.shared.is_some()
            || (projects.is_none_or(|projects| projects == self.projects)
                && sandboxes.is_none_or(|sandboxes| sandboxes == self.sandboxes)
                && (&runs, &run_workers) == (&self.runs, &self.run_workers))
        {
            return;
        }
        let input = self.input();
        let record = self.record().cloned();
        let sandbox = self.sandbox().cloned();
        (self.runs, self.run_workers) = (runs, run_workers);
        if let Some(projects) = projects {
            self.projects = projects.to_vec();
        }
        if let Some(sandboxes) = sandboxes {
            self.sandboxes = sandboxes.to_vec();
            self.sandbox_gone = false;
        }
        self.gone = None;
        if let Some(record) = record {
            let named = self.project.trim() == record.record.name;
            match self
                .projects
                .iter()
                .find(|listed| listed.record.id == record.record.id && !listed.places.is_empty())
            {
                Some(listed) if named => self.project = listed.record.name.clone(),
                Some(_) => {}
                None => self.gone = Some(record),
            }
        } else if let Some(sandbox) = sandbox
            && self.record().is_none()
            && self.sandbox().is_none()
        {
            self.sandboxes.push(sandbox);
            self.sandbox_gone = true;
        }
        if self.sandbox_gone && self.record().is_some() {
            self.sandboxes.pop();
            self.sandbox_gone = false;
        }
        if let Some(picked) = &mut self.place
            && let Some(choice) = self
                .projects
                .iter()
                .filter(|listed| listed.record.id == picked.project)
                .flat_map(|listed| &listed.places)
                .find(|choice| choice.place == picked.seen.place)
        {
            picked.seen = choice.clone().wire();
        }
        if self.members.is_empty() {
            self.move_to_main_checkout();
        }
        self.settle();
        self.hold(input);
        self.recheck();
    }

    /// Why the sharer's project takes no agent now; none once it does again.
    pub fn sharer_gone(&mut self, gone: Option<ShareGone>) {
        if !self.dispatched
            && let Some(shared) = &mut self.shared
            && std::mem::replace(&mut shared.gone, gone) != gone
        {
            self.recheck();
        }
    }

    pub(super) fn confirming(&self) -> bool {
        self.reviewed.is_some()
    }

    /// Something other than the owner's keys may have changed the start: one
    /// reviewed goes back to the form unless it is still the same, and a
    /// refusal shown is said as it is now.
    pub(super) fn recheck(&mut self) {
        if self.dispatched {
            return;
        }
        let refused = |now: anyhow::Result<_>| now.err().map(|error| error.to_string());
        match self.reviewed.take() {
            Some(reviewed) => {
                let now = self.arguments();
                if now.as_ref().is_ok_and(|now| *now == reviewed) {
                    self.reviewed = Some(reviewed);
                } else {
                    self.error = refused(now).unwrap_or_else(|| CHANGED.into());
                }
            }
            None if self.error.is_empty() => {}
            None => match refused(self.arguments()) {
                Some(refused) => self.error = refused,
                None if self.error == CHANGED => {}
                None => self.error.clear(),
            },
        }
    }

    /// The other person's project it starts in: their name, and its own.
    pub fn sharer(&self) -> Option<(&str, &str)> {
        let shared = self.shared.as_ref()?;
        Some((&shared.person, &shared.project))
    }

    /// Whether the project it starts in went away with the dialog open.
    pub(super) fn project_gone(&self) -> bool {
        self.gone.is_some()
            || self.sandbox_gone
            || self
                .shared
                .as_ref()
                .is_some_and(|shared| shared.gone.is_some())
    }

    /// `input`, the Project or Folder, was typed: another project, its own
    /// places. The Folder names one only with no Project.
    pub(super) fn retarget(&mut self, input: Input) {
        if input == Input::Project || self.project.trim().is_empty() {
            self.gone = None;
            if std::mem::take(&mut self.sandbox_gone) {
                self.sandboxes.pop();
            }
        }
        self.headless = None;
        self.settle();
    }

    /// Keeps `input` focused as rows before it come and go.
    pub(super) fn hold(&mut self, input: Input) {
        if let Some(index) = self.inputs().iter().position(|known| *known == input) {
            self.field = index;
        }
    }

    /// The record it starts in: the one named as the Project, else the one
    /// whose checkout here holds the folder. Chats has no places to offer.
    pub(super) fn record(&self) -> Option<&ListedProject> {
        if self.gone.is_some() {
            return self.gone.as_ref();
        }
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
            // A chat has a place where there are several computers to start it on.
            .or_else(|| {
                let mut projects = self.projects.iter().filter(|_| self.chat());
                projects.find(|listed| listed.record.chats && listed.auto)
            })
    }

    /// The place picked, while its project is the one shown: another starts
    /// on its own default.
    fn picked_place(&self) -> Option<&PickedPlace> {
        let record = self.record()?;
        let picked = self.place.as_ref()?;
        (picked.project == record.record.id).then_some(picked)
    }

    /// The project it starts in, as the kit reads one.
    pub(super) fn launch_project(&self) -> LaunchProject {
        if let Some(shared) = &self.shared {
            return LaunchProject {
                name: shared.project.clone(),
                group: Some(shared.person.clone()),
                by: Some(shared.by.clone()),
                gone: shared.gone.is_some(),
                unshared: shared.gone == Some(ShareGone::Ended),
                ..LaunchProject::default()
            };
        }
        if let Some(record) = self.record() {
            // A kind goes with the last worker that makes it: the place picked
            // keeps its words.
            let lost = self
                .picked_place()
                .filter(|picked| !record.places.iter().any(|p| p.place == picked.seen.place));
            let runs = lost.map_or(&self.runs, |picked| &picked.runs);
            let mut project = launch_project(record, runs.clone());
            // A folder typed is here.
            if self.folder_edited && !self.cwd.trim().is_empty() {
                project.default_place = record.record.default_place.clone();
            }
            return LaunchProject {
                gone: self.gone.is_some(),
                ..project
            };
        }
        // A sandbox no record lists: its own place, by which rules read it.
        if let Some(sandbox) = self.sandbox() {
            return LaunchProject {
                name: sandbox.name.clone(),
                default_place: sandbox.name.clone(),
                places: vec![ProjectPlace {
                    place: sandbox.name.clone(),
                    kind: Some(PlaceKind::Sandbox),
                    on: sandbox.on_host.clone(),
                    os: String::new(),
                    tags: Vec::new(),
                    checkout: Some(sandbox.repo.clone()),
                    clonable: false,
                    refused: None,
                    reason: None,
                }],
                sandbox: true,
                gone: self.sandbox_gone,
                ..LaunchProject::default()
            };
        }
        LaunchProject {
            name: self.project.trim().to_owned(),
            cwd: self.cwd.trim().to_owned(),
            chats: self.chat(),
            ..LaunchProject::default()
        }
    }

    /// The kit's form with `provider` picked, the other picks those made for
    /// the provider shown. With `keep`, a denied pick stands, refusing the start.
    fn form_with(&self, provider: &str, keep: bool) -> KitNewAgent {
        crate::launch_options::form(&self.ask(provider, keep))
    }

    fn ask(&self, provider: &str, keep: bool) -> NewAgentAsk {
        let picked = |value: &str| Some(value.to_owned()).filter(|value| !value.is_empty());
        let pick = |model: &str, effort: &str| KitLaunchPick {
            model: picked(model),
            effort: picked(effort),
        };
        let picked = self.picked_place();
        NewAgentAsk {
            project: Some(on_hosts(self.launch_project(), &self.sandboxes)),
            place: picked.map(|picked| picked.seen.place.clone()),
            seen: picked.map(|picked| picked.seen.clone()),
            run_name: self.run_name.clone(),
            run_workers: self.run_workers.clone(),
            provider: provider.to_owned(),
            picked_for: self.provider.clone(),
            login: self.login,
            pick: pick(&self.model, &self.effort),
            team: pick(&self.team_model, &self.team_effort),
            manager: self.asks_team(),
            headless: (!self.window).then_some(self.headless).flatten(),
            keep,
            ..NewAgentAsk::default()
        }
    }

    /// The model the profile picked names, which an unpicked one leaves to it.
    pub(super) fn profile_model(&self) -> Option<String> {
        let profile = self.profiles().nth(self.profile.checked_sub(1)?)?;
        profile.model.clone().filter(|_| self.model.is_empty())
    }

    /// The form with what its profile starts it on, for the model and effort shown.
    pub(super) fn started(&self) -> KitNewAgent {
        let mut ask = self.ask(&self.provider, true);
        ask.pick.model = self.profile_model().or(ask.pick.model);
        crate::launch_options::form(&ask)
    }

    /// The form as picked: what it shows, refuses, and starts.
    pub(super) fn form(&self) -> KitNewAgent {
        self.form_with(&self.provider, true)
    }

    /// Takes `provider` with what the kit's form keeps of the other picks.
    fn take(&mut self, provider: &str, keep: bool) {
        let form = self.form_with(provider, keep);
        if !form.runs.is_empty() && form.runs != self.provider {
            self.provider = form.runs;
            self.profile = 0;
        }
        if form.login_dropped {
            self.login = None;
        }
        self.model = form.pick.model.unwrap_or_default();
        self.effort = form.pick.effort.unwrap_or_default();
        self.team_model = form.team.model.unwrap_or_default();
        self.team_effort = form.team.effort.unwrap_or_default();
        if !form.sandbox {
            self.picked = self.provider.clone();
        }
        if self.profile > self.profiles().count() {
            self.profile = 0;
        }
    }

    /// The place it starts on, and what that place offers: the one picked,
    /// refused once it is gone, never another in its stead.
    pub(super) fn place(&self) -> Option<(&ListedProject, ProjectPlace)> {
        let record = self.record()?;
        let picked = self.picked_place().map(|picked| &picked.seen);
        let project = self.launch_project();
        let shown = project.shown(picked.map(|place| place.place.as_str()), picked)?;
        Some((record, shown.into_owned()))
    }

    /// Whether it starts other than in a folder here: by the project's id, in
    /// its checkout on another place or a clone of it, or in a clone here
    /// when this host has no checkout and the folder, which the owner did not
    /// type, is not here (another worker's checkout).
    pub(super) fn elsewhere(&self) -> Option<(&ListedProject, ProjectPlace)> {
        self.place().filter(|(_, choice)| {
            choice.place != HOST
                || (choice.checkout.is_none()
                    && choice.clonable
                    && choice.refused.is_none()
                    && !self.folder_edited
                    && !std::path::Path::new(self.cwd.trim()).is_dir())
        })
    }

    /// Whether it starts in the folder on this host: in a terminal window,
    /// another worktree, or outside every checkout.
    pub(super) fn by_folder(&self) -> bool {
        if self.window {
            return true;
        }
        if self.shared.is_some() {
            return false;
        }
        match self.place() {
            // A chat has no folder before it starts.
            Some(_) if self.chat() => false,
            Some((_, choice)) if choice.place == HOST && self.other_checkout() => true,
            Some(_) => {
                self.elsewhere().is_none()
                    && !self.in_checkout_here()
                    && self.here_instead().is_none()
            }
            None => !self.chat() && self.sandbox().is_none(),
        }
    }

    /// The folder within its checkout here, which it starts in there too.
    pub(super) fn subdir(&self) -> Option<String> {
        let within = self
            .cwd
            .trim()
            .trim_end_matches('/')
            .strip_prefix(self.checkout_of_folder()?)?
            .trim_start_matches('/');
        (!within.is_empty()).then(|| within.to_owned())
    }

    /// Picks the next place, or the one before, in the kit's order.
    pub(super) fn cycle_place(&mut self, backwards: bool) {
        let Some(record) = self.record() else {
            return;
        };
        let current = self.place().map(|(_, choice)| choice.place);
        let project = self.launch_project();
        let views = project.views();
        // From one no longer listed, the first, or the last.
        let next = match views
            .iter()
            .position(|view| Some(&view.place) == current.as_ref())
        {
            Some(index) => cycled(index, views.len(), backwards),
            None if backwards => views.len() - 1,
            None => 0,
        };
        let id = record.record.id.clone();
        let mut places = project.places.into_iter();
        let seen = places.find(|place| place.place == views[next].place);
        self.place = seen.map(|seen| self.pick(id, seen));
    }

    fn pick(&self, project: String, seen: ProjectPlace) -> PickedPlace {
        PickedPlace {
            project,
            seen,
            runs: self.runs.clone(),
        }
    }

    /// Here, with a folder the owner did not type outside its checkout here
    /// (a sandbox's pane's, say): that checkout.
    pub(super) fn here_instead(&self) -> Option<String> {
        if self.folder_edited || self.in_checkout_here() {
            return None;
        }
        self.place()
            .filter(|(_, choice)| choice.place == HOST)
            .and_then(|(_, choice)| choice.checkout)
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
        self.move_to_main_checkout();
        self
    }

    fn move_to_main_checkout(&mut self) {
        if self.folder_edited {
            return;
        }
        let Some(record) = self.record() else {
            return;
        };
        let (Some(main), Some(from)) = (record.checkout_here(), self.checkout_of_folder()) else {
            return;
        };
        let main = main.trim_end_matches('/');
        if main == from {
            return;
        }
        let folder = self.cwd.trim().trim_end_matches('/');
        let within = folder[from.len()..].trim_start_matches('/');
        let moved = std::path::Path::new(main).join(within);
        self.cwd = if !within.is_empty() && moved.is_dir() {
            moved.display().to_string()
        } else {
            main.to_owned()
        };
    }

    /// Whether the folder is in a checkout here other than the one a launch
    /// by the project's id would take, and the owner typed it, or a new
    /// manager's first member runs there: it starts there, by folder.
    pub(super) fn other_checkout(&self) -> bool {
        (self.folder_edited || !self.members.is_empty())
            && self.checkout_of_folder().is_some_and(|from| {
                self.record()
                    .and_then(|record| record.checkout_here())
                    .is_some_and(|main| main.trim_end_matches('/') != from)
            })
    }

    /// Whether the folder is in the project's checkout here.
    pub(super) fn in_checkout_here(&self) -> bool {
        self.checkout_of_folder().is_some()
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

    /// Whether this launch starts a manager.
    pub fn manager(&self) -> bool {
        self.manager
    }

    /// The computer a launch started on, when it is another, whose panes are not here.
    pub fn started_on(&self) -> Option<&str> {
        self.started_on.as_deref()
    }

    /// Whether the launch happened with a warning the dialog still shows.
    pub fn warned(&self) -> bool {
        !self.warning.is_empty()
    }

    /// Opened before the worker listed its harnesses: follows the default
    /// as they come up, until the owner changes anything.
    pub fn adopt_default_provider(&mut self) {
        if !self.provisional || self.confirming() || self.dispatched {
            return;
        }
        let provider = crate::launch_options::default_provider();
        if !provider.is_empty() && provider != self.seeded {
            self.seed_provider(&provider);
        }
    }

    pub fn seed_provider(&mut self, provider: &str) {
        let input = self.input();
        let launchable = crate::harnesses::launchable();
        self.seeded = provider.to_owned();
        self.provider = if launchable.iter().any(|id| id == provider) {
            provider.to_owned()
        } else {
            cycled_provider(launchable, provider, false)
        };
        self.picked = self.provider.clone();
        self.profile = 0;
        self.model.clear();
        self.effort.clear();
        self.team_model.clear();
        self.team_effort.clear();
        self.login = None;
        self.settle_place();
        self.hold(input);
    }

    /// Opened, its project changed, or the options read again: a pick
    /// denied on the place now moves to the allowed default. Stepping onto
    /// a denied pick leaves it, grayed, to refuse at review.
    pub fn settle(&mut self) {
        if !self.dispatched && self.settled.as_ref() != Some(&self.settling()) {
            let input = self.input();
            self.settle_place();
            self.hold(input);
            self.recheck();
        }
    }

    fn settling(&self) -> (String, bool, u64, u64) {
        (
            self.placement_place(),
            self.form().sandbox,
            crate::launch_options::generation(),
            crate::harnesses::generation(),
        )
    }

    /// The place placement reads a start by: the place picked, a sandbox
    /// project's sandbox, else this host.
    pub(super) fn placement_place(&self) -> String {
        self.form()
            .place
            .map_or_else(|| HOST.to_owned(), |place| place.place)
    }

    /// The suggested models the picked login runs.
    pub(super) fn models(&self) -> Vec<LaunchModel> {
        let models = crate::launch_options::models(&self.provider);
        self.form()
            .models
            .into_iter()
            .filter_map(|index| models.get(index as usize).cloned())
            .collect()
    }

    /// Picks the next login on the row, or the one before; denied ones show,
    /// grayed, and refuse the launch.
    pub(super) fn cycle_login(&mut self, backwards: bool) {
        let logins = self.form().logins;
        if logins.is_empty() {
            return;
        }
        let index = logins.iter().position(|login| login.selected).unwrap_or(0);
        let next = cycled(index, logins.len(), backwards);
        self.login = crate::launch_options::pick(&logins[next]);
        self.take(&self.provider.clone(), true);
    }

    /// Opened, or its place changed: what the place denies gives way to what
    /// it allows, as the kit's form picks it.
    pub(super) fn settle_place(&mut self) {
        self.take(&self.picked.clone(), false);
        self.settled = Some(self.settling());
    }

    /// Switches to the next harness offered there, or the one before, denied
    /// ones too, keeping of the picks what it takes.
    pub(super) fn switch_provider(&mut self, backwards: bool) {
        let offered = self
            .form()
            .harnesses
            .into_iter()
            .map(|harness| harness.id)
            .filter(|id| !id.is_empty())
            .collect();
        let next = cycled_provider(offered, &self.provider, backwards);
        self.picked.clone_from(&next);
        self.headless = None;
        self.take(&next, true);
    }

    /// Toggles between Regular and Headless.
    pub(super) fn toggle_headless(&mut self) {
        let Some(choice) = self.form().headless else {
            return;
        };
        self.headless = Some(!choice.headless);
    }

    /// Whether the dialog asks for a new manager's team model and effort.
    pub(super) fn asks_team(&self) -> bool {
        self.manager && !self.window
    }

    /// The configured session profiles for the provider, when it takes them;
    /// a sandbox's agents take none.
    pub(super) fn profiles(&self) -> impl Iterator<Item = &Profile> {
        let takes = crate::harnesses::has(
            &self.provider,
            vendetta_protocol::Capability::SessionProfiles,
        ) && !self.form().sandbox;
        self.profiles
            .iter()
            .filter(move |p| takes && p.provider.as_str() == self.provider)
    }

    /// The fields shown: the type only when nothing was tagged, after the
    /// fields an ordinary launch has always had, and the request only for a
    /// manager.
    pub(super) fn inputs(&self) -> Vec<Input> {
        if self.group {
            return vec![Input::Type];
        }
        if self.shared.is_some() {
            let mut inputs = vec![Input::Provider, Input::Project];
            inputs.extend(runs_on(&self.started()));
            return inputs;
        }
        let started = self.started();
        let mut inputs = vec![Input::Provider];
        if !self.form().logins.is_empty() {
            inputs.push(Input::Login);
        }
        inputs.push(Input::Project);
        if self.record().is_some() {
            inputs.push(Input::Place);
            if self.form().run.is_some() {
                inputs.push(Input::RunName);
            }
        }
        inputs.extend([Input::Folder, Input::Profile]);
        inputs.extend(runs_on(&started));
        if !self.window && self.form().headless.is_some() {
            inputs.push(Input::Headless);
        }
        if self.members.is_empty() {
            inputs.push(Input::Type);
        }
        if self.asks_team() {
            if names_model(&started, &started.team, &started.team_default) {
                inputs.push(Input::TeamModel);
            }
            if !started.team_efforts.is_empty() {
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

/// Whether it has a model to show, or may have once the options are read: a
/// harness that lists none has not.
fn names_model(form: &KitNewAgent, pick: &KitLaunchPick, default: &KitStartDefault) -> bool {
    !form.settled || pick.model.is_some() || default.model.is_some()
}

/// The fields for what it runs on.
fn runs_on(form: &KitNewAgent) -> impl Iterator<Item = Input> {
    let model = names_model(form, &form.pick, &form.default).then_some(Input::Model);
    let effort = (!form.efforts.is_empty()).then_some(Input::Effort);
    model.into_iter().chain(effort)
}
