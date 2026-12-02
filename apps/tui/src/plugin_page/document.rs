//! A page without lanes, drawn as a document: its nodes flattened to rows
//! that scroll, the focus moving from row to row and, in a diff, from line to
//! line. Code changes draw here (docs/dev/plugin-ui-diffs.md): a file tree, files
//! that fold, hunks unified with their numbers, threads under their lines, and
//! the owner's mark drafts beside the lines they mark. Any other node draws as
//! it would on a page with lanes, and its rows join the document.
use super::{Act, Height, Look, On, View, figures, on, render, strings, text, tone};
use crate::dialog::{self, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW};
use ratatui::layout::Position;
use ratatui::{prelude::*, widgets::Paragraph};
use serde_json::Value;
use std::{collections::HashMap, rc::Rc};
use vendetta_kit::diffs::{self, HunkStart, TreeRow};

/// A file's item for its "Open the whole file" row.
pub(crate) const OPEN_FILE: usize = usize::MAX;
const ADD_BG: Color = Color::Rgb(30, 52, 40);
const DEL_BG: Color = Color::Rgb(62, 34, 44);
const PICKED_BG: Color = Color::Rgb(54, 64, 98);
/// The most rows one node draws as, so no page grows without bound.
const MOST_ROWS: usize = 200_000;
/// How tall a node that fills draws in a document.
const FILL_ROWS: u16 = 12;
/// How far a heading section's children sit in from its title line.
const INDENT: u16 = 5;
/// A heading's title column, so most terminals' subtitles line up.
const TITLE_COLUMN: usize = 8;
/// Between a heading's title, subtitle, and meters, and a grid's cells.
const GAP: usize = 3;

/// A place that takes the focus in a document: a node, and for some an
/// item within it (a hunk's line, a tree's file, a control's option).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub key: String,
    pub item: Option<usize>,
    pub x: u16,
    pub width: u16,
    pub height: u16,
}

/// One row of a document.
#[derive(Clone, Debug, Default)]
pub(crate) struct Row {
    pub line: Line<'static>,
    pub targets: Vec<Target>,
    /// In a file's body: the row of its header, which stays on top.
    pub file: Option<usize>,
}

/// The rows last built, and for what.
#[derive(Default)]
pub(crate) struct Built {
    key: Option<(u64, u16, bool, i64)>,
    pub rows: Rc<Vec<Row>>,
}

fn status_letter(status: &str) -> (&'static str, Color) {
    match status {
        "added" => ("A", GREEN),
        "deleted" => ("D", RED),
        "renamed" => ("R", BLUE),
        "binary" => ("B", MUTED),
        "staged" => ("S", GREEN),
        "unstaged" => ("U", YELLOW),
        "untracked" => ("?", MUTED),
        _ => ("M", YELLOW),
    }
}

fn reason_word(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "lockfile" => "Lockfile",
        "generated" => "Generated",
        "large" => "Large",
        "binary" => "Binary",
        _ => return None,
    })
}

/// Code as one row shows it: tabs as four spaces, control characters as `?`.
fn code(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\t' => shown.push_str("    "),
            character if character.is_control() => shown.push('?'),
            character => shown.push(character),
        }
    }
    shown
}

/// `text` in lines of at most `width` columns, broken between words.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            let word = dialog::one_line(word).into_owned();
            let room = dialog::width(&line) + usize::from(!line.is_empty());
            if !line.is_empty() && room + dialog::width(&word) > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            let mut rest = word.as_str();
            while dialog::width(rest) > width {
                let head = dialog::head(rest, width);
                let taken = head.trim_end_matches('…').len().max(1);
                lines.push(rest[..taken].to_owned());
                rest = &rest[taken..];
            }
            line.push_str(rest);
        }
        lines.push(line);
    }
    lines
}

/// A row moved `by` columns right, with what takes the focus in it.
fn indented(mut row: Row, by: u16) -> Row {
    if row.line.width() > 0 {
        row.line
            .spans
            .insert(0, Span::raw(" ".repeat(usize::from(by))));
    }
    for target in &mut row.targets {
        target.x += by;
    }
    row
}

/// A row of plain text in one style.
fn plain(text: impl Into<String>, style: Style) -> Row {
    Row {
        line: Line::styled(text.into(), style),
        ..Row::default()
    }
}

/// A row that takes the focus across its width.
pub(super) fn focusable(line: Line<'static>, key: &str, item: Option<usize>, width: u16) -> Row {
    Row {
        line,
        targets: vec![Target {
            key: key.to_owned(),
            item,
            x: 0,
            width,
            height: 1,
        }],
        file: None,
    }
}

/// A line padded with spaces to `width` columns, so its background reaches
/// the edge.
fn padded(mut line: Line<'static>, width: u16, style: Style) -> Line<'static> {
    let used = line.width();
    if used < usize::from(width) {
        line.spans
            .push(Span::styled(" ".repeat(usize::from(width) - used), style));
    }
    line
}

/// A buffer's rows as lines, each run of one style a span.
fn lines_of(buf: &Buffer) -> Vec<Line<'static>> {
    let area = buf.area;
    (area.top()..area.bottom())
        .map(|y| {
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut run = String::new();
            let mut style = Style::default();
            for x in area.left()..area.right() {
                let cell = &buf[(x, y)];
                let here = cell.style();
                if here != style && !run.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut run), style));
                }
                style = here;
                run.push_str(cell.symbol());
            }
            if !run.is_empty() {
                spans.push(Span::styled(run, style));
            }
            Line::from(spans)
        })
        .collect()
}

impl View {
    /// Whether this page draws as a document: it has no lanes.
    pub(crate) fn is_document(&self, look: &Look) -> bool {
        self.lanes_key(look).is_none()
    }

    /// Whether a file shows its body here: as its `collapsed` says, until
    /// the owner folds or unfolds it.
    pub(crate) fn file_open(&self, key: &str, node: &Value) -> bool {
        self.opened
            .get(key)
            .copied()
            .unwrap_or(node["collapsed"] != true)
    }

    /// Whether the owner's drafts and the page's rows need building again.
    /// Whether a section folds: one published `collapsed`, open or not.
    pub(crate) fn folds(node: &Value) -> bool {
        node["kind"] == "section" && node["collapsed"].is_boolean()
    }

    /// Whether a section that folds shows its children: as its `collapsed`
    /// says, until opened or closed here.
    pub(crate) fn section_open(&self, key: &str, node: &Value) -> bool {
        self.opened
            .get(key)
            .copied()
            .unwrap_or(node["collapsed"] != true)
    }

    /// Opens or closes the focused section that folds; false when the focus
    /// is on none.
    pub(crate) fn toggle_section(&mut self) -> bool {
        let Some(key) = self.focus.clone() else {
            return false;
        };
        let Some(node) = self.page.nodes.get(&key).filter(|node| Self::folds(node)) else {
            return false;
        };
        let open = !self.section_open(&key, node);
        self.opened.insert(key, open);
        self.changed();
        true
    }

    pub(crate) fn changed(&mut self) {
        self.generation += 1;
    }

