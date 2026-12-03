# Chooser: the preview's chat and profiles

The preview's two views of the selected agent, and `[tui.profiles]`. The rest of the
chooser: [chooser.md](chooser.md); Chats: [chooser-chats.md](chooser-chats.md).

## Files

- `apps/tui/src/ui/chat_panel.rs`: the preview's chat (Alt+v): Chats' `ChatView` drawing
  only the open chat, its keys, and which agents only a worker's screen or only a chat
  can show (`worker_screen`, `chat_only`).
- `apps/tui/src/config.rs`: `[tui.profiles]`, merged over `[tui]` table by table;
  `vendetta-tui check` is what `vendetta config check` runs for `[tui]`
  (`src/worker/config_reload.rs`, through the registered `tui` command).
- `apps/tui/src/ui/event_loop.rs`: `leave!`, where `exit_on_jump` decides whether a jump
  ends the chooser.

## Behavior to preserve

- The preview shows the selected agent's terminal or its chat (owner, 2026-12-03):
  Alt+v switches, `[tui.preview] show` picks the first, per profile. The chat is
  Chats' own `ChatView` with only the open chat drawn; after Shift+Enter its keys act
  as in Chats (`ui::chats::chat_outcome`): a screen's key opens it, the list's keys
  (`m`, Tab, `/`, Alt+↓…) go on to the Chats view, and Esc leaves the box, then the
  chat, as Back does. An agent in a sandbox, shared, or on another worker shows the screen the
  worker's `screen` reads (routed through the coordinator), once a second, labelled
  read-only; one in no pane anywhere shows its chat with the reason on one line.
- Once Chats has its link, each agent's row and history entry shows its chat's unread
  replies beside its title, as Chats' list does. A chooser that stays open
  (`exit_on_jump = false`) or shows chats in its preview links at start; others when
  Chats or the preview's chat first shows.
- The switcher's footer names Ctrl+g (chats) and Alt+v (chat or terminal); while the
  preview's message box has the keys, the footer lists the box's keys instead.
- `[tui.profiles.NAME]` overrides `[tui]` (owner, 2026-12-03); every profile is
  checked whichever is chosen, and an unknown one is an error. `exit_on_jump = false`
  shows the jump's target and keeps the chooser open: only Abort (Ctrl+C) closes it.

## Validation

`cargo nextest run -p vendetta-tui profiles the_preview_shows an_agent_outside`;
`python3 tests/tmux_chats.py` (a `--profile` chooser: the preview's chat, Alt+v, and
`exit_on_jump = false`); `python3 tests/tmux_chats_fleet.py` (another worker's agent's
read-only screen and chat).
