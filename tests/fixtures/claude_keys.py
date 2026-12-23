"""Keys for a dialog of Claude Code."""

import re

from .waiting import wait


def taken(screen, press, message):
    """Waits until the dialog on `screen` takes keys, which Claude refuses for a moment
    after it draws one: Down is pressed until the mark leaves its first choice."""
    def moved():
        shown = screen()
        if '❯ 1. ' in shown:
            press('Down')
        return re.search(r'❯ [2-9]\. ', shown)

    wait(moved, message)
