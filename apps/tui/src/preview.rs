//! The preview: a pane's screen in a terminal emulator, and a viewport
//! that scrolls it.

use ratatui::{layout::Rect, style::Style};
use tui_term::{vt100, widget::Screen};

pub(crate) struct Preview {
    parser: vt100::Parser,
    /// The pane's screen it was made from: none for a worker's.
    of: Option<vendetta_terminal::Screen>,
}

impl Preview {
    pub fn new(text: &str, width: u16, height: u16, x: u16, y: u16, cursor: bool) -> Self {
        let mut parser = vt100::Parser::new(height.max(1), width.max(1), 0);
        // capture-pane emits physical screen rows. Position each explicitly so a
        // full last row cannot wrap and scroll the captured screen upwards.
        for (row, line) in text
            .split_terminator('\n')
            .take(height as usize)
            .enumerate()
        {
            parser.process(format!("\x1b[{};1H", row + 1).as_bytes());
            parser.process(line.as_bytes());
        }
        parser.process(
            format!(
                "\x1b[{};{}H\x1b[?25{}",
                y + 1,
                x + 1,
                if cursor { 'h' } else { 'l' }
            )
            .as_bytes(),
        );
        Self { parser, of: None }
    }

    /// Whether it shows `screen` already: its title is not drawn.
    pub fn shows(&self, screen: &vendetta_terminal::Screen) -> bool {
        self.of.as_ref().is_some_and(|of| {
            of.text == screen.text
                && (of.width, of.height) == (screen.width, screen.height)
                && (of.cursor_x, of.cursor_y, of.cursor_visible)
                    == (screen.cursor_x, screen.cursor_y, screen.cursor_visible)
        })
    }

    pub fn size(&self) -> (u16, u16) {
        self.parser.screen().size()
    }

    #[cfg(test)]
    pub fn screen(&self) -> &vt100::Screen {
        self.parser.screen()
    }

    pub fn viewport(&self, scroll: &mut Scroll, area: Rect) -> Viewport<'_> {
        let (height, width) = self.size();
        if scroll.follow {
            let cursor = self.parser.screen().cursor_position().0;
            let bottom = height.saturating_sub(area.height);
            // Input prompts can have borders, hints, or status rows beneath the
            // cursor. Keep those rows when the cursor fits in the bottom view.
            scroll.row = if cursor >= bottom {
                bottom
            } else {
                cursor.saturating_sub(area.height.saturating_sub(1))
            };
            scroll.col = 0;
        }
        scroll.row = scroll.row.min(height.saturating_sub(area.height));
        scroll.col = scroll.col.min(width.saturating_sub(area.width));
        Viewport {
            screen: self.parser.screen(),
            row: scroll.row,
            col: scroll.col,
            width: area.width,
        }
    }
}

pub(crate) struct Scroll {
    pub row: u16,
    pub col: u16,
    pub follow: bool,
}

impl Default for Scroll {
    fn default() -> Self {
        Self {
            row: 0,
            col: 0,
            follow: true,
        }
    }
}

impl Scroll {
    pub fn shift(&mut self, rows: i16, cols: i16) {
        self.follow = false;
        self.row = self.row.saturating_add_signed(rows);
        self.col = self.col.saturating_add_signed(cols);
    }
}

pub(crate) struct Viewport<'a> {
    screen: &'a vt100::Screen,
    row: u16,
    col: u16,
    width: u16,
}

impl Screen for Viewport<'_> {
    type C = vt100::Cell;
    fn cell(&self, row: u16, col: u16) -> Option<&Self::C> {
        let cell = self
            .screen
            .cell(row.saturating_add(self.row), col.saturating_add(self.col))?;
        // Empty cells at viewport edges are supplied by the widget's reset style.
        if (col == 0 && cell.is_wide_continuation()) || (col + 1 == self.width && cell.is_wide()) {
            return None;
        }
        Some(cell)
    }
    fn hide_cursor(&self) -> bool {
        self.screen.hide_cursor()
    }
    fn cursor_position(&self) -> (u16, u16) {
        let (row, col) = self.screen.cursor_position();
        (
            row.checked_sub(self.row).unwrap_or(u16::MAX),
            col.checked_sub(self.col).unwrap_or(u16::MAX),
        )
    }
}

