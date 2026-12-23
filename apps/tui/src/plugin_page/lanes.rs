//! Kanban lanes, card stacking, agent cards, team disclosures, and inline secret prompts.

use super::*;

impl View {
    pub(super) fn draw_lanes(
        &self,
        buf: &mut Buffer,
        area: Rect,
        key: &str,
        node: &Value,
        look: &Look,
    ) {
        let lanes: Vec<String> = self
            .children(node, "children", look)
            .into_iter()
            .filter(|lane| self.page.nodes[lane]["kind"] == "lane")
            .collect();
        if lanes.is_empty() {
            return;
        }
        if !self.narrow.get() {
            let parts = Layout::horizontal(
                lanes
                    .iter()
                    .map(|_| Constraint::Fill(1))
                    .collect::<Vec<_>>(),
            )
            .spacing(1)
            .split(area);
            for (lane, part) in lanes.iter().zip(parts.iter()) {
                self.draw_lane(buf, *part, lane, &self.page.nodes[lane], look, true);
            }
            return;
        }
        // Narrow: tabs with counts, and the open lane under them.
        let open = self.open_lane(key, &lanes, look);
        let mut spans = Vec::new();
        for lane in &lanes {
            let node = &self.page.nodes[lane];
            let title = match text(&node["tab_title"]) {
                "" => text(&node["title"]),
                title => title,
            };
            let count = self.count(lane, node, look);
            let count = if node["count"] != "none" && (node["tab_count"] != false || count > 0) {
                format!(" {count}")
            } else {
                String::new()
            };
            let style = if *lane == open {
                Style::default().fg(BLUE).underlined()
            } else {
                Style::default().fg(MUTED)
            };
            spans.push(Span::styled(format!(" {title}{count} "), style));
        }
        render(
            buf,
            Paragraph::new(Line::from(spans)),
            Rect { height: 1, ..area },
        );
        let rest = Rect {
            y: area.y + 1,
            height: area.height.saturating_sub(1),
            ..area
        };
        self.draw_lane(buf, rest, &open, &self.page.nodes[&open], look, false);
    }

    /// The lane a narrow page shows: the one chosen, else the page's `open`.
    pub(super) fn open_lane(&self, lanes_key: &str, lanes: &[String], look: &Look) -> String {
        if let Some(lane) = self.lane.as_ref().filter(|lane| lanes.contains(lane)) {
            return lane.clone();
        }
        // The focused card's lane, then the page's.
        if let Some(focus) = &self.focus
            && let Some((lane, _)) = self
                .lanes(look)
                .into_iter()
                .find(|(_, cards)| cards.contains(focus))
        {
            return lane;
        }
        let named = text(&self.page.nodes[lanes_key]["open"]);
        lanes
            .iter()
            .find(|lane| *lane == named)
            .unwrap_or(&lanes[0])
            .clone()
    }

    pub(super) fn draw_lane(
        &self,
        buf: &mut Buffer,
        area: Rect,
        key: &str,
        node: &Value,
        look: &Look,
        titled: bool,
    ) {
        let mut area = area;
        if titled {
            let glyph = state(text(&node["state"]));
            let color = tone(&node["tone"]).unwrap_or(match glyph {
                Some(state) => state_color(Some(state)),
                None => MUTED,
            });
            let mut spans = vec![
                Span::styled(
                    format!("{} ", state_icon(glyph, look.icons)),
                    Style::default().fg(color),
                ),
                Span::styled(text(&node["title"]).to_owned(), Style::default().fg(FG)),
            ];
            if node["count"] != "none" {
                spans.push(Span::styled(
                    format!(" {}", self.count(key, node, look)),
                    Style::default().fg(MUTED),
                ));
            }
            render(
                buf,
                Paragraph::new(Line::from(spans)),
                Rect { height: 1, ..area },
            );
            area.y += 1;
            area.height = area.height.saturating_sub(1);
        }
        let children = self.children(node, "children", look);
        let cards = self.cards(key, look);
        let footer = self.children(node, "footer", look);
        let footer_rows: u16 = footer
            .iter()
            .map(|child| match self.height(child, look) {
                Height::Rows(rows) => rows,
                Height::Fill => 3,
            })
            .sum();
        let body = Rect {
            height: area.height.saturating_sub(footer_rows),
            ..area
        };
        if children.is_empty() {
            render(
                buf,
                Paragraph::new(Line::styled(
                    text(&node["empty"]).to_owned(),
                    Style::default().fg(MUTED),
                )),
                Rect { height: 1, ..body },
            );
        } else {
            // Its cards with their open trees, and anything else it holds.
            let mut drawn: Vec<(String, u16)> = Vec::new();
            for child in &children {
                if self.page.nodes[child]["kind"] == "agent" {
                    // A card shown in an open tree above stays there.
                    if let Some(at) = cards
                        .iter()
                        .position(|(card, depth)| card == child && *depth == 0)
                    {
                        let end = cards[at + 1..]
                            .iter()
                            .position(|(_, depth)| *depth == 0)
                            .map_or(cards.len(), |next| at + 1 + next);
                        drawn.extend(cards[at..end].iter().cloned());
                    }
                } else {
                    drawn.push((child.clone(), 0));
                }
            }
            self.draw_cards(buf, body, key, &drawn, look);
        }
        let mut y = area.y + body.height;
        for child in footer {
            let rows = match self.height(&child, look) {
                Height::Rows(rows) => rows,
                Height::Fill => 3,
            };
            let at = Rect {
                y,
                height: rows.min(area.bottom().saturating_sub(y)),
                ..area
            };
            self.draw_node(buf, at, &child, look);
            y += rows;
        }
    }

