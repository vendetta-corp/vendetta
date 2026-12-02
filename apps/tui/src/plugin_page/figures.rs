//! Measurements ([figures](docs/dev/plugin-ui.md#elements)): `meter`,
//! `sparkline`, and `table` as lines of a given width. Labels lead, figures
//! keep their place at the end so a value that updates never shifts what is
//! beside it, and colour only means something: no tone is the neutral ink.
use super::{text, tone};
use crate::dialog::{self, BG, FG, MUTED, SURFACE};
use ratatui::prelude::*;
use serde_json::Value;

/// The neutral ink of a bar or a line, a little softer than text.
const INK: Color = Color::Rgb(166, 173, 200);
/// A compact meter's title, figure, and bar, in columns.
const COMPACT_TITLE: usize = 4;
const COMPACT_FIGURE: usize = 4;
const COMPACT_BAR: usize = 8;
/// A compact meter's width, so a row of them lines up.
pub(crate) const COMPACT: usize = COMPACT_TITLE + 1 + COMPACT_FIGURE + 1 + COMPACT_BAR;
/// Between two compact meters.
pub(crate) const COMPACT_GAP: usize = 3;
/// A `line` sparkline's rows, and a `bars` one's.
const LINE_ROWS: usize = 3;
const BAR_ROWS: usize = 2;
/// Between a table's columns.
const COLUMN_GAP: usize = 3;
const EIGHTHS: [&str; 9] = [" ", "▏", "▎", "▍", "▌", "▋", "▊", "▉", "█"];
const RISING: [&str; 9] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

/// Whether a node is a figure drawn here.
pub(crate) fn is_figure(node: &Value) -> bool {
    matches!(text(&node["kind"]), "meter" | "sparkline" | "table")
}

/// A figure's lines at `width` columns; `narrow` hides the table columns
/// marked `narrow: false`.
pub(crate) fn lines(node: &Value, width: usize, narrow: bool) -> Vec<Line<'static>> {
    match text(&node["kind"]) {
        "meter" if node["style"] == "compact" => vec![Line::from(compact(node))],
        "meter" => meter(node, width),
        "sparkline" if node["style"] == "bars" => bars(node, width),
        "sparkline" => sparkline(node, width),
        "table" => table(node, width, narrow),
        _ => Vec::new(),
    }
}

/// The colour a figure's tone gives, else `neutral`.
fn toned(node: &Value, neutral: Color) -> Color {
    tone(&node["tone"]).unwrap_or(neutral)
}

/// `color` a share of the way to the background: a fainter version.
fn faint(color: Color, share: f64) -> Color {
    let (Color::Rgb(r, g, b), Color::Rgb(br, bg, bb)) = (color, BG) else {
        return color;
    };
    let mix = |from: u8, to: u8| {
        (f64::from(to) + (f64::from(from) - f64::from(to)) * share).round() as u8
    };
    Color::Rgb(mix(r, br), mix(g, bg), mix(b, bb))
}

/// `text` at most `width` columns, ending in … when cut.
fn fit(text: &str, width: usize) -> String {
    dialog::head(&dialog::one_line(text), width)
}

/// Spaces to `width` columns after `used`.
fn pad(used: usize, width: usize) -> String {
    " ".repeat(width.saturating_sub(used))
}

/// A bar `cells` wide filled to `value` (0 to 1) in eighths, on a track.
fn bar(value: f64, cells: usize, color: Color) -> Vec<Span<'static>> {
    let value = if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut eighths = (value * (cells * 8) as f64).round() as usize;
    // Anything above nothing shows.
    if value > 0.0 {
        eighths = eighths.max(1);
    }
    let full = eighths / 8;
    let part = eighths % 8;
    let style = Style::default().fg(color).bg(SURFACE);
    let mut spans = Vec::new();
    if full > 0 {
        spans.push(Span::styled("█".repeat(full), style));
    }
    if part > 0 {
        spans.push(Span::styled(EIGHTHS[part], style));
    }
    let rest = cells.saturating_sub(full + usize::from(part > 0));
    if rest > 0 {
        spans.push(Span::styled(" ".repeat(rest), style));
    }
    spans
}

