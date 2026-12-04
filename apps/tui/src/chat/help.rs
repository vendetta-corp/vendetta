//! The Chats view's `?` overlay: every action by group, as the apps' cheat
//! sheet lists them, then the message box's own keys and the terminal's.
use super::keymap::ChatKeys;
use crate::dialog::{BG, BLUE, FG, MUTED, heading};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

/// The keys column's width.
const KEYS: usize = 18;

fn lines(keys: &ChatKeys, pages: &[(String, String)]) -> Vec<Vec<Line<'static>>> {
    let mut groups: Vec<(&'static str, Vec<Line<'static>>)> = Vec::new();
    // The plugins' pages by their letters, after the apps' Go to keys.
    let pages = pages
        .iter()
        .map(|(letter, title)| ("Plugin pages", title.clone(), vec![letter.clone()]));
    for (group, label, bound) in keys.help().into_iter().chain(pages) {
        if groups.last().is_none_or(|(name, _)| *name != group) {
            groups.push((group, vec![heading(group)]));
        }
        let bound = if bound.is_empty() {
            "—".to_owned()
        } else {
            bound.join("  ")
        };
        let pad = KEYS.saturating_sub(bound.width()).max(1);
        groups.last_mut().unwrap().1.push(Line::from(vec![
            Span::styled(bound, Style::default().fg(BLUE)),
            Span::raw(" ".repeat(pad)),
            Span::styled(label, Style::default().fg(FG)),
        ]));
    }
    groups.into_iter().map(|(_, lines)| lines).collect()
}

/// Draws the overlay centred in `area`, two columns where they fit, from
/// `scroll` lines down when it is taller than `area`; `scroll` is kept
/// within what there is to see.
pub(crate) fn draw_help(
    frame: &mut Frame,
    area: Rect,
    keys: &ChatKeys,
    pages: &[(String, String)],
    scroll: &mut usize,
) {
    let groups = lines(keys, pages);
    let total: usize = groups.iter().map(|g| g.len() + 1).sum();
    let columns = if area.width >= 110 { 2 } else { 1 };
    // Groups go to the left column until half the lines are there.
    let mut left: Vec<Line<'static>> = Vec::new();
    let mut right: Vec<Line<'static>> = Vec::new();
    for group in groups {
        let column = if columns == 2 && left.len() * 2 >= total {
            &mut right
        } else {
            &mut left
        };
        if !column.is_empty() {
            column.push(Line::default());
        }
        column.extend(group);
    }
    let widest = |lines: &[Line<'_>]| lines.iter().map(Line::width).max().unwrap_or(0);
    let width = (widest(&left) + widest(&right) + if columns == 2 { 4 } else { 0 } + 4) as u16;
    let height = (left.len().max(right.len()) + 2) as u16;
    let width = width.min(area.width);
    let overflows = height > area.height;
    let height = height.min(area.height);
    // Every line but the borders' shows at once.
    let room = usize::from(height.saturating_sub(2));
    *scroll = (*scroll).min(left.len().max(right.len()).saturating_sub(room));
    let offset = (*scroll as u16, 0);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BLUE))
        .title(Line::styled(
            " Keyboard shortcuts ",
            Style::default().fg(BLUE).bold(),
        ))
        .title_bottom(Line::styled(
            if overflows {
                " ↑↓ PgUp PgDn scroll · ? or Esc closes "
            } else {
                " ? or Esc closes "
            },
            Style::default().fg(MUTED),
        ))
        .style(Style::default().bg(BG).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let inner = Rect::new(
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(2),
        inner.height,
    );
    if columns == 2 {
        let first = (widest(&left) as u16 + 4).min(inner.width);
        frame.render_widget(
            Paragraph::new(left).scroll(offset),
            Rect {
                width: first,
                ..inner
            },
        );
        frame.render_widget(
            Paragraph::new(right).scroll(offset),
            Rect {
                x: inner.x + first,
                width: inner.width - first,
                ..inner
            },
        );
    } else {
        frame.render_widget(Paragraph::new(left).scroll(offset), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn screen(width: u16, height: u16) -> String {
        let mut terminal = ratatui::Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| draw_help(frame, frame.area(), &ChatKeys::default(), &[], &mut 0))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn it_lists_every_group_with_the_terminals_keys() {
        let shown = screen(140, 50);
        for text in [
            "GO TO",
            "CHATS",
            "LISTS",
            "THIS CHAT",
            "HELP",
            "MESSAGE BOX",
            "TERMINAL",
            "Ctrl+K",
            "Jump to a chat by name",
            "Alt+↓  J",
            "Ctrl+Enter  Alt+Q",
            "Ctrl+G",
            "Switcher or Chats",
        ] {
            assert!(shown.contains(text), "{text:?} in\n{shown}");
        }
        // One column on a narrow terminal still names the groups.
        assert!(screen(70, 80).contains("TERMINAL"));
    }

    #[test]
    fn a_short_terminal_scrolls_to_the_last_group() {
        let draw = |scroll: &mut usize| {
            let mut terminal = ratatui::Terminal::new(TestBackend::new(70, 20)).unwrap();
            terminal
                .draw(|frame| draw_help(frame, frame.area(), &ChatKeys::default(), &[], scroll))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..20)
                .map(|y| (0..70).map(|x| buffer[(x, y)].symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let top = draw(&mut 0);
        assert!(top.contains("GO TO") && !top.contains("TERMINAL"), "{top}");
        assert!(top.contains("scroll"), "{top}");
        let mut scroll = usize::MAX;
        let bottom = draw(&mut scroll);
        assert!(
            bottom.contains("Find in this chat") && !bottom.contains("GO TO"),
            "{bottom}"
        );
        assert!(scroll > 0 && scroll < usize::MAX);
    }
}