    /// A lane's children from its first one shown, which moves to keep the
    /// focus in view, with a line saying how many more lie above or below.
    fn draw_cards(
        &self,
        buf: &mut Buffer,
        area: Rect,
        lane: &str,
        entries: &[(String, u16)],
        look: &Look,
    ) {
        let children: Vec<&String> = entries.iter().map(|(key, _)| key).collect();
        let heights: Vec<u16> = children
            .iter()
            .map(|child| match self.height(child, look) {
                Height::Rows(rows) => rows,
                Height::Fill => 3,
            })
            .collect();
        let mut first = self
            .scroll
            .borrow()
            .get(lane)
            .copied()
            .unwrap_or(0)
            .min(children.len().saturating_sub(1));
        let focused = self
            .focus
            .as_ref()
            .and_then(|focus| children.iter().position(|child| *child == focus));
        // Room for a line above and below when they say more.
        let fits = |from: usize, to: usize| {
            let more_above = u16::from(from > 0);
            let below = u16::from(to + 1 < children.len());
            heights[from..=to].iter().sum::<u16>() + more_above + below <= area.height
        };
        if let Some(focused) = focused {
            if focused < first {
                first = focused;
            }
            while first < focused && !fits(first, focused) {
                first += 1;
            }
        }
        self.scroll.borrow_mut().insert(lane.to_owned(), first);
        let mut y = area.y;
        if first > 0 {
            render(
                buf,
                Paragraph::new(Line::styled(
                    format!("  ↑ {} more", first),
                    Style::default().fg(MUTED),
                )),
                Rect::new(area.x, y, area.width, 1),
            );
            y += 1;
        }
        for (index, child) in children.iter().enumerate().skip(first) {
            let rows = heights[index];
            let last = index + 1 == children.len();
            let room = area.bottom().saturating_sub(y + u16::from(!last));
            if rows > room {
                let rest = children.len() - index;
                render(
                    buf,
                    Paragraph::new(Line::styled(
                        format!("  ↓ {rest} more"),
                        Style::default().fg(MUTED),
                    )),
                    Rect::new(area.x, area.bottom().saturating_sub(1), area.width, 1),
                );
                break;
            }
            // A tree's member, indented beneath its manager, the card above
            // at one level less.
            let depth = entries[index].1;
            let indent = (depth * 2).min(area.width / 2);
            *self.beneath.borrow_mut() = (depth > 0)
                .then(|| {
                    entries[..index]
                        .iter()
                        .rev()
                        .find(|(_, above)| *above < depth)
                })
                .flatten()
                .and_then(|(manager, _)| self.page.nodes.get(manager))
                .map(|manager| text(&manager["agent"]["conversation_key"]).to_owned());
            self.draw_node(
                buf,
                Rect::new(area.x + indent, y, area.width - indent, rows),
                child,
                look,
            );
            self.beneath.borrow_mut().take();
            y += rows;
        }
    }

