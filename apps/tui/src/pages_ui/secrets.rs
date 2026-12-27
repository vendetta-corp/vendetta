//! Secret request tabs, confirmation/vault menus, masked input, and decision dispatch.
use super::{LOCAL, Nav, Screen};
use crate::{
    dialog,
    keys::{Action, Keys},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use vendetta_kit::ui::Page;
use vendetta_protocol::secrets::{Actor, Scope, SecretRequest};

/// A card answered here stays hidden while the page still asks for its
/// answers, this long at most.
pub(super) const RESTORE: Duration = Duration::from_secs(8);

/// A card whose secrets request changed takes no number key this long, so a
/// press meant for what was there never answers what just came.
pub(super) const HOLD: Duration = Duration::from_secs(1);

/// A card's request that couldn't be read is tried again after this.
pub(super) const RETRY: Duration = Duration::from_secs(2);

/// The notice that secret requests wait, as a tab after the others.
pub(super) fn requests_nav(count: usize) -> Nav {
    let plural = if count == 1 { "" } else { "s" };
    Nav {
        plugin: LOCAL.into(),
        id: "requests".into(),
        label: format!("{count} secret request{plural}"),
        badge: None,
        status: None,
        home: false,
        on: json!({"page": "requests"}),
    }
}

/// Every open secret request, a card per asking agent as the overview draws
/// it, whether or not the overview shows that agent, and one for what waits in
/// the workers' own settings, under what is `missing`.
pub(super) fn requests_page(requests: &[SecretRequest], missing: &[String]) -> Page {
    let mut nodes = serde_json::Map::new();
    let mut keys: Vec<String> = Vec::new();
    for request in requests {
        let Some(card) = crate::secrets_ui::card_key(request) else {
            continue;
        };
        let key = format!("request:{card}");
        if keys.contains(&key) {
            continue;
        }
        let (title, project, provider) = match &request.requester {
            Actor::Agent(agent) => (agent.title.clone(), &agent.project, &agent.provider),
            _ => (Some(crate::secrets_ui::computers(request)), &None, &None),
        };
        nodes.insert(
            key.clone(),
            json!({"kind": "agent", "agent": {
                "title": title, "project": project, "provider": provider,
                "state": "running", "conversation_key": card,
                "updated_ms": request.at_ms}}),
        );
        keys.push(key);
    }
    // One lane, so its cards draw and answer as the overview's do.
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "children": ["head", "missing", "lanes"]}),
    );
    if !missing.is_empty() {
        nodes.insert(
            "missing".into(),
            json!({"kind": "text", "text": missing.join("\n")}),
        );
    }
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Secret requests",
            "subtitle": "Each agent's oldest; answer by number as on its card"}),
    );
    nodes.insert(
        "lanes".into(),
        json!({"kind": "lanes", "open": "requests", "children": ["requests"]}),
    );
    nodes.insert(
        "requests".into(),
        json!({"kind": "lane", "id": "requests", "title": "Asking you",
            "state": "question", "tone": "ask", "count": "visible",
            "empty": "Nothing asks for a secret", "children": keys}),
    );
    Page {
        rev: 0,
        title: "Secret requests".into(),
        root: "top".into(),
        nodes: serde_json::from_value(Value::Object(nodes)).unwrap_or_default(),
    }
}

impl Screen {
    /// The open requests not answered here.
    pub(super) fn requests_open(&self) -> usize {
        self.secrets
            .iter()
            .filter(|request| !self.decided.contains_key(&request.id))
            .count()
    }

    /// A page of the chooser's own: the secret requests.
    pub(super) fn local_page(&self) -> Page {
        let open: Vec<SecretRequest> = self
            .secrets
            .iter()
            .filter(|request| !self.decided.contains_key(&request.id))
            .cloned()
            .collect();
        requests_page(&open, &self.missing)
    }

