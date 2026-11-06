//! Drawing a section into its card.
use crate::{
    open::{Click, Clicks},
    section::{Color, Row, Section, Text, Timer},
};
use gtk::{glib, prelude::*};
use gtk4 as gtk;
use muxscope_hyprland_ui::{
    panel::{self, Card},
    theme::Theme,
};
use std::f64::consts::FRAC_PI_2;

pub const CSS: &str = "
    .section-glyph { min-width: 1.3em; }
    .section-detail { margin-left: 6px; }
    .section-note { margin-left: 2px; }
";

/// The timeout bar's height before Noctalia's scale.
const BAR: f64 = 3.0;

fn color(color: Color, theme: &Theme) -> String {
    match color {
        Color::Rgb(red, green, blue) => format!("#{red:02x}{green:02x}{blue:02x}"),
        Color::Primary => theme.primary.css(),
        Color::Text => theme.on_surface.css(),
        Color::Muted => theme.on_surface_variant.css(),
        Color::Error => theme.error.css(),
    }
}

/// Pango markup for `text`; its own text is never markup.
pub fn markup(text: &Text, theme: &Theme) -> String {
    text.spans()
        .iter()
        .map(|span| {
            let escaped = glib::markup_escape_text(&span.text);
            let mut attributes = String::new();
            if let Some(value) = span.color {
                attributes += &format!(" foreground=\"{}\"", color(value, theme));
            }
            for (on, attribute) in [
                (span.bold, " weight=\"bold\""),
                (span.italic, " style=\"italic\""),
                (span.code, " font_family=\"monospace\""),
            ] {
                if on {
                    attributes += attribute;
                }
            }
            if attributes.is_empty() {
                escaped.to_string()
            } else {
                format!("<span{attributes}>{escaped}</span>")
            }
        })
        .collect()
}

fn label(text: &Text, theme: &Theme) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_markup(&markup(text, theme));
    label
}

pub fn show(card: &Card, index: usize, section: &Section, theme: &Theme, clicks: &Clicks) {
    card.header.icon.set_text(&section.icon);
    card.header.icon.set_visible(!section.icon.is_empty());
    card.header.title.set_text(&section.title);
    card.header
        .summary
        .set_markup(&markup(&section.summary, theme));
    card.clear();
    if !section.error.is_empty() {
        let error = gtk::Label::new(Some(&section.error));
        error.add_css_class("panel-error");
        error.set_xalign(0.0);
        error.set_wrap(true);
        error.set_max_width_chars(40);
        card.body.append(&error);
        return;
    }
    if section.rows.is_empty() && !section.empty.is_empty() {
        let empty = gtk::Label::new(Some(&section.empty));
        empty.add_css_class("panel-muted");
        empty.set_xalign(0.0);
        card.body.append(&empty);
    }
    // The leading rows also show while the card is folded.
    for row in section.rows.iter().take(section.peek) {
        card.peek
            .append(&self::row(row, section.lines, index, theme, clicks));
    }
    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    for row in &section.rows {
        list.append(&self::row(row, section.lines, index, theme, clicks));
    }
    match list.first_child() {
        // Past `visible` rows the rest scroll, as tall as the first of them.
        Some(first) if section.visible > 0 && section.rows.len() > section.visible => {
            let width = card.width();
            let mut height = 0;
            let mut row = Some(first);
            for _ in 0..section.visible {
                let Some(shown) = row else { break };
                height += shown.measure(gtk::Orientation::Vertical, width).1 + 2;
                row = shown.next_sibling();
            }
            let scroller = gtk::ScrolledWindow::new();
            scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            scroller.set_propagate_natural_height(true);
            scroller.set_max_content_height(height);
            scroller.set_child(Some(&list));
            card.body.append(&scroller);
        }
        Some(_) => card.body.append(&list),
        None => {}
    }
    if !section.footer.is_empty() {
        let footer = label(&section.footer, theme);
        footer.add_css_class("panel-muted");
        footer.set_xalign(0.0);
        card.body.append(&footer);
    }
}