    pub(super) fn card_height(&self, key: &str, node: &Value, look: &Look) -> u16 {
        let agent = &node["agent"];
        if let Some(ask) = look.asks.get(text(&agent["conversation_key"])) {
            // Its title, its project and provider, the request, and a gap.
            let more = if self.focused(key) { ask_rows(ask) } else { 0 };
            return 2 + 1 + more + 1;
        }
        let request = look.request.filter(|_| self.focused(key));
        // What an approval asks takes one row, and whose it is and what else waits one above.
        let said = request.is_some_and(|request| request.under.is_some());
        let over = request.is_some_and(|request| request.over().is_some());
        let detail = u16::from(said || !detail_of(agent).is_empty()) + u16::from(over);
        let answers = u16::from(self.focused(key) && look.answers.is_some());
        let team = u16::from(self.has_tree(key, look));
        // Its title, its project and provider, what it does, its team, and a gap.
        2 + detail + answers + team + 1
    }

    /// The chooser's agent card: the state glyph, title, and age; its
    /// project's mark, provider, team, and mute; what it asks or does; and,
    /// focused, the answers it can take here.
    pub(super) fn draw_card(
        &self,
        buf: &mut Buffer,
        area: Rect,
        key: &str,
        node: &Value,
        look: &Look,
    ) {
        let agent = &node["agent"];
        let focused = self.focused(key);
        let width = usize::from(area.width.saturating_sub(1));
        let glyph = state(text(&agent["state"]));
        let icon = state_icon(glyph, look.icons);
        let provider = text(&agent["provider"]);
        let named;
        let title = match text(&agent["title"]) {
            "" => {
                named = crate::harnesses::name(provider);
                &named
            }
            title => title,
        };
        let age = ago(agent_since(agent), look.now);
        let tags = match self.beneath.borrow().as_deref() {
            Some(manager) => look
                .teams
                .tags_beneath(text(&agent["conversation_key"]), manager),
            None => look.teams.tags(text(&agent["conversation_key"])),
        };
        let room = width.saturating_sub(dialog::width(icon) + 2 + dialog::width(&age));
        let fitted = team::fit(
            &dialog::one_line(title),
            tags.manager,
            "",
            tags.member.as_deref(),
            room,
        );
        let gap =
            width.saturating_sub(dialog::width(icon) + 1 + fitted.width() + dialog::width(&age));
        let mut first = vec![
            Span::styled(if focused { "▌" } else { " " }, Style::default().fg(BLUE)),
            Span::styled(format!("{icon} "), Style::default().fg(state_color(glyph))),
        ];
        first.extend(tag_spans(fitted, Style::default().fg(FG)));
        first.push(Span::raw(" ".repeat(gap)));
        first.push(Span::styled(age, Style::default().fg(MUTED)));
        let mut second = vec![Span::raw(" ")];
        let project = serde_json::json!({
            "name": agent["project"],
            "person": agent["shared"]["person"],
        });
        if let Some((name, color)) = look.project(&project) {
            let name = vendetta_app_wire::project_title(&name, agent["shared"]["by"].as_str());
            second.push(Span::styled("▍", Style::default().fg(color)));
            second.push(Span::styled(
                format!("{} ", dialog::head(&name, width / 2)),
                Style::default().fg(MUTED),
            ));
        }
        let (badge, badge_color) = look.icons.badge(provider);
        second.push(Span::styled(format!("{badge} "), badge_color));
        if agent["muted"] == true {
            second.push(Span::styled(
                format!("{} ", look.icons.get(Icon::Muted)),
                Style::default().fg(MUTED),
            ));
        }
        if let Some(schedule) = agent["schedule"].as_str() {
            second.push(Span::styled(
                format!("{} {schedule}", look.icons.get(Icon::Clock)),
                Style::default().fg(MUTED),
            ));
        }
        let mut lines = vec![Line::from(first), Line::from(second)];
        let request = look.request.filter(|_| focused);
        let said = request.and_then(|request| request.under.as_deref());
        let detail = said.map_or_else(|| detail_of(agent), str::to_owned);
        let asking = !look.asks.contains_key(text(&agent["conversation_key"]));
        if let Some(over) = request
            .and_then(|request| request.over())
            .filter(|_| asking)
        {
            let over = dialog::one_line(&over);
            lines.push(Line::styled(
                format!(" {}", dialog::head(&over, width.saturating_sub(1))),
                Style::default().fg(MUTED),
            ));
        }
        if focused {
            self.said.set(false);
        }
        if let Some(ask) = look.asks.get(text(&agent["conversation_key"])) {
            ask_lines(&mut lines, ask, focused, width, look);
        } else if !detail.is_empty() {
            let detail = dialog::one_line(&detail);
            let room = width.saturating_sub(1);
            if said.is_some() {
                let above = lines.len() as u16;
                self.said
                    .set(area.height > above + 1 && dialog::width(&detail) <= room);
            }
            lines.push(Line::styled(
                format!(" {}", dialog::head(&detail, room)),
                Style::default().fg(if matches!(glyph, Some(Shown::Input | Shown::Approval)) {
                    FG
                } else {
                    MUTED
                }),
            ));
        }
        if !look.asks.contains_key(text(&agent["conversation_key"])) && self.has_tree(key, look) {
            lines.push(self.disclosure(key, look));
        }
        if focused
            && !look.asks.contains_key(text(&agent["conversation_key"]))
            && let Some(answers) = &look.answers
        {
            let mut spans = vec![Span::raw(" ")];
            // An approval cut here is read in full before it is allowed.
            let cut = said.is_some() && !self.said.get();
            for (index, answer) in answers.iter().enumerate() {
                let more = if cut && index == 0 { "…" } else { "" };
                spans.push(Span::styled(
                    format!("{}", index + 1),
                    Style::default().fg(BLUE),
                ));
                spans.push(Span::styled(
                    format!(" {answer}{more}  "),
                    Style::default().fg(FG),
                ));
            }
            lines.push(Line::from(spans));
        }
        let lines: Vec<Line> = if focused {
            lines
                .into_iter()
                .map(|line| line.style(Style::default().bg(SURFACE)))
                .collect()
        } else {
            lines
        };
        let card = Rect {
            height: area.height.saturating_sub(1),
            ..area
        };
        render(buf, Paragraph::new(lines), card);
        self.drawn.borrow_mut().push((key.to_owned(), card));
    }

