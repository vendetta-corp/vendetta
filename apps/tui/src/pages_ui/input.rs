//! Keyboard and mouse input handling, search/filter controls, and page navigation for `Screen`.
use super::{
    Asking, BACK, Entry, Filtering, LOCAL, MENU, Nav, Outcome, Prompt, Screen, actions::chat_agent,
    forward, links,
};
use crate::{
    dialog,
    keys::{Action, Keys},
    plugin_page::{self, Act, Direction, On, Route, View},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::prelude::Position;
use serde_json::{Value, json};
use vendetta_protocol::secrets::Scope;
use vendetta_ui_common::icons::IconSet;

impl Screen {
    /// The text of the multiline field Enter asked to edit, once.
    pub(crate) fn take_edit(&mut self) -> Option<String> {
        if !std::mem::take(&mut self.edit_wanted) {
            return None;
        }
        let asking = self.asking.as_ref()?;
        let field = asking.ask.fields.get(asking.typing?)?;
        field.multiline.then(|| field.value.clone())
    }

    /// What came back from the owner's editor for the field being typed
    /// into: its new text, line ends made `\n`; one over the field's bound,
    /// or an editor that failed, leaves it as it was and says so.
    pub(crate) fn edited(&mut self, edited: anyhow::Result<Option<String>>) {
        let Some(asking) = self.asking.as_mut() else {
            return;
        };
        let Some(field) = asking.typing.and_then(|at| asking.ask.fields.get_mut(at)) else {
            return;
        };
        match edited {
            Ok(Some(text)) => {
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                if vendetta_kit::ui::field_text(&text, true) {
                    field.value = text;
                } else {
                    self.status = Some((
                        format!(
                            "{} takes at most {} characters, one per line or tab; it is as it was.",
                            field.label,
                            vendetta_kit::ui::MULTILINE_MAX
                        ),
                        true,
                    ));
                }
            }
            Ok(None) => {
                self.status = Some((
                    "The editor quit with an error; the field is as it was.".into(),
                    true,
                ));
            }
            Err(error) => self.status = Some((format!("{error:#}"), true)),
        }
    }

    pub(crate) fn paste(&mut self, pasted: &str) {
        if let Some((_, typed)) = &mut self.typing_answer {
            // A pasted code: its first line, as typed.
            let line = pasted.lines().next().unwrap_or_default();
            if typed.len() + line.len() <= vendetta_protocol::secrets::MAX_VALUE {
                typed.push_str(line);
            }
            return;
        }
        if let Some(prompt) = self.prompt.as_mut().filter(|p| p.sending.is_none()) {
            prompt.text.push_str(&dialog::pasted_line(pasted));
        } else if let Some(forward) = &mut self.forward {
            forward.query.push_str(&dialog::pasted_line(pasted));
            forward.selected = 0;
        } else if let Some(view) = self.view.as_mut().filter(|view| view.searching) {
            let mut filter = view.filter.clone();
            filter.query.push_str(&dialog::pasted_line(pasted));
            self.set_filter(filter);
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent, keys: &Keys, icons: &IconSet) -> Outcome {
        self.status = None;
        self.stands_in = false;
        self.chat_key_label = keys.label(Action::OpenChat);
        // A key before the frame that shows the selection acts on it too.
        self.settle();
        let action = keys.page_action(key);
        if self.help {
            if matches!(action, Some(Action::Cancel | Action::Help | Action::Quit)) {
                self.help = false;
            }
            return Outcome::Stay;
        }
        if self.vault_menu.is_some() {
            self.vault_key(key, keys);
            return Outcome::Stay;
        }
        if self.typing_answer.is_some() {
            self.answer_key(key);
            return Outcome::Stay;
        }
        if self.asking.is_some() {
            self.ask_key(key, action);
            return Outcome::Stay;
        }
        if let Some(id) = self.always.clone() {
            match action {
                Some(Action::Confirm) => {
                    self.always = None;
                    let request = self.secrets.iter().find(|r| r.id == id).cloned();
                    if let Some(request) = request
                        && self.deciding.is_none()
                    {
                        self.send_decision(
                            request,
                            crate::secrets_ui::Choice::Allow(Scope::Always),
                        );
                    }
                }
                Some(Action::Cancel | Action::Quit) => self.always = None,
                _ => {}
            }
            return Outcome::Stay;
        }
        if self.allowing.is_some() {
            self.allowing_key(action);
            return Outcome::Stay;
        }
        if self.confirming.is_some() {
            self.confirming_key(action);
            return Outcome::Stay;
        }
        if let Some((_, on, node)) = &self.confirm {
            let (on, node) = (on.clone(), node.clone());
            match action {
                Some(Action::Confirm) => {
                    self.confirm = None;
                    let plugin = self.shown.as_ref().map(|shown| shown.plugin.clone());
                    if let Some(plugin) = plugin {
                        return self.follow(&plugin, on, &node, None);
                    }
                }
                Some(Action::Cancel | Action::Quit) => self.confirm = None,
                _ => {}
            }
            return Outcome::Stay;
        }
        if self.prompt.is_some() {
            self.prompt_key(key, action);
            return Outcome::Stay;
        }
        if let Some(forward) = &mut self.forward {
            match forward.key(key, action) {
                forward::Picked::Stay => {}
                forward::Picked::Cancel => self.forward = None,
                forward::Picked::Agent(agent) => {
                    let draft = self.forward.take().map(|forward| forward.draft);
                    self.prompt = Some(Prompt {
                        process_key: agent.process_key,
                        pid: agent.pid,
                        title: agent.title,
                        text: draft.unwrap_or_default(),
                        sending: None,
                    });
                }
            }
            return Outcome::Stay;
        }
        if self.composer.is_some() {
            self.composer_key(key, action);
            return Outcome::Stay;
        }
        if self.sending.is_some() {
            self.sending_key(key, action);
            return Outcome::Stay;
        }
        if self.picker.is_some() {
            self.picker_key(action);
            return Outcome::Stay;
        }
        if self.menu.is_some() {
            return self.menu_key(action);
        }
        if self.filtering.is_some() {
            self.filter_key_press(key, action);
            return Outcome::Stay;
        }
        if self.view.as_ref().is_some_and(|view| view.searching) {
            self.search_key(key, action);
            return Outcome::Stay;
        }
        // After `g`, a plugin page's letter, as in Chats, opens it.
        if std::mem::take(&mut self.going) {
            if let KeyCode::Char(c) = key.code
                && crate::keys::plain(&key)
            {
                match self.nav_letters().into_iter().find(|n| n.letter == c) {
                    Some(nav) => self.open_page(&nav.plugin, &nav.page),
                    None => self.status = Some((format!("No plugin page has {c}."), true)),
                }
            }
            return Outcome::Stay;
        }
        // A card's answers, by their number.
        if let KeyCode::Char(digit @ '1'..='9') = key.code
            && crate::keys::plain(&key)
            && action.is_none()
        {
            self.answer(usize::from(digit as u8 - b'1'));
            return Outcome::Stay;
        }
        match action {
            Some(Action::Cancel) => {
                if let Some(view) = &mut self.view
                    && view.marking.take().is_some()
                {
                    view.changed();
                    return Outcome::Stay;
                }
                if let Some(view) = &self.view
                    && !view.filter.query.is_empty()
                {
                    let mut filter = view.filter.clone();
                    filter.query.clear();
                    self.set_filter(filter);
                    return Outcome::Stay;
                }
                if self.go_back() {
                    return Outcome::Stay;
                }
                return Outcome::Close;
            }
            Some(Action::GoToPage) => {
                self.going = true;
                self.status = Some(("A plugin page's letter…".into(), false));
            }
            Some(Action::Mark) => self.mark(),
            Some(Action::SendMarks) => self.open_sending(),
            Some(Action::NextFile | Action::PreviousFile) => {
                if let Some(view) = &mut self.view {
                    view.next_file(action == Some(Action::NextFile));
                }
            }
            Some(Action::Quit | Action::Overview) => return Outcome::Close,
            Some(Action::Help) => self.help = true,
            Some(Action::Search) => {
                if let Some(view) = &mut self.view {
                    view.searching = true;
                }
            }
            Some(Action::Filter) => {
                if self
                    .view
                    .as_ref()
                    .is_some_and(|view| !view.facets().is_empty())
                {
                    self.filtering = Some(Filtering { selected: 0 });
                } else {
                    self.status = Some(("This page has no filters.".into(), true));
                }
            }
            Some(Action::NextProject | Action::PreviousProject) => {
                return self.next_nav(action == Some(Action::NextProject));
            }
            Some(Action::Switch) => match self.view.as_ref().and_then(View::switched) {
                Some(filter) => self.set_filter(filter),
                None => self.status = Some(("This page has no switch.".into(), true)),
            },
            Some(Action::ToggleBranch) => self.toggle_tree(icons),
            Some(Action::OpenChat) => match self.focus() {
                Some(focus) => self.node_chat(&focus),
                None => self.status = Some(("Select a row that names a chat.".into(), true)),
            },
            Some(Action::Actions) => self.open_menu(None),
            Some(Action::Up | Action::Down | Action::Collapse | Action::Expand) => {
                let direction = match action {
                    Some(Action::Up) => Direction::Up,
                    Some(Action::Down) => Direction::Down,
                    Some(Action::Collapse) => Direction::Left,
                    _ => Direction::Right,
                };
                self.with_view(icons, |view, look| view.step(direction, look));
            }
            Some(Action::First | Action::Last) => {
                let last = action == Some(Action::Last);
                self.with_view(icons, |view, look| view.end(last, look));
            }
            Some(Action::PageDown | Action::PageUp) => {
                let down = action == Some(Action::PageDown);
                self.with_view(icons, |view, look| view.page(down, look));
            }
            Some(Action::Confirm) => return self.activate(),
            Some(action) if MENU.iter().any(|(item, _)| *item == action) => {
                return self.act(action);
            }
            _ => {}
        }
        Outcome::Stay
    }

    /// The plugins' pages by letter, the same as in Chats.
    pub(crate) fn nav_letters(&self) -> Vec<crate::chat::nav::NavLetter> {
        crate::chat::nav::letters(&self.contributions)
    }

    pub(super) fn search_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(view) = &mut self.view else {
            return;
        };
        let mut filter = view.filter.clone();
        if let KeyCode::Char(character) = key.code
            && crate::keys::plain(&key)
        {
            filter.query.push(character);
        } else {
            match action {
                Some(Action::Confirm) => view.searching = false,
                Some(Action::Cancel) => {
                    view.searching = false;
                    filter.query.clear();
                }
                Some(Action::Backspace) => {
                    filter.query.pop();
                }
                Some(Action::ClearInput) => filter.query.clear(),
                _ => return,
            }
        }
        if filter != view.filter {
            self.set_filter(filter);
        }
    }

    /// The filter's rows: `(facet, option)` indices, the facet's heading
    /// row having no option.
    pub(super) fn filter_rows(&self) -> Vec<(usize, Option<usize>)> {
        let facets = self.view.as_ref().map(View::facets).unwrap_or_default();
        facets
            .iter()
            .enumerate()
            .flat_map(|(index, facet)| {
                std::iter::once((index, None))
                    .chain((0..facet.options.len()).map(move |option| (index, Some(option))))
            })
            .collect()
    }

    pub(super) fn filter_key_press(&mut self, key: KeyEvent, action: Option<Action>) {
        let rows: Vec<(usize, usize)> = self
            .filter_rows()
            .into_iter()
            .filter_map(|(facet, option)| Some((facet, option?)))
            .collect();
        let Some(filtering) = &mut self.filtering else {
            return;
        };
        if rows.is_empty() {
            self.filtering = None;
            return;
        }
        let at = filtering.selected.min(rows.len() - 1);
        match action {
            Some(Action::Cancel | Action::Quit | Action::Filter) => self.filtering = None,
            Some(Action::Down) => filtering.selected = crate::select::next(at, rows.len()),
            Some(Action::Up) => filtering.selected = crate::select::previous(at, rows.len()),
            Some(Action::ClearInput) => {
                if let Some(view) = &self.view {
                    let mut filter = view.filter.clone();
                    filter.facets.clear();
                    self.set_filter(filter);
                }
            }
            Some(Action::Confirm | Action::ToggleBranch) => self.toggle_option(rows[at]),
            _ if key.code == KeyCode::Char(' ') => self.toggle_option(rows[at]),
            _ => {}
        }
    }

    pub(super) fn toggle_option(&mut self, (facet, option): (usize, usize)) {
        let Some(view) = &self.view else {
            return;
        };
        let facets = view.facets();
        let (Some(facet), mut filter) = (facets.get(facet), view.filter.clone()) else {
            return;
        };
        let Some((value, _)) = facet.options.get(option) else {
            return;
        };
        let picked = filter.facets.entry(facet.id.clone()).or_default();
        match picked.iter().position(|known| known == value) {
            Some(index) => {
                picked.remove(index);
            }
            None => picked.push(value.clone()),
        }
        filter.facets.retain(|_, picked| !picked.is_empty());
        self.set_filter(filter);
    }

    /// Opens the next or previous `nav` entry.
    pub(super) fn next_nav(&mut self, forward: bool) -> Outcome {
        if self.navs.is_empty() {
            return Outcome::Stay;
        }
        let at = self
            .shown
            .as_ref()
            .and_then(|shown| {
                self.navs.iter().position(|nav| {
                    nav.plugin == shown.plugin && nav.on["page"] == shown.page.as_str()
                })
            })
            .unwrap_or(0);
        let count = self.navs.len();
        let next = if forward {
            crate::select::next(at, count)
        } else {
            crate::select::previous(at, count)
        };
        let nav = self.navs[next].clone();
        self.run_nav(&nav)
    }

    pub(super) fn run_nav(&mut self, nav: &Nav) -> Outcome {
        self.back.clear();
        match plugin_page::on(&nav.on) {
            Some(On::Page(page)) => {
                self.show(&nav.plugin, &page);
                Outcome::Stay
            }
            Some(On::Action) => {
                self.call(&nav.plugin, json!({"plugin": nav.plugin, "node": nav.id}));
                Outcome::Stay
            }
            Some(on) => self.follow(&nav.plugin, on, &nav.id, None),
            None => Outcome::Stay,
        }
    }

    pub(super) fn activate(&mut self) -> Outcome {
        let Some(act) = self.view.as_mut().and_then(View::activate) else {
            return Outcome::Stay;
        };
        self.run(act)
    }

    pub(super) fn run(&mut self, act: Act) -> Outcome {
        let Some(plugin) = self.shown.as_ref().map(|shown| shown.plugin.clone()) else {
            return Outcome::Stay;
        };
        match act {
            Act::Open(_) => self.act(Action::Confirm),
            Act::Follow(on, node, item) => self.follow(&plugin, on, &node, item),
            Act::Swap(page) => {
                self.show(&plugin, &page);
                Outcome::Stay
            }
            Act::Confirm(question, on, node) => {
                self.confirm = Some((question, on, node));
                Outcome::Stay
            }
            Act::Mark => {
                self.mark();
                Outcome::Stay
            }
            Act::Ask(node, item, ask) => {
                let was = self
                    .view
                    .as_ref()
                    .and_then(|view| view.node(&node))
                    .cloned()
                    .unwrap_or_default();
                let selected = match ask.choices.first() {
                    Some(choice) if !choice.destructive => Some(0),
                    _ => None,
                };
                let typing = (!ask.fields.is_empty()).then_some(0);
                self.asking = Some(Asking {
                    page: self.shown.as_ref().map(|shown| shown.page.clone()),
                    plugin,
                    node,
                    item,
                    ask,
                    selected,
                    typing,
                    was,
                });
                Outcome::Stay
            }
            Act::Say(words) => {
                self.status = Some((words, true));
                Outcome::Stay
            }
            Act::Menu => {
                self.open_menu(None);
                Outcome::Stay
            }
        }
    }

    /// Keys on an open `ask`: the arrows and Enter, or a choice's number;
    /// Esc cancels.
    pub(super) fn ask_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(asking) = &mut self.asking else {
            return;
        };
        let count = asking.ask.choices.len();
        let fields = asking.ask.fields.len();
        // In a field, keys type (Space flips a switch); the arrows, Tab, and
        // Enter move between the fields and on to the choices.
        if let Some(at) = asking.typing {
            let plain = crate::keys::plain(&key);
            let toggle = asking.ask.fields[at].toggle;
            let multiline = asking.ask.fields[at].multiline;
            match key.code {
                KeyCode::Esc => self.asking = None,
                // A multiline field is written in the owner's editor.
                KeyCode::Enter if multiline => self.edit_wanted = true,
                KeyCode::Char('u')
                    if multiline && key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    asking.ask.fields[at].value.clear();
                }
                _ if multiline
                    && !matches!(
                        key.code,
                        KeyCode::Tab | KeyCode::Down | KeyCode::BackTab | KeyCode::Up
                    ) => {}
                KeyCode::Enter | KeyCode::Tab | KeyCode::Down => {
                    asking.typing = (at + 1 < fields).then_some(at + 1);
                    if asking.typing.is_none() && asking.selected.is_none() && count > 0 {
                        asking.selected = Some(0);
                    }
                }
                KeyCode::BackTab | KeyCode::Up => asking.typing = Some(at.saturating_sub(1)),
                KeyCode::Char(' ') if toggle && plain => asking.ask.fields[at].flip(),
                _ if toggle => {}
                KeyCode::Backspace => {
                    asking.ask.fields[at].value.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    asking.ask.fields[at].value.clear();
                }
                KeyCode::Char(ch) if plain => {
                    let value = &mut asking.ask.fields[at].value;
                    if value.chars().count() < 400 {
                        value.push(ch);
                    }
                }
                _ => {}
            }
            return;
        }
        // From the first choice, Up goes back to the last field.
        if fields > 0
            && matches!(action, Some(Action::Up | Action::PreviousProject))
            && asking.selected.is_none_or(|at| at == 0)
        {
            asking.typing = Some(fields - 1);
            return;
        }
        let picked = match (key.code, action) {
            (KeyCode::Char(digit @ '1'..='9'), _) if crate::keys::plain(&key) => {
                Some(usize::from(digit as u8 - b'1'))
            }
            (_, Some(Action::Confirm)) => asking.selected,
            (_, Some(Action::Down | Action::NextProject)) if count > 0 => {
                asking.selected = Some(
                    asking
                        .selected
                        .map_or(0, |at| crate::select::next(at, count)),
                );
                None
            }
            (_, Some(Action::Up | Action::PreviousProject)) if count > 0 => {
                asking.selected = Some(
                    asking
                        .selected
                        .map_or(count - 1, |at| (at + count - 1) % count),
                );
                None
            }
            (_, Some(Action::Cancel | Action::Quit)) => {
                self.asking = None;
                None
            }
            _ => None,
        };
        let Some(index) = picked else {
            return;
        };
        let Some(asking) = self.asking.take() else {
            return;
        };
        let Some(choice) = asking.ask.choices.get(index) else {
            self.asking = Some(asking);
            return;
        };
        if let Some(sent) = choice.call {
            let params = plugin_page::call_params(
                &asking.plugin,
                asking.page.as_deref(),
                &asking.node,
                asking.item,
                sent,
                asking.ask.context(),
            );
            self.call(&asking.plugin, params);
        }
    }

    /// Follows a node's `on`: a page, an app page, a plugin action, or a
    /// filter.
    pub(super) fn follow(
        &mut self,
        plugin: &str,
        on: On,
        node: &str,
        item: Option<usize>,
    ) -> Outcome {
        match on {
            On::Page(page) => {
                self.open_page(plugin, &page);
                Outcome::Stay
            }
            On::Url(url) => {
                self.status = Some((format!("Open it in a browser: {url}"), false));
                Outcome::Stay
            }
            On::Copy(copied) => {
                self.worker.copy(&copied);
                self.status = Some((
                    format!("Copied {}", dialog::head(&dialog::one_line(&copied), 80)),
                    false,
                ));
                Outcome::Stay
            }
            On::Filter(facets) => {
                if let Some(view) = &mut self.view {
                    view.pick(&facets);
                    let filter = view.filter.clone();
                    self.set_filter(filter);
                }
                Outcome::Stay
            }
            On::Action => {
                let mut params = json!({"plugin": plugin, "node": node});
                if let Some(shown) = &self.shown {
                    params["page"] = json!(shown.page);
                }
                if let Some(item) = item {
                    params["item"] = json!(item);
                }
                self.call(plugin, params);
                Outcome::Stay
            }
            On::Navigate(route) => match route {
                Route::NewAgent { project, draft } => Outcome::NewAgent { project, draft },
                Route::Forward(draft) => {
                    self.forward = Some(forward::Forward::open(&self.worker, draft));
                    Outcome::Stay
                }
                Route::Schedules => Outcome::Schedules,
                Route::Schedule(id) => Outcome::Open(Entry::Schedule(id)),
                Route::Tasks => Outcome::Tasks,
                Route::Task(id) => Outcome::Open(Entry::Task(id)),
                Route::Project { name, .. } => Outcome::Project(name),
                Route::Home => {
                    self.open_home();
                    Outcome::Stay
                }
                Route::Chat(topic) | Route::Terminal(topic) => {
                    self.find_chat(topic);
                    Outcome::Stay
                }
                Route::NodeChat => {
                    self.node_chat(node);
                    Outcome::Stay
                }
                Route::PageView { page, preview } => {
                    self.open_page_view(node, page, preview);
                    Outcome::Stay
                }
                Route::PluginPage { plugin, page } => {
                    self.open_page(&plugin, &page);
                    Outcome::Stay
                }
                Route::Settings => {
                    self.status =
                        Some(("The chooser's settings are in config.toml.".into(), false));
                    Outcome::Stay
                }
            },
        }
    }

    /// Calls a node's action; a switch flipped shows busy until it answers.
    pub(super) fn call(&mut self, plugin: &str, params: Value) {
        let switch = self.view.as_mut().and_then(|view| {
            let key = params["node"].as_str()?.to_owned();
            let node = view.node(&key)?;
            (node["kind"] == "toggle_row" && params["item"].is_null()).then_some(())?;
            view.busy.insert(key.clone());
            view.changed();
            Some(key)
        });
        let worker = self.worker.clone();
        let receiver = crate::background(move || worker.call("ui_call", params));
        self.calls.push((plugin.to_owned(), switch, receiver));
    }

    /// A page opened from the one shown, which Esc comes back to as it was
    /// left.
    pub(super) fn open_page(&mut self, plugin: &str, page: &str) {
        if let Some(shown) = self.shown.clone()
            && (shown.plugin != plugin || shown.page != page)
            && !self.gone
        {
            self.back.push((shown, self.view.take()));
            if self.back.len() > BACK {
                self.back.remove(0);
            }
        }
        self.show(plugin, page);
    }

    /// A plugin's page, as a plugin action or its letter opens it.
    pub(crate) fn open_plugin_page(&mut self, plugin: &str, page: &str) {
        self.open_page(plugin, page);
    }

    /// Back to the page this one was opened from; whether there was one.
    pub(super) fn go_back(&mut self) -> bool {
        let Some((shown, view)) = self.back.pop() else {
            return false;
        };
        self.shown = Some(shown.clone());
        self.view = view;
        self.gone = false;
        self.answers = None;
        self.answered.clear();
        self.composer = None;
        if shown.plugin == LOCAL {
            *self.wanted.lock().unwrap() = None;
            let page = self.local_page();
            if let Some(view) = &mut self.view {
                view.set_page(page);
            }
            return true;
        }
        *self.wanted.lock().unwrap() = Some(shown);
        let _ = self.refresh.try_send(());
        true
    }

    /// The agent of the apps' chat `topic`, as the plugins that bind chats
    /// say, to open it here.
    /// The chat a node names by its `chat_key`: its agent's pane.
    pub(super) fn node_chat(&mut self, node: &str) {
        let key = self
            .view
            .as_ref()
            .and_then(|view| view.node(node))
            .and_then(|node| node["chat_key"].as_str())
            .filter(|key| !key.is_empty())
            .map(str::to_owned);
        let Some(key) = key else {
            self.status = Some(("This names no chat.".into(), true));
            return;
        };
        let worker = self.worker.clone();
        self.status = Some(("Finding that chat's agent…".into(), false));
        let receiver = crate::background(move || links::conversation_agent(&worker, &key));
        self.routing = Some(receiver);
    }

    /// A pages-folder page: a terminal cannot draw it, so its web link opens in
    /// the browser, the line saying so, and the key to its chat when the node names one.
    pub(super) fn open_page_view(&mut self, node: &str, page: String, preview: bool) {
        let (title, chat) = self
            .view
            .as_ref()
            .and_then(|view| view.node(node))
            .map(|node| {
                (
                    node["title"].as_str().unwrap_or_default().to_owned(),
                    node["chat_key"].as_str().is_some_and(|key| !key.is_empty()),
                )
            })
            .unwrap_or_default();
        let title = match (title.is_empty(), preview) {
            (_, true) => "the preview".to_owned(),
            (true, false) => page.clone(),
            (false, false) => title,
        };
        let chat = chat.then(|| self.chat_key_label.clone());
        let worker = self.worker.clone();
        self.status = Some((format!("Opening {title}…"), false));
        let receiver = crate::background(move || match links::page_link(&worker, &page) {
            Ok((link, web)) => {
                let opened = worker.open(&link);
                (
                    links::said(&title, &link, web, opened, chat.as_deref()),
                    false,
                )
            }
            Err(error) => (error, true),
        });
        self.linking = Some(receiver);
    }

    pub(super) fn find_chat(&mut self, topic: String) {
        let worker = self.worker.clone();
        self.status = Some(("Finding that chat's agent…".into(), false));
        let receiver = crate::background(move || chat_agent(&worker, &topic));
        self.routing = Some(receiver);
    }

    /// The lazy files in view that want their lines: each asked for once.
    pub(super) fn load_wanted(&mut self) {
        let Some(shown) = self.shown.clone() else {
            return;
        };
        let wanted: Vec<String> = match &self.view {
            Some(view) => view.wanted.borrow_mut().drain(..).collect(),
            None => return,
        };
        for key in wanted {
            if self
                .view
                .as_mut()
                .and_then(|view| view.load(&key))
                .is_some()
            {
                self.call(
                    &shown.plugin,
                    json!({"plugin": shown.plugin, "page": shown.page, "node": key, "item": 0}),
                );
            }
        }
    }

    /// A click takes the focus and opens what it lands on; a right-click on
    /// a card opens its actions there; the wheel moves the focus.
    pub(crate) fn mouse(&mut self, mouse: MouseEvent, icons: &IconSet) -> Outcome {
        self.stands_in &= mouse.kind == MouseEventKind::Moved;
        if self.help
            || self.prompt.is_some()
            || self.picker.is_some()
            || self.confirm.is_some()
            || self.allowing.is_some()
            || self.vault_menu.is_some()
            || self.typing_answer.is_some()
            || self.asking.is_some()
            || self.always.is_some()
            || self.confirming.is_some()
            || self.composer.is_some()
            || self.sending.is_some()
            || self.forward.is_some()
        {
            return Outcome::Stay;
        }
        if self.menu.is_some() {
            let rows = self.menu_area.get();
            let position = Position::new(mouse.column, mouse.row);
            if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
                if rows.contains(position) {
                    let index = usize::from(mouse.row - rows.y);
                    let picked = self
                        .menu
                        .as_ref()
                        .and_then(|menu| menu.items.get(index))
                        .filter(|(_, _, enabled)| *enabled)
                        .map(|(item, _, _)| item.clone());
                    if let Some(picked) = picked {
                        return self.pick(picked);
                    }
                } else {
                    self.menu = None;
                }
            }
            return Outcome::Stay;
        }
        match mouse.kind {
            MouseEventKind::Down(button) => {
                let before = self.focus();
                let Some(view) = &mut self.view else {
                    return Outcome::Stay;
                };
                let Some(hit) = view.click(mouse.column, mouse.row) else {
                    return Outcome::Stay;
                };
                let is_card = view.agent(&hit).is_some();
                if button == MouseButton::Right {
                    if is_card || self.has_actions(&hit) {
                        self.open_menu(Some((mouse.column, mouse.row)));
                    }
                    return Outcome::Stay;
                }
                // A card opens on a second click; anything else at once.
                if !is_card || before.as_deref() == Some(hit.as_str()) {
                    return self.activate();
                }
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let down = mouse.kind == MouseEventKind::ScrollDown;
                self.with_view(icons, |view, look| view.wheel(down, look));
            }
            _ => {}
        }
        Outcome::Stay
    }
}