    /// Whether the chooser's list of secret requests shows.
    pub(super) fn shows_requests(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|shown| shown.plugin == LOCAL && shown.page == "requests")
    }

    /// The cards' requests again, from what the worker lists and what was
    /// answered here; a request answered here stays hidden while the worker
    /// still lists it, this long at most.
    pub(super) fn ask_again(&mut self) {
        let listed: HashSet<&str> = self.secrets.iter().map(|r| r.id.as_str()).collect();
        self.decided
            .retain(|id, at| listed.contains(id.as_str()) && at.elapsed() < RESTORE);
        self.vaults.retain(|id, _| listed.contains(id.as_str()));
        if self
            .vault_menu
            .as_ref()
            .is_some_and(|(id, _)| !listed.contains(id.as_str()))
        {
            self.vault_menu = None;
        }
        if self
            .typing_answer
            .as_ref()
            .is_some_and(|(id, _)| !listed.contains(id.as_str()))
        {
            self.typing_answer = None;
        }
        if self
            .always
            .as_ref()
            .is_some_and(|id| !listed.contains(id.as_str()))
        {
            self.always = None;
        }
        if self
            .confirming
            .as_ref()
            .is_some_and(|(request, _)| !listed.contains(request.id.as_str()))
        {
            self.confirming = None;
        }
        let decided: HashSet<String> = self.decided.keys().cloned().collect();
        self.asks = crate::secrets_ui::asks(&self.secrets, &self.vaults, &decided);
        // A card whose request came, went, or gave way to another holds its
        // keys a moment.
        let now = Instant::now();
        for (key, ask) in &self.asks {
            let shown = self.changed.get(key).and_then(|(id, _)| id.as_deref());
            if shown != Some(ask.request.as_str()) {
                self.changed
                    .insert(key.clone(), (Some(ask.request.clone()), now));
            }
        }
        for (key, (id, at)) in &mut self.changed {
            if id.is_some() && !self.asks.contains_key(key) {
                (*id, *at) = (None, now);
            }
        }
        self.changed
            .retain(|_, (id, at)| id.is_some() || at.elapsed() < HOLD);
        self.renav();
    }

    /// Whether the card of `conversation` changed too lately to answer.
    pub(super) fn held(&self, conversation: &str) -> bool {
        self.changed
            .get(conversation)
            .is_some_and(|(_, at)| at.elapsed() < HOLD)
    }

    /// Answers a secrets request with its `n`th choice; the vault choice
    /// opens the save's vaults instead.
    pub(super) fn decide(&mut self, id: &str, n: usize) {
        let Some(request) = self.secrets.iter().find(|r| r.id == id).cloned() else {
            return;
        };
        let choices = crate::secrets_ui::choices(&request);
        let Some(&choice) = choices.get(n) else {
            return;
        };
        if self.deciding.is_some() {
            return;
        }
        if choice == crate::secrets_ui::Choice::Vault {
            let Some(save) = &request.save else {
                return;
            };
            let current = self.vaults.get(id).unwrap_or(&save.vault.id).clone();
            let items = save
                .vaults
                .iter()
                // Past nine, the arrows and Enter pick; no key is typed.
                .zip(('1'..='9').chain(std::iter::repeat('\u{2007}')))
                .map(|(vault, key)| {
                    dialog::Item::new(key, vault.name.clone(), vault.id.clone())
                        .checked(vault.id == current)
                })
                .collect();
            let mut menu = dialog::Menu::new(format!("Save {} to", save.title), items);
            menu.selected = save
                .vaults
                .iter()
                .position(|vault| vault.id == current)
                .unwrap_or_default();
            self.vault_menu = Some((id.to_owned(), menu));
            return;
        }
        if choice == crate::secrets_ui::Choice::Read {
            let reading = crate::secrets_ui::reading(&request);
            self.confirming = Some((request, reading));
            return;
        }
        if choice == crate::secrets_ui::Choice::Allow(Scope::Always) {
            self.always = Some(id.to_owned());
            return;
        }
        if choice == crate::secrets_ui::Choice::Answer {
            self.typing_answer = Some((id.to_owned(), zeroize::Zeroizing::new(String::new())));
            return;
        }
        self.send_decision(request, choice);
    }

    /// A key in an ask's masked field: typing, Backspace, Ctrl+U, Enter to
    /// send what was typed, Esc to leave it unanswered.
    pub(super) fn answer_key(&mut self, key: KeyEvent) {
        let Some((id, typed)) = &mut self.typing_answer else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.typing_answer = None,
            KeyCode::Enter if !typed.is_empty() => {
                let id = id.clone();
                let value =
                    vendetta_protocol::secrets::SecretValue::new(std::mem::take(&mut **typed));
                self.typing_answer = None;
                let Some(request) = self.secrets.iter().find(|r| r.id == id).cloned() else {
                    return;
                };
                if self.deciding.is_some() {
                    self.status =
                        Some(("Another answer is on its way; type it again.".into(), true));
                    return;
                }
                let worker = self.worker.clone();
                let receiver = crate::background(move || {
                    let call = |method: &str, params: Value| worker.call(method, params);
                    let result = crate::secrets_ui::decide_with(
                        &call,
                        &request,
                        crate::secrets_ui::Choice::Answer,
                        None,
                        Some(value),
                    );
                    (id, result)
                });
                self.deciding = Some(receiver);
            }
            KeyCode::Backspace => {
                typed.pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => typed.clear(),
            KeyCode::Char(ch)
                if crate::keys::plain(&key)
                    && typed.len() + ch.len_utf8() <= vendetta_protocol::secrets::MAX_VALUE =>
            {
                typed.push(ch);
            }
            _ => {}
        }
    }

    /// Sends the owner's answer to `request`, a save's to the vault picked
    /// here.
    pub(super) fn send_decision(
        &mut self,
        request: SecretRequest,
        choice: crate::secrets_ui::Choice,
    ) {
        let id = request.id.clone();
        let picked = self.vaults.get(&id).cloned();
        let worker = self.worker.clone();
        let receiver = crate::background(move || {
            let call = |method: &str, params: Value| worker.call(method, params);
            let result = crate::secrets_ui::decide(&call, &request, choice, picked.as_ref());
            (id, result)
        });
        self.deciding = Some(receiver);
    }

    pub(super) fn vault_key(&mut self, key: KeyEvent, keys: &Keys) {
        let Some((id, menu)) = &mut self.vault_menu else {
            return;
        };
        match menu.key(key, keys) {
            dialog::Pick::Chosen(vault) => {
                self.vaults.insert(id.clone(), vault);
                self.vault_menu = None;
                self.ask_again();
            }
            dialog::Pick::Closed => self.vault_menu = None,
            dialog::Pick::None => {}
        }
    }

    // MARK: Keys
}

