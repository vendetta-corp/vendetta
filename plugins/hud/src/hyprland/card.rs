//! Drawing a section into its card.
use crate::{
    open::{Click, Clicks},
    section::{Color, Row, Section, Text},
};
use gtk::{glib, prelude::*};
use gtk4 as gtk;
use muxscope_hyprland_ui::{
    panel::{self, Card},
    theme::Theme,
};

pub const CSS: &str = "
    .section-glyph { min-width: 1.3em; }
    .section-detail { margin-left: 6px; }
";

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
            match span.color {
                Some(value) => format!(
                    "<span foreground=\"{}\">{escaped}</span>",
                    color(value, theme)
                ),
                None => escaped.to_string(),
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
        card.peek.append(&self::row(row, index, theme, clicks));
    }
    let list = gtk::Box::new(gtk::Orientation::Vertical, 2);
    for row in &section.rows {
        list.append(&self::row(row, index, theme, clicks));
    }
    match list.first_child() {
        // Past `visible` rows the rest scroll, each as tall as the first.
        Some(first) if section.visible > 0 && section.rows.len() > section.visible => {
            let (_, height, _, _) = first.measure(gtk::Orientation::Vertical, -1);
            let rows = i32::try_from(section.visible).unwrap_or(i32::MAX);
            let scroller = gtk::ScrolledWindow::new();
            scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            scroller.set_propagate_natural_height(true);
            scroller.set_max_content_height((height + 2).saturating_mul(rows));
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

fn row(row: &Row, index: usize, theme: &Theme, clicks: &Clicks) -> gtk::Box {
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
    if !row.detail.is_empty() {
        let detail = label(&row.detail, theme);
        detail.add_css_class("panel-muted");
        detail.add_css_class("section-detail");
        detail.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        detail.set_max_width_chars(22);
        line.append(&detail);
    }
    if !row.tooltip.is_empty() {
        line.set_tooltip_text(Some(&row.tooltip));
    }
    let click = match (&row.agent, row.command.is_empty()) {
        (Some(pane), _) => Some(Click::Agent(pane.clone())),
        (None, false) => Some(Click::Command(row.command.clone())),
        (None, true) => None,
    };
    if let Some(click) = click {
        line.add_css_class("panel-link");
        line.set_cursor_from_name(Some("pointer"));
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
        line.add_controller(gesture);
    }
    line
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
            Span {
                text: "plain".into(),
                color: None,
            },
            Span::new("x", Color::hex(0xa6e3a1)),
        ]);
        assert_eq!(
            markup(&text, &theme),
            format!(
                "<span foreground=\"{}\">&lt;b&gt;1&lt;/b&gt; &amp; </span>plain\
                 <span foreground=\"#a6e3a1\">x</span>",
                theme.error.css()
            )
        );
    }
}