    fn rows(&self, width: u16, look: &Look) -> Rc<Vec<Row>> {
        let key = (
            self.generation,
            width,
            self.narrow.get(),
            look.now.timestamp() / 30,
        );
        if self.built.borrow().key == Some(key) {
            return self.built.borrow().rows.clone();
        }
        self.building.set(true);
        self.heading_end.set(None);
        self.section_depth.set(0);
        let mut rows = Vec::new();
        self.node_rows(&self.page.root.clone(), width, look, &mut rows, 0);
        self.building.set(false);
        let rows = Rc::new(rows);
        *self.built.borrow_mut() = Built {
            key: Some(key),
            rows: rows.clone(),
        };
        rows
    }

    fn node_rows(&self, key: &str, width: u16, look: &Look, out: &mut Vec<Row>, depth: usize) {
        if out.len() >= MOST_ROWS || depth > 32 {
            return;
        }
        let Some(node) = self.shown(key, look) else {
            return;
        };
        let kind = text(&node["kind"]);
        match kind {
            "stack" if node["style"] == "strip" => self.drawn_rows(key, width, look, out),
            // A picture beside what it shows: the terminal draws no picture, so
            // what it shows stands alone.
            "stack" if node["style"] == "media" => {
                for child in self.children(node, "children", look) {
                    self.node_rows(&child, width, look, out, depth + 1);
                }
            }
            "stack" if node["axis"] == "row" => self.row_of(node, width, look, out, depth),
            "grid" if self.figure_grid(node, look) => self.grid_rows(node, width, look, out),
            // Tiles are a list here: one under another, each with its text.
            "grid" => self.list_rows(node, width, look, out, depth),
            "stack" | "tab" | "sections" => {
                for child in self.children(node, "children", look) {
                    self.node_rows(&child, width, look, out, depth + 1);
                }
            }
            "section" => self.section_rows(key, node, width, look, out, depth),
            "meter" | "sparkline" | "table" => {
                let usable = usize::from(width.saturating_sub(1));
                for line in figures::lines(node, usable, self.narrow.get()) {
                    out.push(Row {
                        line,
                        ..Row::default()
                    });
                }
                // A figure stands apart from what follows; a compact meter is a line.
                if node["style"] != "compact" {
                    out.push(Row::default());
                }
            }
            "tabs" => self.tabs_rows(key, node, width, look, out, depth),
            "list" => self.list_rows(node, width, look, out, depth),
            "row" => {
                let line = self.row_line(key, node, look, true);
                // Its `text` under the title, two lines at most, part of the row.
                let room = usize::from(width).saturating_sub(4);
                let mut under: Vec<String> = wrap(&dialog::one_line(text(&node["text"])), room)
                    .into_iter()
                    .filter(|line| !line.is_empty())
                    .collect();
                // Two lines at most, the second ending in … when there is more.
                if under.len() > 2 {
                    under.truncate(2);
                    let last = &mut under[1];
                    while dialog::width(last) + 1 > room && last.pop().is_some() {}
                    last.push('…');
                }
                let takes = node.get("on").is_some_and(|on| !on.is_null())
                    || node["actions"].as_array().is_some_and(|a| !a.is_empty());
                let mut first = match takes {
                    true => focusable(line, key, None, width),
                    false => Row {
                        line,
                        ..Row::default()
                    },
                };
                if let Some(target) = first.targets.first_mut() {
                    target.height = 1 + under.len() as u16;
                }
                out.push(first);
                let focused = self.focused(key);
                for words in under {
                    let line = Line::from(vec![
                        Span::styled(if focused { "▌" } else { " " }, Style::default().fg(BLUE)),
                        Span::styled(format!("  {words}"), Style::default().fg(MUTED)),
                    ]);
                    out.push(Row {
                        line: if focused {
                            padded(line, width, Style::default().bg(SURFACE))
                        } else {
                            line
                        },
                        ..Row::default()
                    });
                }
            }
            "notice" => {
                let line = self.notice_line(key, node, look);
                let on = node.get("on").is_some_and(|on| !on.is_null());
                if line.width() <= usize::from(width) {
                    out.push(match on {
                        true => focusable(line, key, None, width),
                        false => Row {
                            line,
                            ..Row::default()
                        },
                    });
                    return;
                }
                // Too long for a row: its text wraps under its kicker.
                let kicker = text(&node["kicker"]);
                let color = tone(&node["tone"]).unwrap_or(YELLOW);
                let lead = dialog::width(kicker) + 2;
                let lines = wrap(
                    &dialog::one_line(text(&node["text"])),
                    usize::from(width).saturating_sub(lead + 1),
                );
                for (index, words) in lines.into_iter().enumerate() {
                    let first = if index == 0 {
                        Span::styled(format!(" {kicker} "), Style::default().fg(color).bold())
                    } else {
                        Span::raw(" ".repeat(lead))
                    };
                    let line =
                        Line::from(vec![first, Span::styled(words, Style::default().fg(FG))]);
                    out.push(if on && index == 0 {
                        focusable(line, key, None, width)
                    } else {
                        Row {
                            line,
                            ..Row::default()
                        }
                    });
                }
            }
            "text" => {
                let style = match text(&node["style"]) {
                    "title" => Style::default().fg(FG).bold(),
                    "caption" | "kicker" => Style::default().fg(MUTED),
                    _ => Style::default().fg(FG),
                };
                let style = tone(&node["tone"]).map_or(style, |color| style.fg(color));
                for line in wrap(text(&node["text"]), usize::from(width)) {
                    out.push(plain(line, style));
                }
            }
            "empty" => {
                out.push(plain(
                    text(&node["title"]),
                    Style::default().fg(MUTED).bold(),
                ));
                if !text(&node["text"]).is_empty() {
                    for line in wrap(text(&node["text"]), usize::from(width)) {
                        out.push(plain(line, Style::default().fg(MUTED)));
                    }
                }
            }
            "segmented" => out.push(self.segmented_row(key, node, width)),
            "picker" => self.picker_rows(key, node, width, look, out),
            "file_tree" => self.tree_rows(key, node, width, out),
            "diff_file" => self.file_rows(key, node, width, look, out),
            "diff_hunk" => {
                self.hunk_rows(key, node, None, width, &HashMap::new(), look, out);
            }
            "thread" => self.thread_rows(node, width, 2, look, out),
            "toggle_row" => self.toggle_rows(key, node, width, look, out),
            "usage" => {}
            "filter_bar" if self.narrow.get() => {}
            _ => self.drawn_rows(key, width, look, out),
        }
    }

