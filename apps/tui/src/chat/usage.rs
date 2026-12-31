//! Usage & context, as the apps show it from the chat menu: what a chat's
//! agent's own records say (`agents info`): its model, how full its context
//! is, the session's tokens, and the plan's limits. Read at once, again every
//! 10 seconds while it shows, and on `r`. `m` and `e` move a running agent to
//! another model or effort (`agents set_choice`) where its harness changes
//! them live; `l` restarts it with another login.
use crate::dialog::{BLUE, FG, GREEN, MUTED, RED, YELLOW};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use serde_json::Value;
use vendetta_app_wire::AgentLogin;
use vendetta_kit::logins::KitLoginEntry;

/// How often the open view reads its agent again.
pub(crate) const REREAD_MS: i64 = 10_000;

/// How often the message box reads its agent again while a turn runs on screen.
pub(crate) const FIGURE_MS: i64 = 30_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Model {
    pub id: String,
    pub name: String,
    pub provider_name: Option<String>,
    pub effort: Option<String>,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Session {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub reasoning: Option<u64>,
    pub cost_usd: Option<f64>,
    pub responses: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Limit {
    pub name: String,
    pub scope: Option<String>,
    pub used_percent: f64,
    pub resets_at_ms: Option<i64>,
    pub as_of_ms: Option<i64>,
}

/// The `info` reply.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Info {
    pub provider: String,
    pub supported: bool,
    pub as_of_ms: Option<i64>,
    pub model: Option<Model>,
    /// Tokens in context, and the window when known.
    pub context: Option<(u64, Option<u64>)>,
    pub session: Option<Session>,
    pub limits: Vec<Limit>,
    pub plan: Option<String>,
    /// The balance, or None for unlimited.
    pub credits: Option<Option<String>>,
    /// The logins its running agent uses.
    pub logins: Vec<AgentLogin>,
    /// The one it runs on.
    pub login: Option<AgentLogin>,
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn count(value: &Value) -> Option<u64> {
    value.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64)
}

fn instant(value: &Value) -> Option<i64> {
    value.as_f64().filter(|n| *n > 0.0).map(|n| n as i64)
}

/// A running agent's logins as details show them, "Claude: Coordinator ·
/// Codex: This worker"; none when it reports none.
fn logins_line(logins: &[AgentLogin]) -> Option<String> {
    let parts: Vec<_> = logins
        .iter()
        .map(|login| {
            let name = match login.provider {
                vendetta_app_wire::LoginProvider::Claude => "Claude",
                vendetta_app_wire::LoginProvider::Codex => "Codex",
                vendetta_app_wire::LoginProvider::Google => "Google",
                vendetta_app_wire::LoginProvider::Native => return "Its own login".to_owned(),
            };
            let source = match login.source {
                vendetta_app_wire::LoginSource::Own => "This worker",
                vendetta_app_wire::LoginSource::Coordinator => "Coordinator",
            };
            format!("{name}: {source}")
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The `info` reply; anything without a provider is not one.
pub(crate) fn parse(value: &Value) -> Option<Info> {
    let provider = text(&value["provider"])?;
    let model = {
        let m = &value["model"];
        let (id, name) = (text(&m["id"]), text(&m["name"]));
        (id.is_some() || name.is_some()).then(|| Model {
            id: id.unwrap_or_default(),
            name: name.unwrap_or_default(),
            provider_name: text(&m["provider_name"]),
            effort: text(&m["effort"]),
            detail: text(&m["detail"]),
        })
    };
    let context = count(&value["context"]["used"])
        .map(|used| (used, count(&value["context"]["window"]).filter(|w| *w > 0)));
    let s = &value["session"];
    let session = s.as_object().filter(|o| !o.is_empty()).map(|_| Session {
        input: count(&s["input"]).unwrap_or_default(),
        output: count(&s["output"]).unwrap_or_default(),
        cache_read: count(&s["cache_read"]).unwrap_or_default(),
        cache_write: count(&s["cache_write"]).unwrap_or_default(),
        reasoning: count(&s["reasoning"]),
        cost_usd: s["cost_usd"].as_f64().filter(|n| *n >= 0.0),
        responses: count(&s["responses"]).unwrap_or_default(),
    });
    let limits = value["limits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| {
            Some(Limit {
                name: text(&l["name"])?,
                scope: text(&l["scope"]),
                used_percent: l["used_percent"].as_f64()?,
                resets_at_ms: instant(&l["resets_at_ms"]),
                as_of_ms: instant(&l["as_of_ms"]),
            })
        })
        .collect();
    let c = &value["credits"];
    let balance = text(&c["balance"]).or_else(|| c["balance"].as_f64().map(|n| n.to_string()));
    let credits = if c["unlimited"] == true {
        Some(None)
    } else {
        balance.map(Some)
    };
    Some(Info {
        provider,
        supported: value["supported"] != false,
        as_of_ms: instant(&value["as_of_ms"]),
        model,
        context,
        session,
        limits,
        plan: text(&value["plan"]),
        credits,
        logins: serde_json::from_value(value["logins"].clone()).unwrap_or_default(),
        login: serde_json::from_value(value["login"].clone()).unwrap_or_default(),
    })
}

/// A token count, briefly: 340, 12.3k, 713k, 4.5M; never rounded up past
/// what was used.
pub(crate) fn tokens(n: u64) -> String {
    for (scale, unit) in [(1_000_000_000u64, "B"), (1_000_000, "M"), (1_000, "k")] {
        if n < scale {
            continue;
        }
        let tenths = n * 10 / scale;
        if tenths >= 1000 {
            return format!("{}{unit}", n / scale);
        }
        return match tenths % 10 {
            0 => format!("{}{unit}", tenths / 10),
            rest => format!("{}.{rest}{unit}", tenths / 10),
        };
    }
    n.to_string()
}

/// At most 100: a switch to a smaller model may leave more than it holds.
fn percent_of(used: u64, window: u64) -> u64 {
    if window == 0 {
        0
    } else {
        ((used as f64 / window as f64) * 100.0).round().min(100.0) as u64
    }
}

/// The context line: "713k of 1M tokens · 71%", or what is known of it.
pub(crate) fn context_line(context: Option<(u64, Option<u64>)>) -> String {
    match context {
        None => "Not recorded".into(),
        Some((used, None)) => format!("{} tokens in context", tokens(used)),
        Some((used, Some(window))) => format!(
            "{} of {} tokens · {}%",
            tokens(used),
            tokens(window),
            percent_of(used, window)
        ),
    }
}

impl Info {
    /// Whether its harness may say how full the context is: one that counts tokens and names no
    /// window doesn't. After a compaction it has no count yet.
    pub(crate) fn may_tell_figure(&self) -> bool {
        self.supported && self.context.is_none_or(|(_, window)| window.is_some())
    }
}

/// What an agent runs on and how full its context is, for its message box's rule: "Opus 5.6 ·
/// high · 42%". In fewer cells than that takes the effort goes first, then the model.
pub(crate) fn facts(info: &Info, room: usize) -> Option<Line<'static>> {
    let muted = Style::default().fg(MUTED);
    let model = info.model.as_ref().map(|model| {
        let name = if model.name.is_empty() {
            &model.id
        } else {
            &model.name
        };
        Span::styled(name.clone(), muted)
    });
    let effort = info.model.as_ref().and_then(|model| model.effort.clone());
    let effort = effort.map(|effort| Span::styled(effort, muted));
    let context = info
        .context
        .and_then(|(used, window)| Some(percent_of(used, window?) as u32));
    let context = context.map(|percent| {
        let tone = match vendetta_kit::live::usage_band(percent) {
            0 => MUTED,
            1 => YELLOW,
            _ => RED,
        };
        let figure = vendetta_kit::live::context_figure(percent);
        Span::styled(figure, Style::default().fg(tone))
    });
    [
        vec![model.clone(), effort, context.clone()],
        vec![model, context.clone()],
        vec![context],
    ]
    .into_iter()
    .map(|parts| {
        let mut line = Line::default();
        for part in parts.into_iter().flatten() {
            line.push_span(Span::styled(
                if line.spans.is_empty() { " " } else { " · " },
                muted,
            ));
            line.push_span(part);
        }
        line.push_span(" ");
        line
    })
    .find(|line| line.spans.len() > 1 && line.width() <= room)
}

/// How long ago something was recorded: "just now", "5 min ago", "3 hours ago".
pub(crate) fn recorded_ago(at_ms: i64, now_ms: i64) -> String {
    let minutes = (now_ms - at_ms).max(0) / 60_000;
    let hours = minutes / 60;
    let days = hours / 24;
    match () {
        _ if minutes < 1 => "just now".into(),
        _ if minutes < 60 => format!("{minutes} min ago"),
        _ if hours == 1 => "1 hour ago".into(),
        _ if hours < 24 => format!("{hours} hours ago"),
        _ if days == 1 => "1 day ago".into(),
        _ => format!("{days} days ago"),
    }
}

fn dollars(usd: f64) -> String {
    if usd > 0.0 && usd < 0.005 {
        "<$0.01".into()
    } else {
        format!("${usd:.2}")
    }
}

/// A whole count with grouping: 3,848.
fn whole(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn provider_name(provider: &str) -> String {
    crate::harnesses::get(provider).map_or_else(|| provider.to_owned(), |h| h.name.clone())
}

/// A text gauge `width` cells wide, coloured by how full, at the shares the apps turn at.
fn meter(percent: u64, width: usize) -> Span<'static> {
    let filled = (percent.min(100) as usize * width).div_ceil(100);
    let tone = match vendetta_kit::live::usage_band(percent.min(100) as u32) {
        0 => GREEN,
        1 => YELLOW,
        _ => RED,
    };
    Span::styled(
        format!("{}{}", "█".repeat(filled), "░".repeat(width - filled)),
        Style::default().fg(tone),
    )
}

/// What the agent's provider offers a running agent: its models and the
/// efforts of the one it runs on, when it changes them live and the chat is its owner's own, running here.
pub(crate) fn choices(
    provider: &str,
    model: &str,
    topic: &vendetta_kit::models::Topic,
) -> Option<Choices> {
    let live = crate::harnesses::get(provider).is_some_and(|h| {
        h.capabilities
            .contains(&vendetta_protocol::Capability::ChangesModelLive)
    });
    let offered = live
        && topic.state != vendetta_kit::models::AgentState::Exited
        && topic.shared.is_none()
        && topic.sandbox.is_none();
    offered.then(|| Choices {
        models: crate::launch_options::models(provider)
            .into_iter()
            .map(|m| (m.id, m.name))
            .collect(),
        efforts: crate::launch_options::efforts(provider, model),
    })
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Choices {
    /// Id and name.
    pub models: Vec<(String, String)>,
    pub efforts: Vec<String>,
}

/// A model name's problem, as the apps check it before sending.
pub(crate) fn model_problem(model: &str) -> Option<&'static str> {
    let name = model.trim();
    if name.is_empty() {
        None
    } else if name.chars().count() > 256 {
        Some("A model name is at most 256 characters.")
    } else if name.chars().any(char::is_whitespace) {
        Some("A model name is one word.")
    } else if name.starts_with('-') {
        Some("A model name cannot start with -.")
    } else {
        None
    }
}

/// What the owner is told once the agent took a change, will once its turn
/// ends, or has not finished it, in the kit's toast; None when the reply can't be read.
pub(crate) fn summary(value: &Value, provider: &str) -> Option<String> {
    let (queued, _saved) = (value["queued"].as_bool()?, value["saved"].as_bool()?);
    let model = text(&value["model"])
        .map(|id| crate::launch_options::model_name(provider, &id).unwrap_or(id));
    let effort = text(&value["effort"]).map(|e| format!("{e} effort"));
    let pair = [model, effort]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
    let detail = if queued {
        format!("Switches to {pair} when this turn ends")
    } else {
        format!("Now on {pair}")
    };
    use vendetta_kit::agent_toasts::{Outcome, ToastSubject, agent_toast};
    agent_toast(
        "set_choice",
        Outcome::Done,
        "",
        &ToastSubject {
            on: value["switching"] == true,
            detail,
            ..ToastSubject::default()
        },
    )
    .map(|toast| toast.text)
}

/// A picker open over the figures.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Picking {
    /// The models, then Other…, which types one.
    Model {
        at: usize,
    },
    Typed(String),
    Effort {
        at: usize,
    },
    Login {
        at: usize,
    },
}

/// The open view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UsageDialog {
    pub topic: String,
    /// The agent runs without a terminal.
    headless: bool,
    picking: Option<Picking>,
}