pub(crate) fn style() -> Style {
    Style::reset()
}

/// A pane's screen, captured for the preview.
pub(crate) fn capture(
    terminals: &crate::terminal::Terminals,
    location: &crate::terminal::TerminalRef,
) -> anyhow::Result<Preview> {
    terminals.screen_at(location).map(shown)
}

/// `screen` as the preview draws it.
pub(crate) fn shown(screen: vendetta_terminal::Screen) -> Preview {
    let mut preview = Preview::new(
        &screen.text,
        screen.width,
        screen.height,
        screen.cursor_x,
        screen.cursor_y,
        screen.cursor_visible,
    );
    preview.of = Some(screen);
    preview
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{
        buffer::Buffer,
        style::{Color, Modifier},
        widgets::Widget,
    };
    use tui_term::widget::PseudoTerminal;

    #[test]
    fn mirrors_terminal_colors_attributes_unicode_and_full_last_row() {
        let preview = Preview::new(
            "\x1b[1;38;2;10;20;30;48;5;22mA界  \n\x1b[0m12345\n",
            5,
            2,
            4,
            1,
            false,
        );
        let area = Rect::new(0, 0, 5, 2);
        let mut buffer = Buffer::empty(area);
        let mut scroll = Scroll::default();
        PseudoTerminal::new(&preview.viewport(&mut scroll, area))
            .style(style())
            .render(area, &mut buffer);
        assert_eq!(buffer[(0, 0)].symbol(), "A");
        assert_eq!(buffer[(1, 0)].symbol(), "界");
        assert_eq!(buffer[(0, 0)].fg, Color::Rgb(10, 20, 30));
        assert_eq!(buffer[(4, 0)].bg, Color::Indexed(22));
        assert!(buffer[(0, 0)].modifier.contains(Modifier::BOLD));
        assert_eq!(buffer[(4, 1)].symbol(), "5");
        assert_eq!(buffer[(0, 1)].fg, Color::Reset);
    }

    #[test]
    fn viewport_follows_cursor_and_scrolls_without_reflowing_source() {
        let preview = Preview::new("012345\nabcdef\nABCDEF\n", 6, 3, 2, 2, true);
        let area = Rect::new(0, 0, 3, 2);
        let mut scroll = Scroll::default();
        let view = preview.viewport(&mut scroll, area);
        assert_eq!(view.cell(0, 0).unwrap().contents(), "a");
        assert_eq!(view.cursor_position(), (1, 2));
        scroll.shift(-1, 2);
        let view = preview.viewport(&mut scroll, area);
        assert_eq!(view.cell(0, 0).unwrap().contents(), "2");
        assert_eq!(view.cell(1, 2).unwrap().contents(), "e");
        assert_eq!(preview.size(), (3, 6));
    }

    #[test]
    fn following_keeps_footer_rows_below_the_cursor_visible() {
        let text = "row 0\nrow 1\nrow 2\nrow 3\ninput\nfooter\n";
        let preview = Preview::new(text, 8, 6, 0, 4, true);
        let mut scroll = Scroll::default();
        let view = preview.viewport(&mut scroll, Rect::new(0, 0, 8, 3));
        assert_eq!(view.cell(2, 0).unwrap().contents(), "f");
        assert_eq!(view.cursor_position(), (1, 0));

        let preview = Preview::new(text, 8, 6, 0, 1, true);
        let view = preview.viewport(&mut scroll, Rect::new(0, 0, 8, 3));
        assert_eq!(view.cell(0, 0).unwrap().contents(), "r");
        assert_eq!(view.cursor_position(), (1, 0));
    }
}