    /// A card's team disclosure: open or closed, how many members its tree
    /// has at any depth, and how many of them work, as the kit counts them.
    fn disclosure(&self, key: &str, look: &Look) -> Line<'static> {
        let open = self.open_trees.contains(key);
        let tree = self.visible.trees.get(key).copied().unwrap_or_default();
        let working = tree.working;
        let members = match tree.members {
            1 => "1 member".to_owned(),
            count => format!("{count} members"),
        };
        let mut spans = vec![
            Span::raw(" "),
            Span::styled(
                format!(
                    "{} ",
                    look.icons.get(if open {
                        Icon::Expanded
                    } else {
                        Icon::Collapsed
                    })
                ),
                Style::default().fg(BLUE),
            ),
            Span::styled(members, Style::default().fg(MUTED)),
        ];
        if working > 0 {
            spans.push(Span::styled(
                format!(" · {working} working"),
                Style::default().fg(GREEN),
            ));
        }
        Line::from(spans)
    }
}

/// A secrets request's answers per row on its card.
const ASK_ANSWERS_PER_ROW: usize = 2;
/// A confirmation's changes its card lists; the rest are counted.
const ASK_DETAILS: usize = 6;

/// The rows a focused card's request takes below its headline: what and
/// where, the time left, the agent's reason and command, its answers, and
/// how many more wait.
fn ask_rows(ask: &crate::secrets_ui::Ask) -> u16 {
    let answers = ask.answers.len().div_ceil(ASK_ANSWERS_PER_ROW);
    (2 + ask.details.len().min(ASK_DETAILS)
        + usize::from(ask.details.len() > ASK_DETAILS)
        + usize::from(ask.reason.is_some())
        + usize::from(ask.command.is_some())
        + answers
        + usize::from(ask.more > 0)) as u16
}