/// What a key asks of the chat view.
#[derive(Debug, PartialEq)]
pub(crate) enum Asked {
    Stay,
    Close,
    Refresh,
    /// `set_choice` with this model and effort, an empty one unchanged.
    Choose {
        model: String,
        effort: String,
    },
    /// A restart with this login.
    Login(KitLoginEntry),
}

impl UsageDialog {
    pub(crate) fn new(topic: &str, headless: bool) -> Self {
        Self {
            topic: topic.to_owned(),
            headless,
            picking: None,
        }
    }

    pub(crate) fn key(
        &mut self,
        key: KeyEvent,
        choices: Option<&Choices>,
        logins: &[KitLoginEntry],
    ) -> Asked {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match (&mut self.picking, choices) {
            (Some(Picking::Typed(typed)), _) => match key.code {
                KeyCode::Esc => self.picking = None,
                KeyCode::Enter if !typed.trim().is_empty() && model_problem(typed).is_none() => {
                    let model = typed.trim().to_owned();
                    self.picking = None;
                    return Asked::Choose {
                        model,
                        effort: String::new(),
                    };
                }
                KeyCode::Backspace => {
                    typed.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    typed.clear()
                }
                KeyCode::Char(c) if plain => typed.push(c),
                _ => {}
            },
            (Some(Picking::Model { at }), Some(choices)) => {
                // Other… is the last row.
                let last = choices.models.len();
                match key.code {
                    KeyCode::Esc => self.picking = None,
                    KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => *at = (*at + 1).min(last),
                    KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => {
                        *at = at.saturating_sub(1)
                    }
                    KeyCode::Enter if *at == last => {
                        self.picking = Some(Picking::Typed(String::new()))
                    }
                    KeyCode::Enter => {
                        let model = choices.models[*at].0.clone();
                        self.picking = None;
                        return Asked::Choose {
                            model,
                            effort: String::new(),
                        };
                    }
                    _ => {}
                }
            }
            (Some(Picking::Effort { at }), Some(choices)) => {
                let last = choices.efforts.len().saturating_sub(1);
                match key.code {
                    KeyCode::Esc => self.picking = None,
                    KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => *at = (*at + 1).min(last),
                    KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => {
                        *at = at.saturating_sub(1)
                    }
                    KeyCode::Enter => {
                        // Its model may have changed to one with fewer.
                        let effort = choices.efforts.get(*at).cloned().unwrap_or_default();
                        self.picking = None;
                        if effort.is_empty() {
                            return Asked::Stay;
                        }
                        return Asked::Choose {
                            model: String::new(),
                            effort,
                        };
                    }
                    _ => {}
                }
            }
            (Some(Picking::Login { at }), _) => match key.code {
                KeyCode::Esc => self.picking = None,
                KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => {
                    *at = (*at + 1).min(logins.len().saturating_sub(1))
                }
                KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => *at = at.saturating_sub(1),
                // A denied one says why; the one it runs on changes nothing.
                KeyCode::Enter => match logins.get(*at) {
                    Some(login) if !login.allowed => {}
                    login => {
                        self.picking = None;
                        if let Some(login) = login.filter(|login| !login.selected) {
                            return Asked::Login(login.clone());
                        }
                    }
                },
                _ => {}
            },
            (Some(_), None) => self.picking = None,
            (None, _) => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => return Asked::Close,
                KeyCode::Char('r') if plain => return Asked::Refresh,
                KeyCode::Char('m') if plain && choices.is_some() => {
                    self.picking = Some(Picking::Model { at: 0 })
                }
                KeyCode::Char('e') if plain && choices.is_some_and(|c| !c.efforts.is_empty()) => {
                    self.picking = Some(Picking::Effort { at: 0 })
                }
                KeyCode::Char('l') if plain && !logins.is_empty() => {
                    let at = logins.iter().position(|login| login.selected);
                    self.picking = Some(Picking::Login {
                        at: at.unwrap_or_default(),
                    })
                }
                _ => {}
            },
        }
        Asked::Stay
    }

    /// The view with its [`Self::lines`].
    pub(crate) fn draw(frame: &mut Frame, title: &str, lines: Vec<Line<'static>>) {
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        // Rows as wrapped in the modal's text width (border and padding off), so a
        // long line never pushes the keys out of the box.
        let width = 76u16.min(frame.area().width).saturating_sub(4);
        let height = (paragraph.line_count(width) as u16 + 2).min(frame.area().height);
        let inner = crate::dialog::modal(frame, &format!("Usage & context · {title}"), 76, height);
        frame.render_widget(paragraph, inner);
    }

    /// What it shows: `read` is the last reply and when it came, `error` why the
    /// last read failed.
    pub(crate) fn lines(
        &self,
        read: Option<&(Info, i64)>,
        error: Option<&str>,
        choices: Option<&Choices>,
        logins: &[KitLoginEntry],
        now_ms: i64,
    ) -> Vec<Line<'static>> {
        let fg = Style::default().fg(FG);
        let muted = Style::default().fg(MUTED);
        let heading = |t: &str| {
            Line::styled(
                t.to_uppercase(),
                Style::default().fg(BLUE).add_modifier(Modifier::BOLD),
            )
        };
        let mut out = Vec::new();
        if let Some(picking) = &self.picking {
            return self.picker_lines(picking, read.map(|(i, _)| i), choices, logins);
        }
        if let Some(error) = error {
            let text = match read {
                Some(_) => format!("Couldn't refresh: {error}"),
                None => error.to_owned(),
            };
            out.push(Line::styled(text, Style::default().fg(RED)));
            out.push(Line::default());
        }
        let Some((info, read_at)) = read else {
            if error.is_none() {
                out.push(Line::styled("Reading…", muted));
            }
            out.push(Line::default());
            out.push(Line::styled("r try again · Esc close", muted));
            return out;
        };
        if !info.supported {
            out.push(Line::styled(
                format!(
                    "Vendetta can't read usage for {} agents yet.",
                    provider_name(&info.provider)
                ),
                fg,
            ));
        } else {
            out.push(heading("Model"));
            let name = info.model.as_ref().map(|m| {
                if m.name.is_empty() {
                    m.id.clone()
                } else {
                    m.name.clone()
                }
            });
            let by = info
                .model
                .as_ref()
                .and_then(|m| m.provider_name.clone())
                .unwrap_or_else(|| provider_name(&info.provider));
            let mut spans = vec![match name {
                Some(name) => Span::styled(name, fg.add_modifier(Modifier::BOLD)),
                None => Span::styled("Not recorded", muted),
            }];
            spans.push(Span::styled(format!("  {by}"), muted));
            if self.headless {
                spans.push(Span::styled(" · Headless", muted));
            }
            if let Some(effort) = info.model.as_ref().and_then(|m| m.effort.clone()) {
                spans.push(Span::styled(format!(" · {effort} effort"), fg));
            }
            out.push(Line::from(spans));
            if let Some(detail) = info.model.as_ref().and_then(|m| m.detail.clone()) {
                out.push(Line::styled(detail, muted));
            }
            if let Some(logins) = logins_line(&info.logins) {
                out.push(Line::styled(format!("Logins · {logins}"), muted));
            }
            out.push(Line::default());
            out.push(heading("Context"));
            let mut line = Vec::new();
            if let Some((used, Some(window))) = info.context {
                line.push(meter(percent_of(used, window), 24));
                line.push(Span::raw("  "));
            }
            line.push(Span::styled(
                context_line(info.context),
                if info.context.is_some() { fg } else { muted },
            ));
            out.push(Line::from(line));
            out.push(Line::default());
            out.push(heading("This session"));
            match &info.session {
                None => out.push(Line::styled("Not recorded", muted)),
                Some(s) => {
                    let stat = |label: &str, value: String| {
                        vec![
                            Span::styled(format!("{label:<12}"), muted),
                            Span::styled(format!("{value:<10}"), fg),
                        ]
                    };
                    let mut output = stat("Output", tokens(s.output));
                    if let Some(r) = s.reasoning.filter(|r| *r > 0) {
                        output.push(Span::styled(
                            format!("of which reasoning {}", tokens(r)),
                            muted,
                        ));
                    }
                    let mut first = stat("Input", tokens(s.input));
                    first.extend(stat("Responses", whole(s.responses)));
                    out.push(Line::from(first));
                    out.push(Line::from(output));
                    let mut cache = stat("Cache read", tokens(s.cache_read));
                    cache.extend(stat("Cache write", tokens(s.cache_write)));
                    out.push(Line::from(cache));
                    if let Some(cost) = s.cost_usd {
                        out.push(Line::from(stat("Cost", dollars(cost))));
                    }
                }
            }
            if !info.limits.is_empty() || info.plan.is_some() || info.credits.is_some() {
                out.push(Line::default());
                out.push(heading("Limits"));
                for limit in &info.limits {
                    let percent = limit.used_percent.round().max(0.0) as u64;
                    let label = match &limit.scope {
                        Some(scope) => format!("{} · {scope}", limit.name),
                        None => limit.name.clone(),
                    };
                    let mut spans = vec![
                        Span::styled(format!("{label:<22}"), fg),
                        meter(percent, 16),
                        Span::styled(format!("  {percent}% used"), fg),
                    ];
                    if let Some(at) = limit.resets_at_ms {
                        let left = vendetta_kit::words::countdown(at, now_ms);
                        let text = if left == "now" {
                            "resets now".to_owned()
                        } else {
                            format!("resets in {left}")
                        };
                        spans.push(Span::styled(format!(" · {text}"), muted));
                    }
                    let age = match limit.as_of_ms {
                        Some(at) => format!(" · as of {}", recorded_ago(at, now_ms)),
                        None => " · age unknown".into(),
                    };
                    spans.push(Span::styled(age, muted));
                    out.push(Line::from(spans));
                }
                if info.limits.is_empty() {
                    let why = "No limits yet: they come with the next answer";
                    out.push(Line::styled(why, muted));
                }
                if let Some(plan) = &info.plan {
                    out.push(Line::from(vec![
                        Span::styled(format!("{:<12}", "Plan"), muted),
                        Span::styled(vendetta_kit::words::plan_name(plan), fg),
                    ]));
                }
                if let Some(credits) = &info.credits {
                    out.push(Line::from(vec![
                        Span::styled(format!("{:<12}", "Credits"), muted),
                        Span::styled(credits.clone().unwrap_or_else(|| "Unlimited".into()), fg),
                    ]));
                }
            }
        }
        out.push(Line::default());
        let mut source = format!("Updated {}", recorded_ago(*read_at, now_ms));
        if error.is_some() {
            source = format!("Not updated since {}", recorded_ago(*read_at, now_ms));
        }
        if info.supported {
            source.push_str(" · from the agent's own records");
            if let Some(at) = info.as_of_ms {
                source.push_str(&format!(" · as of {}", recorded_ago(at, now_ms)));
            }
        }
        out.push(Line::styled(source, muted));
        let mut hints = vec!["r refresh"];
        if choices.is_some() {
            hints.push("m switch model");
            if choices.is_some_and(|c| !c.efforts.is_empty()) {
                hints.push("e switch effort");
            }
        }
        if !logins.is_empty() {
            hints.push("l switch login");
        }
        hints.push("Esc close");
        out.push(Line::styled(hints.join(" · "), muted));
        out
    }

    fn picker_lines(
        &self,
        picking: &Picking,
        info: Option<&Info>,
        choices: Option<&Choices>,
        logins: &[KitLoginEntry],
    ) -> Vec<Line<'static>> {
        let fg = Style::default().fg(FG);
        let muted = Style::default().fg(MUTED);
        let row = |label: String, selected: bool, current: bool| {
            let mark = if current { " (now)" } else { "" };
            Line::styled(
                format!("{} {label}{mark}", if selected { "›" } else { " " }),
                if selected {
                    Style::default().fg(BLUE).add_modifier(Modifier::BOLD)
                } else {
                    fg
                },
            )
        };
        let model = info.and_then(|i| i.model.as_ref());
        let mut out = Vec::new();
        match (picking, choices) {
            (Picking::Typed(typed), _) => {
                out.push(Line::styled("Switch model to", muted));
                out.push(Line::styled(format!("{typed}▏"), fg));
                if let Some(problem) = model_problem(typed) {
                    out.push(Line::styled(problem, Style::default().fg(RED)));
                }
                out.push(Line::default());
                out.push(Line::styled("Enter switch · Esc back", muted));
            }
            (Picking::Model { at }, Some(choices)) => {
                out.push(Line::styled("Switch model", muted));
                for (index, (id, name)) in choices.models.iter().enumerate() {
                    out.push(row(
                        name.clone(),
                        index == *at,
                        model.is_some_and(|m| &m.id == id),
                    ));
                }
                out.push(row("Other…".into(), *at == choices.models.len(), false));
                out.push(Line::default());
                out.push(Line::styled("↑↓ choose · Enter switch · Esc back", muted));
            }
            (Picking::Effort { at }, Some(choices)) => {
                out.push(Line::styled("Switch effort", muted));
                for (index, effort) in choices.efforts.iter().enumerate() {
                    let now = model.and_then(|m| m.effort.as_deref()) == Some(effort.as_str());
                    out.push(row(effort.clone(), index == *at, now));
                }
                out.push(Line::default());
                out.push(Line::styled("↑↓ choose · Enter switch · Esc back", muted));
            }
            (Picking::Login { at }, _) => {
                out.push(Line::styled("Switch login", muted));
                for (index, login) in logins.iter().enumerate() {
                    out.push(row(login.label.clone(), index == *at, login.selected));
                }
                if let Some(why) = logins.get(*at).and_then(|login| login.reason.clone()) {
                    out.push(Line::styled(why, Style::default().fg(RED)));
                }
                out.push(Line::default());
                out.push(Line::styled(vendetta_kit::logins::RESTARTS, muted));
                out.push(Line::styled("↑↓ choose · Enter switch · Esc back", muted));
            }
            _ => {}
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tokens_read_briefly_and_never_round_up() {
        assert_eq!(tokens(340), "340");
        assert_eq!(tokens(12_345), "12.3k");
        assert_eq!(tokens(713_999), "713k");
        assert_eq!(tokens(2_399_999), "2.3M");
        assert_eq!(tokens(1_000_000), "1M");
        assert_eq!(whole(3848), "3,848");
        assert_eq!(whole(100), "100");
    }

    #[test]
    fn the_reply_is_read_as_the_apps_read_it() {
        let info = parse(&json!({
            "provider": "claude", "as_of_ms": 5,
            "model": {"id": "opus", "name": "Opus 5.5", "effort": "high"},
            "context": {"used": 713_000, "window": 1_000_000},
            "session": {"input": 1200, "output": 3400, "reasoning": 100, "responses": 7},
            "limits": [{"name": "Weekly", "scope": "Opus", "used_percent": 41.6}, {"name": "bad"}],
            "plan": "max 20x", "credits": {"unlimited": true},
        }))
        .unwrap();
        assert_eq!(info.model.as_ref().unwrap().effort.as_deref(), Some("high"));
        assert_eq!(context_line(info.context), "713k of 1M tokens · 71%");
        assert_eq!(info.limits.len(), 1);
        assert_eq!(info.credits, Some(None));
        assert!(info.supported);
        assert!(parse(&json!({"model": {}})).is_none());
        assert_eq!(context_line(None), "Not recorded");
    }

    #[test]
    fn a_wrapped_line_keeps_the_keys_in_the_box() {
        let info = parse(&json!({
            "provider": "omp", "model": {"id": "m", "name": "m"},
            "logins": [
                {"provider": "claude", "source": "own"},
                {"provider": "codex", "source": "own"},
                {"provider": "google", "source": "own"},
                {"provider": "native", "source": "own"},
            ],
        }))
        .unwrap();
        let read = (info, 0);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 40)).unwrap();
        terminal
            .draw(|frame| {
                let lines = UsageDialog::new("t1", false).lines(Some(&read), None, None, &[], 0);
                UsageDialog::draw(frame, "P", lines)
            })
            .unwrap();
        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(screen.contains("r refresh"), "{screen}");
    }

    #[test]
    fn a_change_says_what_it_runs_on_now_or_after_the_turn() {
        assert_eq!(
            summary(
                &json!({"effort": "low", "queued": false, "saved": true}),
                "x"
            )
            .as_deref(),
            Some("Now on low effort")
        );
        assert_eq!(
            summary(&json!({"model": "m1", "queued": true, "saved": false}), "x").as_deref(),
            Some("Switches to m1 when this turn ends")
        );
        assert_eq!(
            summary(
                &json!({"model": "m1", "queued": false, "saved": false, "switching": true}),
                "x"
            )
            .as_deref(),
            Some("The agent is still switching; its details show the new model once it has.")
        );
        assert!(summary(&json!({}), "x").is_none());
        assert_eq!(
            model_problem("two words"),
            Some("A model name is one word.")
        );
        assert_eq!(
            model_problem("-x"),
            Some("A model name cannot start with -.")
        );
        assert_eq!(model_problem("gpt-9"), None);
    }

    #[test]
    fn m_picks_a_model_or_types_one_and_e_an_effort() {
        let choices = Choices {
            models: vec![("a".into(), "Alpha".into()), ("b".into(), "Beta".into())],
            efforts: vec!["low".into(), "high".into()],
        };
        let key = |c| KeyEvent::new(c, KeyModifiers::empty());
        let mut view = UsageDialog::new("t1", false);
        // Nothing to switch when the provider doesn't change it live.
        assert_eq!(view.key(key(KeyCode::Char('m')), None, &[]), Asked::Stay);
        assert!(view.picking.is_none());
        view.key(key(KeyCode::Char('m')), Some(&choices), &[]);
        view.key(key(KeyCode::Down), Some(&choices), &[]);
        assert_eq!(
            view.key(key(KeyCode::Enter), Some(&choices), &[]),
            Asked::Choose {
                model: "b".into(),
                effort: String::new()
            }
        );
        // Other… types any model.
        view.key(key(KeyCode::Char('m')), Some(&choices), &[]);
        for _ in 0..3 {
            view.key(key(KeyCode::Down), Some(&choices), &[]);
        }
        view.key(key(KeyCode::Enter), Some(&choices), &[]);
        for c in "a b".chars() {
            view.key(key(KeyCode::Char(c)), Some(&choices), &[]);
        }
        // One word only.
        assert_eq!(
            view.key(key(KeyCode::Enter), Some(&choices), &[]),
            Asked::Stay
        );
        view.key(key(KeyCode::Backspace), Some(&choices), &[]);
        view.key(key(KeyCode::Backspace), Some(&choices), &[]);
        assert_eq!(
            view.key(key(KeyCode::Enter), Some(&choices), &[]),
            Asked::Choose {
                model: "a".into(),
                effort: String::new()
            }
        );
        view.key(key(KeyCode::Char('e')), Some(&choices), &[]);
        view.key(key(KeyCode::Down), Some(&choices), &[]);
        assert_eq!(
            view.key(key(KeyCode::Enter), Some(&choices), &[]),
            Asked::Choose {
                model: String::new(),
                effort: "high".into()
            }
        );
        assert_eq!(view.key(key(KeyCode::Char('r')), None, &[]), Asked::Refresh);
        assert_eq!(view.key(key(KeyCode::Esc), None, &[]), Asked::Close);
    }
}