    /// A section: its title line, then its children while open. A section
    /// with a subtitle, tone, or trailing meters is a heading: a tone dot,
    /// the subtitle beside the title (under it when there is no room), the
    /// compact meters at the end of the line (under it when narrow), and its
    /// children indented beneath; with nothing beneath it, it opens to nothing
    /// and takes no focus. A section in a section is a quieter label.
    fn section_rows(
        &self,
        key: &str,
        node: &Value,
        width: u16,
        look: &Look,
        out: &mut Vec<Row>,
        depth: usize,
    ) {
        let children = self.children(node, "children", look);
        let subtitle = dialog::one_line(text(&node["subtitle"])).into_owned();
        if children.is_empty() && subtitle.is_empty() {
            return;
        }
        let heading = !subtitle.is_empty()
            || tone(&node["tone"]).is_some()
            || node["trailing"]
                .as_array()
                .is_some_and(|keys| !keys.is_empty());
        // A blank line sets it apart from what comes before, but for a
        // heading of one line under another.
        if out.last().is_some_and(|row| row.line.width() > 0)
            && self.heading_end.get() != Some(out.len())
        {
            out.push(Row::default());
        }
        let openable = Self::folds(node) && !children.is_empty();
        let open = !Self::folds(node) || self.section_open(key, node);
        let nested = self.section_depth.get() > 0;
        let lines = if heading {
            self.heading_lines(node, &subtitle, openable, open, width, look)
        } else if openable {
            vec![Line::from(vec![
                Span::raw(" "),
                Span::styled(if open { "▾ " } else { "▸ " }, Style::default().fg(MUTED)),
                Span::styled(
                    text(&node["title"]).to_owned(),
                    Style::default().fg(FG).bold(),
                ),
            ])]
        } else if nested {
            vec![Line::styled(
                text(&node["title"]).to_owned(),
                Style::default().fg(MUTED),
            )]
        } else {
            vec![Line::styled(
                text(&node["title"]).to_owned(),
                Style::default().fg(FG).bold(),
            )]
        };
        let count = lines.len();
        for (index, line) in lines.into_iter().enumerate() {
            if index == 0 && openable {
                let mut row = focusable(line, key, None, width);
                row.targets[0].height = count as u16;
                out.push(row);
            } else {
                out.push(Row {
                    line,
                    ..Row::default()
                });
            }
        }
        if !open || children.is_empty() {
            if count == 1 {
                self.heading_end.set(Some(out.len()));
            }
            return;
        }
        self.section_depth.set(self.section_depth.get() + 1);
        if heading {
            // An open heading stands apart from what it holds.
            out.push(Row::default());
            let mut inner = Vec::new();
            for child in &children {
                self.node_rows(
                    child,
                    width.saturating_sub(INDENT),
                    look,
                    &mut inner,
                    depth + 1,
                );
            }
            out.extend(inner.into_iter().map(|row| indented(row, INDENT)));
        } else {
            for child in &children {
                self.node_rows(child, width, look, out, depth + 1);
            }
        }
        self.section_depth.set(self.section_depth.get() - 1);
    }

