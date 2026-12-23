"""The chooser's screen as its tests read it: columns side by side with no frame between them. The
tree or the history is on the left, each row ` › HINT ...` (`›` on the selected one), the preview or
a project's own details on the right, under a title that starts where that column does."""
import re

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
