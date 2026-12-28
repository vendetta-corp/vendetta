"""The chooser's screen as its tests read it: columns side by side with no frame between them. The
tree or the history is on the left, each row ` › HINT ...` (`›` on the selected one), the preview or
a project's own details on the right, under a title that starts where that column does."""
from pathlib import Path
import re
import tempfile

# A panel's title with its count, and the title of the column beside it.
TITLES = re.compile(r' \S.*?\b\d+/\d+\b.*? {3,}(?=\S)')


def left(screen):
    """The left column's rows; whole rows where nothing is beside it."""
    lines = screen.splitlines()
    edge = next((found.end() for line in lines if (found := TITLES.match(line))), None)
    return [line[:edge].rstrip() for line in lines]


def selected(screen):
    """The left column's selected row, or ''."""
    return next((row for row in left(screen) if row.startswith(' ›')), '')


def resize(tmux, wait, pane, width, height):
    """Resizes the window of the chooser in `pane` and waits until the chooser drew at that size:
    it clears the screen first, so nothing of its last layout, which tmux cuts to size, is left."""
    wait(lambda: tmux('capture-pane', '-p', '-t', pane).strip(), 'the chooser drew nothing')
    with tempfile.TemporaryDirectory(prefix='vt-chooser-') as folder:
        drawn = Path(folder) / 'drawn'
        drawn.touch()
        # Heard before its size is read: a client can bring it to that size in between, and then it
        # never redraws again.
        tmux('pipe-pane', '-t', pane, f"cat >> '{drawn}'")
        if tmux('display-message', '-p', '-t', pane, '#{window_width}x#{window_height}').strip() != f'{width}x{height}':
            tmux('resize-window', '-t', pane, '-x', str(width), '-y', str(height))
            wait(lambda: b'\x1b[2J' in drawn.read_bytes(), f'the chooser did not redraw at {width}x{height}')
        tmux('pipe-pane', '-t', pane)