    /// A heading section's title line, and the lines under it when its
    /// subtitle or meters do not fit beside the title.
    fn heading_lines(
        &self,
        node: &Value,
        subtitle: &str,
        openable: bool,
        open: bool,
        width: u16,
        look: &Look,
    ) -> Vec<Line<'static>> {
        // The last column is the scroll bar's.
        let usable = usize::from(width.saturating_sub(1));
        let muted = node["tone"] == "muted";
        let dot = match tone(&node["tone"]) {
            Some(color) => Span::styled("● ", Style::default().fg(color)),
            None => Span::raw("  "),
        };
        let chevron = match (openable, open) {
            (false, _) => "  ",
            (true, true) => "▾ ",
            (true, false) => "▸ ",
        };
        let lead = 1 + 2 + 2;
        let title = dialog::head(
            &dialog::one_line(text(&node["title"])),
            usable.saturating_sub(lead).max(1),
        );
        let mut first = vec![
            Span::raw(" "),
            Span::styled(chevron, Style::default().fg(MUTED)),
            dot,
            Span::styled(
                title.clone(),
                Style::default().fg(if muted { MUTED } else { FG }).bold(),
            ),
        ];
        let title_width = lead + dialog::width(&title);
        let meters: Vec<Vec<Span<'static>>> = self
            .children(node, "trailing", look)
            .iter()
            .filter_map(|key| self.page.nodes.get(key))
            .filter(|meter| meter["kind"] == "meter")
            .map(figures::compact)
            .collect();
        let meters_width = if meters.is_empty() {
            0
        } else {
            meters.len() * figures::COMPACT + (meters.len() - 1) * figures::COMPACT_GAP
        };
        let beside = |used: usize| meters_width == 0 || used + GAP + meters_width <= usable;
        let subtitle_width = dialog::width(subtitle);
        let with_subtitle = title_width + GAP + subtitle_width;
        let subtitle_span = |room: usize| {
            Span::styled(
                dialog::head(subtitle, room.max(1)),
                Style::default().fg(MUTED),
            )
        };
        let trailing = |first: &mut Vec<Span<'static>>, used: usize| {
            first.push(Span::raw(
                " ".repeat(usable.saturating_sub(used + meters_width)),
            ));
            for (index, meter) in meters.iter().enumerate() {
                if index > 0 {
                    first.push(Span::raw(" ".repeat(figures::COMPACT_GAP)));
                }
                first.extend(meter.iter().cloned());
            }
        };
        let wide = !self.narrow.get();
        let under = " ".repeat(lead);
        let mut lines = Vec::new();
        if wide && (subtitle.is_empty() || with_subtitle <= usable) && beside(with_subtitle) {
            // All on one line.
            let mut used = title_width;
            if !subtitle.is_empty() {
                // Short titles take the same room, so subtitles line up.
                let room = (lead + TITLE_COLUMN).saturating_sub(title_width);
                let room = if with_subtitle + room <= usable && beside(with_subtitle + room) {
                    room
                } else {
                    0
                };
                first.push(Span::raw(" ".repeat(GAP + room)));
                first.push(subtitle_span(subtitle_width));
                used = with_subtitle + room;
            }
            if !meters.is_empty() {
                trailing(&mut first, used);
            }
            lines.push(Line::from(first));
            return lines;
        }
        if wide && !meters.is_empty() && beside(title_width) {
            // The meters beside the title, the subtitle under it.
            trailing(&mut first, title_width);
            lines.push(Line::from(first));
            lines.push(Line::from(vec![
                Span::raw(under.clone()),
                subtitle_span(usable.saturating_sub(lead)),
            ]));
            return lines;
        }
        lines.push(Line::from(first));
        if !subtitle.is_empty() {
            lines.push(Line::from(vec![
                Span::raw(under.clone()),
                subtitle_span(usable.saturating_sub(lead)),
            ]));
        }
        // The meters under the title, as many to a line as fit.
        let room = usable.saturating_sub(lead);
        let mut line = vec![Span::raw(under.clone())];
        let mut used = 0;
        for meter in meters {
            let needs = figures::COMPACT + if used > 0 { figures::COMPACT_GAP } else { 0 };
            if used > 0 && used + needs > room {
                lines.push(Line::from(std::mem::replace(
                    &mut line,
                    vec![Span::raw(under.clone())],
                )));
                used = 0;
            }
            if used > 0 {
                line.push(Span::raw(" ".repeat(figures::COMPACT_GAP)));
            }
            used += figures::COMPACT + if used > 0 { figures::COMPACT_GAP } else { 0 };
            line.extend(meter);
        }
        if used > 0 {
            lines.push(Line::from(line));
        }
        lines
    }

    /// Whether a grid holds only figures, which stand side by side.
    fn figure_grid(&self, node: &Value, look: &Look) -> bool {
        let children = self.children(node, "children", look);
        !children.is_empty()
            && children.iter().all(|child| {
                self.page
                    .nodes
                    .get(child)
                    .is_some_and(|child| figures::is_figure(child) && child["style"] != "compact")
            })
    }

    /// A grid of figures: as many columns as `min_width` allows, each row
    /// of cells as tall as its tallest, a blank line under each.
    fn grid_rows(&self, node: &Value, width: u16, look: &Look, out: &mut Vec<Row>) {
        let usable = usize::from(width.saturating_sub(1));
        let children = self.children(node, "children", look);
        let least = node["min_width"].as_u64().unwrap_or(30).clamp(10, 200) as usize;
        let columns = ((usable + GAP) / (least + GAP)).clamp(1, children.len().max(1));
        let cell = (usable.saturating_sub(GAP * (columns - 1)) / columns).max(1);
        let narrow = self.narrow.get();
        for chunk in children.chunks(columns) {
            let cells: Vec<Vec<Line<'static>>> = chunk
                .iter()
                .map(|child| figures::lines(&self.page.nodes[child], cell, narrow))
                .collect();
            let height = cells.iter().map(Vec::len).max().unwrap_or(0);
            for index in 0..height {
                let mut spans: Vec<Span<'static>> = Vec::new();
                for (at, lines) in cells.iter().enumerate() {
                    if at > 0 {
                        spans.push(Span::raw(" ".repeat(GAP)));
                    }
                    let line = lines.get(index).cloned().unwrap_or_default();
                    let used = line.width();
                    spans.extend(line.spans);
                    if at + 1 < cells.len() && used < cell {
                        spans.push(Span::raw(" ".repeat(cell - used)));
                    }
                }
                out.push(Row {
                    line: Line::from(spans),
                    ..Row::default()
                });
            }
            out.push(Row::default());
        }
    }

    /// A node drawn as on a page with lanes, its rows taken from the
    /// buffer, with what took the focus there.
    fn drawn_rows(&self, key: &str, width: u16, look: &Look, out: &mut Vec<Row>) {
        let rows = match self.height(key, look) {
            Height::Rows(rows) => rows,
            Height::Fill => FILL_ROWS,
        };
        if rows == 0 || width == 0 {
            return;
        }
        let area = Rect::new(0, 0, width, rows);
        let mut buf = Buffer::empty(area);
        let before = self.drawn.borrow().len();
        self.draw_node(&mut buf, area, key, look);
        let taken: Vec<(String, Rect)> = self.drawn.borrow_mut().drain(before..).collect();
        let first = out.len();
        out.extend(lines_of(&buf).into_iter().map(|line| Row {
            line,
            ..Row::default()
        }));
        for (key, rect) in taken {
            if let Some(row) = out.get_mut(first + usize::from(rect.y)) {
                row.targets.push(Target {
                    key,
                    item: None,
                    x: rect.x,
                    width: rect.width,
                    height: rect.height.max(1),
                });
            }
        }
    }

    /// Children side by side, each its share of the width.
    fn row_of(&self, node: &Value, width: u16, look: &Look, out: &mut Vec<Row>, depth: usize) {
        let children = self.children(node, "children", look);
        if children.is_empty() {
            return;
        }
        let parts = Layout::horizontal(
            children
                .iter()
                .map(|_| Constraint::Fill(1))
                .collect::<Vec<_>>(),
        )
        .spacing(2)
        .split(Rect::new(0, 0, width, 1));
        let columns: Vec<(Rect, Vec<Row>)> = children
            .iter()
            .zip(parts.iter())
            .map(|(child, part)| {
                let mut rows = Vec::new();
                self.node_rows(child, part.width, look, &mut rows, depth + 1);
                (*part, rows)
            })
            .collect();
        let height = columns
            .iter()
            .map(|(_, rows)| rows.len())
            .max()
            .unwrap_or(0);
        for index in 0..height {
            let mut row = Row::default();
            let mut x = 0;
            for (part, rows) in &columns {
                if part.x > x {
                    row.line
                        .spans
                        .push(Span::raw(" ".repeat(usize::from(part.x - x))));
                }
                x = part.x;
                if let Some(cell) = rows.get(index) {
                    let shown: Vec<Span<'static>> = cell.line.spans.clone();
                    let used = Line::from(shown.clone()).width() as u16;
                    row.line.spans.extend(shown);
                    x += used.min(part.width);
                    row.targets.extend(cell.targets.iter().map(|target| Target {
                        x: target.x + part.x,
                        ..target.clone()
                    }));
                }
            }
            out.push(row);
        }
    }

    fn tabs_rows(
        &self,
        key: &str,
        node: &Value,
        width: u16,
        look: &Look,
        out: &mut Vec<Row>,
        depth: usize,
    ) {
        let Some((open, bar)) = self.tab_bar(key, node, look) else {
            return;
        };
        out.push(Row {
            line: bar,
            ..Row::default()
        });
        self.node_rows(&open, width, look, out, depth + 1);
    }

    /// A list outside lanes: its title, then whole rows.
    fn list_rows(&self, node: &Value, width: u16, look: &Look, out: &mut Vec<Row>, depth: usize) {
        let children = self.children(node, "children", look);
        if children.is_empty() && text(&node["empty"]).is_empty() {
            return;
        }
        let title = text(&node["title"]);
        if !title.is_empty() {
            out.push(plain(title, Style::default().fg(FG).bold()));
        }
        if children.is_empty() {
            out.push(plain(
                format!("  {}", text(&node["empty"])),
                Style::default().fg(MUTED),
            ));
        }
        for child in children {
            self.node_rows(&child, width, look, out, depth + 1);
        }
        out.push(Row::default());
    }

    /// A segmented control: its options in a row, the page's own selected;
    /// each option's `short` label when the row is too narrow for its full ones.
    fn segmented_row(&self, key: &str, node: &Value, width: u16) -> Row {
        let full = self.segmented_line(key, node, false);
        if full.line.width() <= usize::from(width) {
            return full;
        }
        self.segmented_line(key, node, true)
    }

    fn segmented_line(&self, key: &str, node: &Value, short: bool) -> Row {
        let mut row = Row::default();
        let mut x = 0u16;
        let push = |row: &mut Row, span: Span<'static>, x: &mut u16| {
            *x += span.width() as u16;
            row.line.spans.push(span);
        };
        let label = text(&node["label"]);
        if !label.is_empty() {
            push(
                &mut row,
                Span::styled(format!("{label}  "), Style::default().fg(MUTED)),
                &mut x,
            );
        }
        for (index, option) in node["options"].as_array().into_iter().flatten().enumerate() {
            if index > 0 {
                push(
                    &mut row,
                    Span::styled("│", Style::default().fg(SURFACE)),
                    &mut x,
                );
            }
            let count = option["count"]
                .as_u64()
                .map(|count| format!(" {count}"))
                .unwrap_or_default();
            let label = match text(&option["short"]) {
                short_label if short && !short_label.is_empty() => short_label,
                _ => text(&option["label"]),
            };
            let words = format!(" {label}{count} ");
            let selected = option["selected"] == true;
            let style = if selected {
                Style::default().fg(BLUE).bold().underlined()
            } else {
                Style::default().fg(FG)
            };
            let start = x;
            push(&mut row, Span::styled(words, style), &mut x);
            if !selected && on(&option["on"]).is_some() {
                row.targets.push(Target {
                    key: key.to_owned(),
                    item: Some(index),
                    x: start,
                    width: x - start,
                    height: 1,
                });
            }
        }
        row
    }

    /// A picker: closed, a line of its label and the chosen option's, which
    /// Enter opens; open, a row for each option under it, its label and its
    /// spans, the chosen one marked.
    fn picker_rows(&self, key: &str, node: &Value, width: u16, look: &Look, out: &mut Vec<Row>) {
        let options: Vec<&Value> = node["options"].as_array().into_iter().flatten().collect();
        let Some(chosen) = options
            .iter()
            .find(|option| option["selected"] == true)
            .or(options.first())
        else {
            return;
        };
        let open = self.opened.get(key).copied().unwrap_or(false);
        let label = text(&node["label"]);
        let mut spans = vec![Span::raw(" ")];
        if !label.is_empty() {
            spans.push(Span::styled(
                format!("{label}  "),
                Style::default().fg(MUTED),
            ));
        }
        spans.push(Span::styled(
            format!(
                "{} {}",
                dialog::one_line(text(&chosen["label"])),
                if open { "▴" } else { "▾" }
            ),
            Style::default().fg(BLUE).bold(),
        ));
        out.push(focusable(Line::from(spans), key, None, width));
        if !open {
            return;
        }
        for (index, option) in options.iter().enumerate() {
            let selected = option["selected"] == true;
            if !selected && on(&option["on"]).is_none() {
                continue;
            }
            let mut spans = vec![
                Span::raw("   "),
                Span::styled(
                    if selected { "✓ " } else { "  " },
                    Style::default().fg(BLUE),
                ),
                Span::styled(
                    format!("{}  ", dialog::one_line(text(&option["label"]))),
                    if selected {
                        Style::default().fg(BLUE).bold()
                    } else {
                        Style::default().fg(FG)
                    },
                ),
            ];
            for (at, part) in self.spans(option, look).into_iter().enumerate() {
                if at > 0 {
                    spans.push(Span::raw(" "));
                }
                spans.push(part);
            }
            out.push(focusable(Line::from(spans), key, Some(index), width));
        }
    }

    /// A file tree's entries, with those of its parts.
    pub(crate) fn tree_entries(&self, node: &Value) -> Vec<diffs::TreeFile> {
        let mut files = diffs::tree_files(&node["entries"]);
        for part in strings(&node["parts"]) {
            if let Some(part) = self.page.nodes.get(part) {
                files.extend(diffs::tree_files(&part["entries"]));
            }
        }
        files
    }

    fn tree_rows(&self, key: &str, node: &Value, width: u16, out: &mut Vec<Row>) {
        let files = self.tree_entries(node);
        for row in diffs::tree_rows(&files) {
            match row {
                TreeRow::Folder { name, depth } => out.push(plain(
                    format!("{}▾ {name}/", "  ".repeat(depth + 1)),
                    Style::default().fg(MUTED),
                )),
                TreeRow::File { name, depth, index } => {
                    let file = &files[index];
                    let (letter, color) = status_letter(&file.status);
                    let line = Line::from(vec![
                        Span::raw("  ".repeat(depth + 1)),
                        Span::styled(format!("{letter} "), Style::default().fg(color).bold()),
                        Span::styled(name, Style::default().fg(FG)),
                        Span::styled(format!("  +{}", file.add), Style::default().fg(GREEN)),
                        Span::styled(format!(" −{}", file.del), Style::default().fg(RED)),
                    ]);
                    out.push(if file.node.is_some() {
                        focusable(line, key, Some(index), width)
                    } else {
                        Row {
                            line,
                            ..Row::default()
                        }
                    });
                }
            }
        }
        out.push(Row::default());
    }

    /// The drafts' numbers, 1 on.
    fn draft_numbers<'a>(&'a self, node: &'a str) -> impl Iterator<Item = (usize, usize)> + 'a {
        self.drafts
            .iter()
            .enumerate()
            .filter(move |(_, draft)| draft.node == node)
            .map(|(index, draft)| (index + 1, draft.line.unwrap_or(usize::MAX)))
    }

    fn file_rows(&self, key: &str, node: &Value, width: u16, look: &Look, out: &mut Vec<Row>) {
        let open = self.file_open(key, node);
        let header = out.len();
        let (letter, color) = status_letter(text(&node["status"]));
        let mut spans = vec![
            Span::styled(if open { " ▾ " } else { " ▸ " }, Style::default().fg(MUTED)),
            Span::styled(format!("{letter} "), Style::default().fg(color).bold()),
        ];
        let old = text(&node["old_path"]);
        if !old.is_empty() {
            spans.push(Span::styled(
                format!("{} → ", code(old)),
                Style::default().fg(MUTED),
            ));
        }
        spans.push(Span::styled(
            code(text(&node["path"])),
            Style::default().fg(FG).bold(),
        ));
        for (number, line) in self.draft_numbers(key) {
            if line == usize::MAX {
                spans.push(Span::styled(
                    format!(" {number}"),
                    Style::default().fg(dialog::BG).bg(YELLOW).bold(),
                ));
            }
        }
        if let Some(reason) = reason_word(text(&node["reason"])) {
            spans.push(Span::styled(
                format!("  {reason}"),
                Style::default().fg(MUTED),
            ));
        }
        spans.push(Span::styled(
            format!("  +{}", node["add"].as_u64().unwrap_or(0)),
            Style::default().fg(GREEN),
        ));
        spans.push(Span::styled(
            format!(" −{}", node["del"].as_u64().unwrap_or(0)),
            Style::default().fg(RED),
        ));
        let background = Style::default().bg(SURFACE);
        let line = padded(Line::from(spans), width, background).style(background);
        out.push(focusable(line, key, None, width));
        let children = self.children(node, "children", look);
        let hunks: Vec<&String> = children
            .iter()
            .filter(|child| self.page.nodes[*child]["kind"] == "diff_hunk")
            .collect();
        // Threads under their lines, by hunk and line; the rest under the header.
        let mut placed: HashMap<String, HashMap<usize, Vec<String>>> = HashMap::new();
        let mut loose = Vec::new();
        for thread in children
            .iter()
            .filter(|child| self.page.nodes[*child]["kind"] == "thread")
        {
            let anchor = &self.page.nodes[thread]["anchor"];
            let target = text(&anchor["node"]);
            match anchor["line"].as_u64() {
                Some(line) if hunks.iter().any(|hunk| *hunk == target) => placed
                    .entry(target.to_owned())
                    .or_default()
                    .entry(line as usize)
                    .or_default()
                    .push(thread.clone()),
                _ => loose.push(thread.clone()),
            }
        }
        let start = out.len();
        for thread in &loose {
            self.thread_rows(&self.page.nodes[thread], width, 4, look, out);
        }
        if open {
            let mut from: Option<HunkStart> = None;
            for hunk in &hunks {
                let node = &self.page.nodes[*hunk];
                let threads = placed.remove(*hunk).unwrap_or_default();
                from = Some(self.hunk_rows(hunk, node, from, width, &threads, look, out));
            }
            if hunks.is_empty() {
                let words = if node["lazy"] == true {
                    if self.loading.contains(key) {
                        "Loading…"
                    } else {
                        "Its lines load when you open it."
                    }
                } else if node["status"] == "binary" {
                    "Binary file: no lines to show."
                } else {
                    "No lines to show here."
                };
                out.push(plain(format!("    {words}"), Style::default().fg(MUTED)));
            }
            if on(&node["on"]).is_some() {
                out.push(focusable(
                    Line::styled("    Open the whole file", Style::default().fg(BLUE)),
                    key,
                    Some(super::document::OPEN_FILE),
                    width,
                ));
            }
        }
        for row in &mut out[start..] {
            row.file = Some(header);
        }
        out.push(Row::default());
    }

    /// A hunk's header, then its lines, each with its numbers, what marks
    /// it, its sign, and its code; threads under their lines. Where the
    /// next part's numbers go on from.
    #[allow(clippy::too_many_arguments)]
    fn hunk_rows(
        &self,
        key: &str,
        node: &Value,
        from: Option<HunkStart>,
        width: u16,
        threads: &HashMap<usize, Vec<String>>,
        look: &Look,
        out: &mut Vec<Row>,
    ) -> HunkStart {
        let continued = text(&node["header"]).is_empty() && from.is_some();
        let (lines, next) = diffs::hunk_lines(node, from);
        let header = text(&node["header"]);
        if !header.is_empty() {
            out.push(plain(
                format!("    {}", code(header)),
                Style::default().fg(BLUE),
            ));
        } else if !continued && lines.is_empty() {
            return next;
        }
        let digits = lines
            .iter()
            .flat_map(|line| [line.old, line.new])
            .flatten()
            .max()
            .unwrap_or(1)
            .to_string()
            .len()
            .max(3);
        let starts: HashMap<usize, usize> = self
            .drafts
            .iter()
            .enumerate()
            .filter(|(_, draft)| draft.node == key)
            .filter_map(|(index, draft)| Some((draft.line?, index + 1)))
            .collect();
        for line in &lines {
            let number = |value: Option<u32>| {
                value.map_or_else(|| " ".repeat(digits), |value| format!("{value:>digits$}"))
            };
            let (sign, color, background) = match line.op {
                '+' => ("+", GREEN, Some(ADD_BG)),
                '-' => ("−", RED, Some(DEL_BG)),
                _ => (" ", FG, None),
            };
            let row_style = background.map_or(Style::default(), |bg| Style::default().bg(bg));
            let marker = match starts.get(&line.index) {
                Some(number) => Span::styled(
                    format!("{number:>2}"),
                    Style::default().fg(dialog::BG).bg(YELLOW).bold(),
                ),
                None if self
                    .drafts
                    .iter()
                    .any(|draft| draft.covers(key, line.index)) =>
                {
                    Span::styled(" ┃", Style::default().fg(YELLOW))
                }
                None => Span::raw("  "),
            };
            let spans = vec![
                marker,
                Span::styled(
                    format!("{} {} ", number(line.old), number(line.new)),
                    Style::default().fg(MUTED),
                ),
                Span::styled(format!("{sign} "), Style::default().fg(color).bold()),
                Span::styled(code(&line.text), Style::default().fg(color)),
            ];
            let row = padded(Line::from(spans), width, row_style).style(row_style);
            out.push(focusable(row, key, Some(line.index), width));
            for thread in threads.get(&line.index).into_iter().flatten() {
                self.thread_rows(&self.page.nodes[thread], width, digits * 2 + 6, look, out);
            }
        }
        next
    }

    /// A thread under its line: its number and state, then each reply.
    fn thread_rows(
        &self,
        node: &Value,
        width: u16,
        indent: usize,
        look: &Look,
        out: &mut Vec<Row>,
    ) {
        let state = match text(&node["state"]) {
            "" => "open",
            state => state,
        };
        let color = match state {
            "addressed" => GREEN,
            "outdated" => MUTED,
            _ => YELLOW,
        };
        let bar = || {
            Span::styled(
                format!("{}┃ ", " ".repeat(indent)),
                Style::default().fg(color),
            )
        };
        let mut head = vec![bar()];
        if let Some(number) = node["number"].as_u64() {
            head.push(Span::styled(
                format!(" {number} "),
                Style::default().fg(dialog::BG).bg(color).bold(),
            ));
            head.push(Span::raw(" "));
        }
        match state {
            "addressed" => head.push(Span::styled("Addressed ", Style::default().fg(GREEN))),
            "outdated" => head.push(Span::styled("Outdated ", Style::default().fg(MUTED))),
            _ => {}
        }
        head.push(Span::styled(
            text(&node["kicker"]).to_owned(),
            Style::default().fg(MUTED),
        ));
        out.push(Row {
            line: Line::from(head),
            ..Row::default()
        });
        let room = usize::from(width).saturating_sub(indent + 2);
        let words = if state == "outdated" { MUTED } else { FG };
        for item in node["items"].as_array().into_iter().flatten() {
            let Some(said) = item["text"].as_str() else {
                continue;
            };
            let who = if item["who"] == "agent" {
                "Agent"
            } else {
                "You"
            };
            let age = super::ago(item["time"].as_i64().unwrap_or_default(), look.now);
            let mut line = vec![bar(), Span::styled(who, Style::default().fg(BLUE).bold())];
            if !age.is_empty() {
                line.push(Span::styled(
                    format!(" · {age}"),
                    Style::default().fg(MUTED),
                ));
            }
            out.push(Row {
                line: Line::from(line),
                ..Row::default()
            });
            for text in wrap(said, room) {
                out.push(Row {
                    line: Line::from(vec![bar(), Span::styled(text, Style::default().fg(words))]),
                    ..Row::default()
                });
            }
        }
    }

    // MARK: Drawing

    /// The rows from the scroll offset, the focused row kept in view after a
    /// key moved it, and the file whose body is in view keeping its header on
    /// top.
    pub(crate) fn draw_document(&self, buf: &mut Buffer, area: Rect, look: &Look) {
        let rows = self.rows(area.width, look);
        self.document_area.set(area);
        let height = usize::from(area.height);
        let spot = self.spot();
        let at = spot
            .as_ref()
            .and_then(|(key, item)| target_row(&rows, key, *item));
        let mut offset = self.offset.get();
        if self.follow.replace(false)
            && let Some(at) = at
        {
            // A sticky header covers the top row of a file's body.
            let top = usize::from(rows[at].file.is_some());
            if at < offset + top {
                offset = at.saturating_sub(top);
            } else if at >= offset + height {
                offset = at + 1 - height;
            }
        }
        offset = offset.min(rows.len().saturating_sub(height));
        self.offset.set(offset);
        let sticky = rows
            .get(offset)
            .and_then(|row| row.file)
            .filter(|header| *header < offset);
        let shown: Vec<usize> = match sticky {
            Some(header) => std::iter::once(header)
                .chain(offset + 1..rows.len())
                .take(height)
                .collect(),
            None => (offset..rows.len()).take(height).collect(),
        };
        let marking =
            self.marking
                .as_ref()
                .zip(spot.as_ref())
                .and_then(|((node, anchor), (key, item))| {
                    (node == key)
                        .then(|| item.map(|item| diffs::mark_range(*anchor, item)))
                        .flatten()
                        .map(|(line, end)| (node.clone(), line, end.unwrap_or(line)))
                });
        for (y, index) in shown.iter().enumerate() {
            let row = &rows[*index];
            let rect = Rect::new(area.x, area.y + y as u16, area.width, 1);
            render(buf, Paragraph::new(row.line.clone()), rect);
            for target in &row.targets {
                let at = Rect::new(
                    area.x + target.x,
                    area.y + y as u16,
                    target.width.min(area.width.saturating_sub(target.x)),
                    target
                        .height
                        .min(area.height.saturating_sub(y as u16))
                        .max(1),
                );
                self.drawn.borrow_mut().push((target.key.clone(), at));
                self.spots
                    .borrow_mut()
                    .push((target.key.clone(), target.item, at));
                let focused = spot
                    .as_ref()
                    .is_some_and(|(key, item)| *key == target.key && *item == target.item);
                let picked = marking.as_ref().is_some_and(|(node, line, end)| {
                    *node == target.key
                        && target
                            .item
                            .is_some_and(|item| item >= *line && item <= *end)
                });
                if picked {
                    buf.set_style(at, Style::default().bg(PICKED_BG));
                }
                if focused {
                    if target.width >= area.width {
                        buf.set_style(
                            at,
                            Style::default().bg(if picked { PICKED_BG } else { SURFACE }),
                        );
                        render(
                            buf,
                            Paragraph::new(Span::styled("▌", Style::default().fg(BLUE))),
                            Rect { width: 1, ..at },
                        );
                    } else {
                        buf.set_style(at, Style::default().add_modifier(Modifier::REVERSED));
                    }
                }
            }
        }
        // Where the view is in the page.
        if rows.len() > height && area.width > 2 && height > 0 {
            let thumb = (height * height / rows.len()).max(1);
            let top = (offset * height / rows.len()).min(height - thumb);
            for y in 0..height {
                let glyph = if (top..top + thumb).contains(&y) {
                    "┃"
                } else {
                    "│"
                };
                render(
                    buf,
                    Paragraph::new(Span::styled(glyph, Style::default().fg(SURFACE))),
                    Rect::new(area.right() - 1, area.y + y as u16, 1, 1),
                );
            }
        }
        // The lazy files in view that are open and not loaded: the screen asks.
        let mut wanted = Vec::new();
        for index in &shown {
            for target in &rows[*index].targets {
                if target.item.is_none()
                    && let Some(node) = self.page.nodes.get(&target.key)
                    && node["kind"] == "diff_file"
                    && node["lazy"] == true
                    && self.file_open(&target.key, node)
                    && !self.loading.contains(&target.key)
                    && !strings(&node["children"]).any(|child| {
                        self.page
                            .nodes
                            .get(child)
                            .is_some_and(|child| child["kind"] == "diff_hunk")
                    })
                {
                    wanted.push(target.key.clone());
                }
            }
        }
        *self.wanted.borrow_mut() = wanted;
    }

    // MARK: Keys

    /// The focused node and item.
    pub(crate) fn spot(&self) -> Option<(String, Option<usize>)> {
        self.focus.clone().map(|key| (key, self.cursor))
    }

    fn set_spot(&mut self, key: String, item: Option<usize>) {
        self.focus = Some(key);
        self.cursor = item;
        self.follow.set(true);
    }

    fn targets(&self) -> Vec<(usize, Target)> {
        self.built
            .borrow()
            .rows
            .iter()
            .enumerate()
            .flat_map(|(index, row)| {
                row.targets
                    .iter()
                    .map(move |target| (index, target.clone()))
            })
            .collect()
    }

    /// Moves to the next target that way; one far off scrolls the view
    /// toward it first, so rows with nothing to focus are read on the way.
    /// While a mark is being picked, only along its own lines.
    pub(crate) fn document_step(&mut self, direction: super::Direction) {
        use super::Direction;
        let targets = self.targets();
        let height = usize::from(self.document_area.get().height.max(1));
        let Some((key, item)) = self.spot() else {
            if let Some((_, target)) = targets.first() {
                self.set_spot(target.key.clone(), target.item);
            }
            return;
        };
        let Some(at) = targets
            .iter()
            .position(|(_, target)| target.key == key && target.item == item)
        else {
            if let Some((_, target)) = targets.first() {
                self.set_spot(target.key.clone(), target.item);
            }
            return;
        };
        let (row, ref current) = targets[at];
        if let Some((node, _)) = &self.marking {
            if *node == key
                && let Some(item) = item
            {
                let lines: Vec<usize> = targets
                    .iter()
                    .filter(|(_, target)| target.key == *node)
                    .filter_map(|(_, target)| target.item)
                    .collect();
                let index = lines.iter().position(|line| *line == item).unwrap_or(0);
                let next = match direction {
                    Direction::Down => lines.get(index + 1),
                    Direction::Up => index.checked_sub(1).and_then(|index| lines.get(index)),
                    _ => None,
                };
                if let Some(next) = next {
                    let next = *next;
                    self.set_spot(key, Some(next));
                }
            }
            return;
        }
        match direction {
            Direction::Left | Direction::Right => {
                let same = targets
                    .iter()
                    .filter(|(other, _)| *other == row)
                    .map(|(_, target)| target.clone())
                    .collect::<Vec<_>>();
                let index = same
                    .iter()
                    .position(|target| target.key == current.key && target.item == current.item)
                    .unwrap_or(0);
                let next = if direction == Direction::Right {
                    same.get(index + 1)
                } else {
                    index.checked_sub(1).and_then(|index| same.get(index))
                };
                if let Some(next) = next {
                    self.set_spot(next.key.clone(), next.item);
                    return;
                }
                // On a file: Left folds it, Right opens it; in its body, Left
                // goes to its header.
                if let Some(node) = self.page.nodes.get(&key).cloned()
                    && node["kind"] == "diff_file"
                    && item.is_none()
                {
                    let open = direction == Direction::Right;
                    if self.file_open(&key, &node) != open {
                        self.opened.insert(key, open);
                        self.changed();
                    }
                } else if direction == Direction::Left
                    && let Some(header) = self.built.borrow().rows.get(row).and_then(|row| row.file)
                    && let Some(target) = self.built.borrow().rows[header].targets.first()
                {
                    let (key, item) = (target.key.clone(), target.item);
                    self.focus = Some(key);
                    self.cursor = item;
                    self.follow.set(true);
                }
            }
            Direction::Down | Direction::Up => {
                let down = direction == Direction::Down;
                let line = if down {
                    targets[at + 1..].iter().find(|(other, _)| *other > row)
                } else {
                    targets[..at].iter().rev().find(|(other, _)| *other < row)
                }
                .map(|(other, _)| *other);
                // On that line, the target nearest this one's column; the
                // leftmost of two as near.
                let next = line.and_then(|line| {
                    targets
                        .iter()
                        .filter(|(other, _)| *other == line)
                        .min_by_key(|(_, target)| target.x.abs_diff(current.x))
                });
                let offset = self.offset.get();
                match next {
                    Some((other, target)) if other.abs_diff(row) < height => {
                        self.set_spot(target.key.clone(), target.item);
                    }
                    _ => {
                        // Far off, or none that way: the view scrolls on.
                        let by = height.saturating_sub(2).max(1);
                        self.offset.set(if down {
                            offset + by
                        } else {
                            offset.saturating_sub(by)
                        });
                        if let Some((other, target)) = next {
                            let shown = self.offset.get()..self.offset.get() + height;
                            if shown.contains(other) {
                                self.set_spot(target.key.clone(), target.item);
                            }
                        }
                    }
                }
            }
        }
    }

    /// A page of rows on or back, the focus on the first target in view.
    pub(crate) fn document_page(&mut self, down: bool) {
        let height = usize::from(self.document_area.get().height.max(1));
        let by = height.saturating_sub(2).max(1);
        let offset = self.offset.get();
        let offset = if down {
            offset + by
        } else {
            offset.saturating_sub(by)
        };
        self.offset.set(offset);
        let targets = self.targets();
        if let Some((_, target)) = targets
            .iter()
            .find(|(row, _)| *row >= offset && *row < offset + height)
        {
            self.focus = Some(target.key.clone());
            self.cursor = target.item;
        }
    }

    /// Scrolls the view by `rows`, the focus staying where it is.
    pub(crate) fn document_scroll(&mut self, rows: isize) {
        let offset = self.offset.get();
        self.offset.set(offset.saturating_add_signed(rows));
    }

    /// The top or the bottom.
    pub(crate) fn document_end(&mut self, last: bool) {
        let targets = self.targets();
        let pick = if last {
            targets.last()
        } else {
            targets.first()
        };
        self.offset.set(if last { usize::MAX / 2 } else { 0 });
        if let Some((_, target)) = pick {
            self.set_spot(target.key.clone(), target.item);
        }
    }

    /// The next or previous diff file's header.
    pub(crate) fn next_file(&mut self, forward: bool) {
        let targets = self.targets();
        let at = self.spot().and_then(|(key, item)| {
            targets
                .iter()
                .position(|(_, target)| target.key == key && target.item == item)
        });
        let is_file = |target: &Target| {
            target.item.is_none()
                && self
                    .page
                    .nodes
                    .get(&target.key)
                    .is_some_and(|node| node["kind"] == "diff_file")
        };
        let next = match (at, forward) {
            (Some(at), true) => targets[at + 1..].iter().find(|(_, target)| is_file(target)),
            (Some(at), false) => targets[..at]
                .iter()
                .rev()
                .find(|(_, target)| is_file(target)),
            (None, _) => targets.iter().find(|(_, target)| is_file(target)),
        };
        if let Some((_, target)) = next {
            self.set_spot(target.key.clone(), target.item);
            // On top, as a file opened from the tree.
            if let Some(row) = target_row(&self.built.borrow().rows, &target.key, None) {
                self.offset.set(row);
            }
            self.follow.set(false);
        }
    }

    /// Enter in a document: a file folds or opens (a lazy one asks for its
    /// lines), a tree's file opens and comes on top, a control's option or a
    /// row follows its `on`, and a line of a hunk that takes marks starts one.
    pub(crate) fn document_activate(&mut self) -> Option<Act> {
        let (key, item) = self.spot()?;
        let node = self.page.nodes.get(&key)?.clone();
        match (text(&node["kind"]), item) {
            ("diff_file", None) => {
                let open = !self.file_open(&key, &node);
                self.opened.insert(key.clone(), open);
                self.changed();
                None
            }
            ("diff_file", Some(OPEN_FILE)) => Some(Act::Follow(on(&node["on"])?, key, None)),
            ("file_tree", Some(index)) => {
                let file = self.tree_entries(&node).get(index)?.node.clone()?;
                self.opened.insert(file.clone(), true);
                self.changed();
                self.focus = Some(file.clone());
                self.cursor = None;
                self.pending_top = Some(file);
                None
            }
            ("segmented", Some(index)) => {
                let option = node["options"].get(index)?;
                Some(Act::Follow(on(&option["on"])?, key, None))
            }
            // A picker opens on its chosen option, and closes on it again.
            ("picker", None) => {
                let open = !self.opened.get(&key).copied().unwrap_or(false);
                self.opened.insert(key.clone(), open);
                self.changed();
                if open {
                    let options = node["options"].as_array()?;
                    let chosen = options.iter().position(|o| o["selected"] == true);
                    self.set_spot(key, chosen.or(Some(0)));
                }
                None
            }
            ("picker", Some(index)) => {
                let option = node["options"].get(index)?.clone();
                self.opened.insert(key.clone(), false);
                self.changed();
                self.set_spot(key, None);
                match on(&option["on"]) {
                    Some(On::Page(page)) if option["selected"] != true => Some(Act::Swap(page)),
                    _ => None,
                }
            }
            ("diff_hunk", Some(_)) => Some(Act::Mark),
            ("section", None) => {
                self.toggle_section();
                None
            }
            _ => self.activate_node(),
        }
    }

    /// A lazy file's lines asked for: it says it is loading until they come.
    /// The `on` of its first action, which asks.
    pub(crate) fn load(&mut self, key: &str) -> Option<On> {
        let node = self.page.nodes.get(key)?;
        let first = on(&node["actions"][0]["on"]).filter(|first| *first == On::Action)?;
        self.loading.insert(key.to_owned());
        self.changed();
        Some(first)
    }

    /// The node's rows came on top once built, as a file opened from its tree.
    pub(crate) fn settle_top(&mut self) {
        if let Some(key) = self.pending_top.take() {
            match target_row(&self.built.borrow().rows, &key, None) {
                Some(row) => self.offset.set(row),
                None => self.pending_top = Some(key),
            }
        }
    }

    /// The node a click at this cell lands on, with its item.
    pub(crate) fn document_click(&mut self, column: u16, row: u16) -> Option<String> {
        let position = Position::new(column, row);
        let (key, item) = self
            .spots
            .borrow()
            .iter()
            .find(|(_, _, rect)| rect.contains(position))
            .map(|(key, item, _)| (key.clone(), *item))?;
        self.focus = Some(key.clone());
        self.cursor = item;
        Some(key)
    }
}

/// The row a target is on.
fn target_row(rows: &[Row], key: &str, item: Option<usize>) -> Option<usize> {
    rows.iter().position(|row| {
        row.targets
            .iter()
            .any(|target| target.key == key && target.item == item)
    })
}