/// An agent's open secrets request on its card: unfocused, what it asks
/// for; focused, also where, the agent's words, and the answers by number.
fn ask_lines(
    lines: &mut Vec<Line<'static>>,
    ask: &crate::secrets_ui::Ask,
    focused: bool,
    width: usize,
    look: &Look,
) {
    // The lock: a password manager's item.
    let icon = look.icons.get(Icon::Untrusted);
    lines.push(Line::from(vec![
        Span::styled(format!(" {icon} "), Style::default().fg(YELLOW)),
        Span::styled(
            dialog::head(
                &dialog::one_line(&ask.headline),
                width.saturating_sub(dialog::width(icon) + 2),
            ),
            Style::default().fg(YELLOW),
        ),
    ]));
    if !focused {
        return;
    }
    let indent = dialog::width(icon) + 2;
    let room = width.saturating_sub(indent);
    let pad = " ".repeat(indent);
    let left = crate::secrets_ui::left(ask.expires_ms, look.now.timestamp_millis());
    for words in [ask.place.as_str(), left.as_str()] {
        lines.push(Line::styled(
            format!("{pad}{}", dialog::head(&dialog::one_line(words), room)),
            Style::default().fg(MUTED),
        ));
    }
    // A confirmation's changes, in the worker's words.
    for detail in ask.details.iter().take(ASK_DETAILS) {
        lines.push(Line::styled(
            format!("{pad}{}", dialog::head(&dialog::one_line(detail), room)),
            Style::default().fg(FG),
        ));
    }
    if ask.details.len() > ASK_DETAILS {
        lines.push(Line::styled(
            format!(
                "{pad}{} more: vendetta secret requests",
                ask.details.len() - ASK_DETAILS
            ),
            Style::default().fg(MUTED),
        ));
    }
    // The agent's own words: quoted, and its command as a command.
    if let Some(reason) = &ask.reason {
        lines.push(Line::from(vec![
            Span::raw(pad.clone()),
            Span::styled(
                dialog::head(&format!("“{}”", dialog::one_line(reason)), room),
                Style::default().fg(FG).italic(),
            ),
        ]));
    }
    if let Some(command) = &ask.command {
        lines.push(Line::from(vec![
            Span::raw(pad.clone()),
            Span::styled("$ ", Style::default().fg(MUTED)),
            Span::styled(
                dialog::head(&dialog::one_line(command), room.saturating_sub(2)),
                Style::default().fg(FG),
            ),
        ]));
    }
    for (row, answers) in ask.answers.chunks(ASK_ANSWERS_PER_ROW).enumerate() {
        let mut spans = vec![Span::raw(pad.clone())];
        for (index, answer) in answers.iter().enumerate() {
            let number = row * ASK_ANSWERS_PER_ROW + index + 1;
            spans.push(Span::styled(format!("{number}"), Style::default().fg(BLUE)));
            let color = if answer == "Deny" { RED } else { FG };
            spans.push(Span::styled(
                format!(" {answer}  "),
                Style::default().fg(color),
            ));
        }
        lines.push(Line::from(spans));
    }
    if ask.more > 0 {
        let plural = if ask.more == 1 { "" } else { "s" };
        lines.push(Line::styled(
            format!("{pad}{} more request{plural} after this", ask.more),
            Style::default().fg(MUTED),
        ));
    }
}

/// What a card says it does: its question or approval, the tool it runs,
/// or its last reply.
fn detail_of(agent: &Value) -> String {
    let detail = text(&agent["detail"]);
    if !detail.is_empty() {
        return detail.to_owned();
    }
    agent["peek"]
        .as_array()
        .and_then(|peek| peek.last())
        .map(|message| {
            let said = text(&message["text"]);
            if message["owner"] != true {
                return said.to_owned();
            }
            // A shared conversation's prompt names its sender.
            match crate::sandboxes_ui::sender(text(&agent["process_key"]), said) {
                Some((name, rest)) => format!("› {name}: {rest}"),
                None => format!("› {said}"),
            }
        })
        .unwrap_or_default()
}

/// A fitted name with its team's tags, the name in `style`.
pub(crate) fn tag_spans(fitted: team::Fitted, style: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if !fitted.manager.is_empty() {
        spans.push(Span::styled(
            fitted.manager,
            Style::default().fg(crate::ui::MANAGER),
        ));
    }
    spans.push(Span::styled(fitted.name, style));
    if !fitted.member.is_empty() {
        spans.push(Span::styled(
            fitted.member,
            Style::default().fg(crate::ui::MEMBER),
        ));
    }
    spans
}