/// A title on the left and a figure on the right of `width` columns, the
/// title cut first.
fn title_line(
    title: Vec<Span<'static>>,
    figure: &str,
    figure_style: Style,
    width: usize,
) -> Line<'static> {
    let figure = fit(figure, width);
    let figure_width = dialog::width(&figure);
    let room = width.saturating_sub(figure_width + usize::from(figure_width > 0));
    let mut spans = Vec::new();
    let mut used = 0;
    for span in title {
        let left = room.saturating_sub(used);
        if left == 0 {
            break;
        }
        let content = fit(&span.content, left);
        used += dialog::width(&content);
        spans.push(Span::styled(content, span.style));
    }
    spans.push(Span::raw(pad(used, width - figure_width)));
    spans.push(Span::styled(figure, figure_style));
    Line::from(spans)
}

/// A compact meter: title, figure, and a short bar, each a fixed width.
pub(crate) fn compact(node: &Value) -> Vec<Span<'static>> {
    let color = toned(node, INK);
    let muted = node["tone"] == "muted";
    let title = fit(text(&node["title"]), COMPACT_TITLE);
    let figure = fit(text(&node["text"]), COMPACT_FIGURE);
    let mut spans = vec![
        Span::styled(
            format!("{title}{}", pad(dialog::width(&title), COMPACT_TITLE)),
            Style::default().fg(MUTED),
        ),
        Span::styled(
            format!(" {}{figure} ", pad(dialog::width(&figure), COMPACT_FIGURE)),
            Style::default().fg(if muted { MUTED } else { toned(node, FG) }),
        ),
    ];
    spans.extend(bar(
        node["value"].as_f64().unwrap_or(0.0),
        COMPACT_BAR,
        color,
    ));
    spans
}

/// A meter: its title and figure, a bar the width across, and its caption.
fn meter(node: &Value, width: usize) -> Vec<Line<'static>> {
    let muted = node["tone"] == "muted";
    let title_style = Style::default().fg(if muted { MUTED } else { FG });
    let mut lines = vec![
        title_line(
            vec![Span::styled(text(&node["title"]).to_owned(), title_style)],
            text(&node["text"]),
            Style::default().fg(if muted { MUTED } else { toned(node, FG) }),
            width,
        ),
        Line::from(bar(
            node["value"].as_f64().unwrap_or(0.0),
            width,
            toned(node, INK),
        )),
    ];
    let caption = text(&node["caption"]);
    if !caption.is_empty() {
        lines.push(Line::styled(
            fit(caption, width),
            Style::default().fg(MUTED),
        ));
    }
    lines
}

/// A sparkline's points: numbers, `None` for a gap.
fn points(node: &Value) -> Vec<Option<f64>> {
    node["points"]
        .as_array()
        .into_iter()
        .flatten()
        .take(240)
        .map(|point| point.as_f64().filter(|value| value.is_finite()))
        .collect()
}

/// The points spread over `columns`, each column the mean of its points; a
/// column with none is a gap.
fn columns_of(points: &[Option<f64>], columns: usize) -> Vec<Option<f64>> {
    let count = points.len();
    if count == 0 || columns == 0 {
        return Vec::new();
    }
    (0..columns)
        .map(|column| {
            let start = column * count / columns;
            let end = ((column + 1) * count / columns).max(start + 1).min(count);
            let known: Vec<f64> = points[start..end].iter().flatten().copied().collect();
            (!known.is_empty()).then(|| known.iter().sum::<f64>() / known.len() as f64)
        })
        .collect()
}