/// A row's line, its note under it, `lines` of it at most unless 0, and the
/// bar of its timer.
fn row(row: &Row, lines: usize, index: usize, theme: &Theme, clicks: &Clicks) -> gtk::Box {
    let cell = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.add_css_class("panel-row");
    for icon in &row.icons {
        let glyph = label(&Text::Spans(vec![icon.clone()]), theme);
        glyph.add_css_class("section-glyph");
        line.append(&glyph);
    }
    let text = label(&row.text, theme);
    panel::fill(&text);
    line.append(&text);
    // The tag keeps its whole width while the text before it gives way, and
    // shortens only when the card has no room left, never widening it.
    if !row.tag.is_empty() {
        let tag = label(&row.tag, theme);
        tag.add_css_class("section-tag");
        tag.set_ellipsize(gtk::pango::EllipsizeMode::End);
        tag.set_max_width_chars(12);
        line.append(&tag);
    }
    if !row.detail.is_empty() {
        let detail = label(&row.detail, theme);
        detail.add_css_class("panel-muted");
        detail.add_css_class("section-detail");
        detail.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        // A layer takes its content's natural width: beside a tag, the place
        // keeps less room, so the card stays as wide as configured.
        detail.set_max_width_chars(if row.tag.is_empty() { 22 } else { 12 });
        line.append(&detail);
    }
    cell.append(&line);
    if !row.note.is_empty() {
        let note = label(&row.note, theme);
        note.add_css_class("panel-text");
        note.add_css_class("section-note");
        note.set_xalign(0.0);
        note.set_hexpand(true);
        note.set_wrap(true);
        note.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        // Wrapped at the card's width, never widening it.
        note.set_max_width_chars(1);
        if lines > 0 {
            note.set_lines(i32::try_from(lines).unwrap_or(i32::MAX));
            note.set_ellipsize(gtk::pango::EllipsizeMode::End);
        }
        cell.append(&note);
    }
    if let Some(timer) = row.timer {
        cell.append(&bar(timer, theme));
    }
    if !row.tooltip.is_empty() {
        cell.set_tooltip_text(Some(&row.tooltip));
    }
    let click = match (&row.agent, row.command.is_empty()) {
        (Some(pane), _) => Some(Click::Agent(pane.clone())),
        (None, false) => Some(Click::Command(row.command.clone())),
        (None, true) => None,
    };
    if let Some(click) = click {
        cell.add_css_class("panel-link");
        cell.set_cursor_from_name(Some("pointer"));
        let (clicks, gesture) = (clicks.clone(), gtk::GestureClick::new());
        gesture.connect_released(move |_, _, _, _| {
            let _ = clicks.send((
                index,
                match &click {
                    Click::Agent(pane) => Click::Agent(pane.clone()),
                    Click::Command(argv) => Click::Command(argv.clone()),
                },
            ));
        });
        cell.add_controller(gesture);
    }
    cell
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

/// A thin bar that runs out with `timer`, redrawn each frame until it does.
fn bar(timer: Timer, theme: &Theme) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_height(theme.px(BAR).round().max(2.0) as i32);
    area.set_hexpand(true);
    let (track, fill) = (theme.outline.unit_rgb(), theme.primary.unit_rgb());
    area.set_draw_func(move |_, context, width, height| {
        let (width, height) = (f64::from(width), f64::from(height));
        let round = |context: &gtk::cairo::Context, length: f64| {
            let radius = (height / 2.0).min(length / 2.0);
            context.new_sub_path();
            context.arc(length - radius, radius, radius, -FRAC_PI_2, FRAC_PI_2);
            context.arc(radius, radius, radius, FRAC_PI_2, 3.0 * FRAC_PI_2);
            context.close_path();
        };
        context.set_source_rgba(track.0, track.1, track.2, 0.35);
        round(context, width);
        let _ = context.fill();
        let left = width * timer.remaining(now_ms());
        if left > 0.0 {
            context.set_source_rgb(fill.0, fill.1, fill.2);
            round(context, left);
            let _ = context.fill();
        }
    });
    area.add_tick_callback(move |area, _| {
        area.queue_draw();
        if now_ms() >= timer.end_ms {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    area
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::section::Span;

    #[test]
    fn markup_escapes_text_and_resolves_roles() {
        let theme = Theme::default();
        let text = Text::Spans(vec![
            Span::new("<b>1</b> & ", Color::Error),
            Span::plain("plain"),
            Span::new("x", Color::hex(0xa6e3a1)),
            Span::plain("y").bold().italic(),
            Span::plain("z").code(),
        ]);
        assert_eq!(
            markup(&text, &theme),
            format!(
                "<span foreground=\"{}\">&lt;b&gt;1&lt;/b&gt; &amp; </span>plain\
                 <span foreground=\"#a6e3a1\">x</span>\
                 <span weight=\"bold\" style=\"italic\">y</span>\
                 <span font_family=\"monospace\">z</span>",
                theme.error.css()
            )
        );
    }
}