/// An ask's masked field: who asks for what, then a dot per character typed.
pub(super) fn draw_answer(frame: &mut Frame, keys: &Keys, request: &SecretRequest, typed: usize) {
    use ratatui::widgets::Paragraph;
    let label = request.ask.as_ref().map_or("", |ask| ask.label.as_str());
    let who = match &request.requester {
        vendetta_protocol::secrets::Actor::Agent(agent) => agent
            .title
            .as_deref()
            .map_or("An agent".to_owned(), |title| {
                format!("Agent “{}”", dialog::one_line(title))
            }),
        _ => "An agent".to_owned(),
    };
    let screen = frame.area();
    let width = dialog::width_for(screen.width, 64);
    let inner_width = usize::from(width.saturating_sub(4));
    let mut lines: Vec<Line> = crate::plugin_page::wrap(
        &format!(
            "{who} asks you for this. It goes to the agent's command alone; the agent never sees it."
        ),
        inner_width,
    )
    .into_iter()
    .map(|line| Line::styled(line, Style::default().fg(dialog::FG)))
    .collect();
    if let Some(origin) = request.ask.as_ref().and_then(|ask| ask.origin.as_deref()) {
        lines.push(Line::styled(
            format!("Typed into {}", dialog::one_line(origin)),
            Style::default().fg(dialog::MUTED),
        ));
    }
    lines.push(Line::default());
    let dots = "•".repeat(typed.min(inner_width.saturating_sub(3)));
    lines.push(
        Line::from(vec![
            Span::styled("▌", Style::default().fg(dialog::BLUE)),
            Span::styled(dots, Style::default().fg(dialog::FG)),
            Span::styled("█", Style::default().fg(dialog::BLUE)),
        ])
        .style(Style::default().bg(dialog::SURFACE)),
    );
    let height = (lines.len() as u16 + 4).min(screen.height);
    let title = format!(
        "“{}”",
        dialog::head(&dialog::one_line(label), inner_width.saturating_sub(2))
    );
    let inner = dialog::modal(frame, &title, width, height);
    let areas = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
    frame.render_widget(Paragraph::new(lines), areas[0]);
    let hints = [
        (keys.label(Action::Confirm), "send"),
        ("Ctrl+U".to_owned(), "clear"),
        (keys.label(Action::Cancel), "cancel"),
    ];
    frame.render_widget(Paragraph::new(dialog::hints(&hints)), areas[1]);
}