/// The top the points scale to: `max`, else the largest point.
fn scale(node: &Value, points: &[Option<f64>]) -> f64 {
    node["max"]
        .as_f64()
        .filter(|max| *max > 0.0)
        .unwrap_or_else(|| points.iter().flatten().copied().fold(0.0, f64::max))
        .max(f64::MIN_POSITIVE)
}

/// How many eighths of `rows` a value fills.
fn level(value: f64, top: f64, rows: usize) -> usize {
    let most = rows * 8;
    let level = ((value / top).clamp(0.0, 1.0) * most as f64).round() as usize;
    if value > 0.0 { level.max(1) } else { level }
}

/// A sparkline's heading: title and caption, the figure at the end.
fn heading(node: &Value, width: usize) -> Line<'static> {
    let mut title = vec![Span::styled(
        text(&node["title"]).to_owned(),
        Style::default().fg(FG),
    )];
    let caption = text(&node["caption"]);
    if !caption.is_empty() {
        title.push(Span::styled(
            format!("  {caption}"),
            Style::default().fg(MUTED),
        ));
    }
    let muted = node["tone"] == "muted";
    title_line(
        title,
        text(&node["text"]),
        Style::default().fg(if muted { MUTED } else { toned(node, FG) }),
        width,
    )
}

/// A `line` sparkline: oldest point first across the width, rising in
/// eighths, its top in the line's colour over a faint fill; a gap is blank.
fn sparkline(node: &Value, width: usize) -> Vec<Line<'static>> {
    let points = points(node);
    let top = scale(node, &points);
    let columns = columns_of(&points, width);
    let line = toned(node, INK);
    let fill = faint(line, 0.35);
    let mut lines = vec![heading(node, width)];
    for row in 0..LINE_ROWS {
        let base = (LINE_ROWS - 1 - row) * 8;
        let mut spans: Vec<Span<'static>> = Vec::new();
        for column in &columns {
            let Some(value) = column else {
                spans.push(Span::raw(" "));
                continue;
            };
            let level = level(*value, top, LINE_ROWS);
            let here = level.saturating_sub(base).min(8);
            // The cell the line's top is in draws in its colour.
            let is_top = here > 0 && level <= base + 8;
            let color = if is_top { line } else { fill };
            spans.push(Span::styled(RISING[here], Style::default().fg(color)));
        }
        lines.push(Line::from(spans));
    }
    lines
}

/// A `bars` sparkline: one bar per point side by side on a track, a column
/// apart while they fit; the heading as wide as the bars.
fn bars(node: &Value, width: usize) -> Vec<Line<'static>> {
    let points = points(node);
    let top = scale(node, &points);
    let (shown, gap) = if points.len() * 2 <= width + 1 {
        (points.clone(), true)
    } else if points.len() <= width {
        (points.clone(), false)
    } else {
        (columns_of(&points, width), false)
    };
    let drawn = if gap {
        (shown.len() * 2).saturating_sub(1)
    } else {
        shown.len()
    };
    let head_width = dialog::width(text(&node["title"]))
        + dialog::width(text(&node["caption"]))
        + if text(&node["caption"]).is_empty() {
            0
        } else {
            2
        }
        + dialog::width(text(&node["text"]))
        + 3;
    let mut lines = vec![heading(node, drawn.max(head_width).min(width))];
    let color = toned(node, INK);
    for row in 0..BAR_ROWS {
        let base = (BAR_ROWS - 1 - row) * 8;
        let mut spans: Vec<Span<'static>> = Vec::new();
        for (index, point) in shown.iter().enumerate() {
            if gap && index > 0 {
                spans.push(Span::raw(" "));
            }
            let here = point.map_or(0, |value| {
                level(value, top, BAR_ROWS).saturating_sub(base).min(8)
            });
            spans.push(Span::styled(
                RISING[here],
                Style::default().fg(color).bg(SURFACE),
            ));
        }
        lines.push(Line::from(spans));
    }
    lines
}

