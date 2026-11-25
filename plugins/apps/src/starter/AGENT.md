# Tracker

A checklist the owner ticks off and sends back to you.

State (`state.json`, the page's saved state): `{"version": 1, "title": TEXT, "items": [TEXT], "done": {INDEX: true}}`.
Write `title` and `items` for what the owner should do; keep `version`, and clear `done` for a fresh list.

The page sends `Done:` and the items ticked, one a line. Reply to what was done and update the state for next time.