/// A table cell's words and style: a string, or a span with its own tone.
fn cell(value: &Value, muted: bool) -> (String, Style) {
    let (words, style) = match value {
        Value::String(words) => (words.as_str(), Style::default().fg(FG)),
        Value::Object(_) => {
            let style = if value["faint"] == true {
                Style::default().fg(MUTED)
            } else {
                Style::default().fg(toned(value, FG))
            };
            (text(&value["text"]), style)
        }
        Value::Number(_) | Value::Bool(_) => return (value.to_string(), Style::default().fg(FG)),
        _ => ("", Style::default().fg(FG)),
    };
    let style = if muted { style.fg(MUTED) } else { style };
    (dialog::one_line(words).into_owned(), style)
}

/// A table: its title, the columns' labels over a rule, then each row, the
/// end-aligned columns' figures flush right; `empty` with no rows.
fn table(node: &Value, width: usize, narrow: bool) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let title = text(&node["title"]);
    if !title.is_empty() {
        lines.push(Line::styled(fit(title, width), Style::default().fg(FG)));
    }
    let empty: Vec<Value> = Vec::new();
    let rows = node["rows"].as_array().unwrap_or(&empty);
    if rows.is_empty() {
        let empty = text(&node["empty"]);
        if !empty.is_empty() {
            lines.push(Line::styled(fit(empty, width), Style::default().fg(MUTED)));
        }
        return lines;
    }
    // The columns shown: at this width, at most eight.
    let columns: Vec<(usize, &Value)> = node["columns"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .take(8)
        .enumerate()
        .filter(|(_, column)| !(narrow && column["narrow"] == false))
        .collect();
    let cells: Vec<(Vec<(String, Style)>, bool)> = rows
        .iter()
        .take(64)
        .map(|row| {
            let muted = row["tone"] == "muted";
            let values = row["cells"].as_array().unwrap_or(&empty);
            (
                columns
                    .iter()
                    .map(|(at, _)| cell(values.get(*at).unwrap_or(&Value::Null), muted))
                    .collect(),
                muted,
            )
        })
        .collect();
    let mut widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(at, (_, column))| {
            cells
                .iter()
                .map(|(row, _)| dialog::width(&row[at].0))
                .chain([dialog::width(text(&column["label"]))])
                .max()
                .unwrap_or(0)
        })
        .collect();
    // Too wide: the first column that is words gives way first.
    let natural = |widths: &[usize]| {
        widths.iter().sum::<usize>() + COLUMN_GAP * widths.len().saturating_sub(1)
    };
    if natural(&widths) > width
        && let Some(words) = columns
            .iter()
            .position(|(_, column)| column["align"] != "end")
    {
        let over = natural(&widths) - width;
        widths[words] = widths[words].saturating_sub(over).max(4);
    }
    let end = |at: usize| columns[at].1["align"] == "end";
    let line_of = |row: &[(String, Style)]| {
        let mut spans = Vec::new();
        for (at, (words, style)) in row.iter().enumerate() {
            if at > 0 {
                spans.push(Span::raw(" ".repeat(COLUMN_GAP)));
            }
            let words = fit(words, widths[at]);
            let room = pad(dialog::width(&words), widths[at]);
            // The last column needs no trailing room.
            let last = at + 1 == row.len();
            if end(at) {
                spans.push(Span::raw(room));
                spans.push(Span::styled(words, *style));
            } else {
                spans.push(Span::styled(words, *style));
                if !last {
                    spans.push(Span::raw(room));
                }
            }
        }
        Line::from(spans)
    };
    let labels: Vec<(String, Style)> = columns
        .iter()
        .map(|(_, column)| {
            (
                text(&column["label"]).to_owned(),
                Style::default().fg(MUTED),
            )
        })
        .collect();
    lines.push(line_of(&labels));
    lines.push(Line::styled(
        "─".repeat(natural(&widths).min(width)),
        Style::default().fg(SURFACE),
    ));
    for (row, _) in &cells {
        lines.push(line_of(row));
    }
    lines
}
