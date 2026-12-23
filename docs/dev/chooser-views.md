# Chooser: the preview's chat, Chats' menus, profiles

The rest of the chooser: [chooser.md](chooser.md); Chats: [chooser-chats.md](chooser-chats.md).

## Behavior to preserve

- The preview shows the selected agent's terminal or its chat (`apps/tui/src/ui/chat_panel.rs`): Alt+v switches, `[tui.preview] show` picks the first. The chat is Chats' `ChatView` drawing only the open chat; after Shift+Enter its keys act as in Chats (`ui::chats::chat_outcome`): list keys go on to the Chats view, the box keeps Shift+Enter and Alt+q, Esc leaves the box then the chat.
- An agent in a sandbox, shared, or on another worker shows the worker's `screen` (through the coordinator), once a second, labelled read-only; one in no pane shows its chat with the reason on one line.
- Once Chats has its link, agent rows and history entries show their chat's unread replies. A chooser with `exit_on_jump = false` or chats in its preview links at start; others when Chats or the preview's chat first shows.
- The switcher's footer names Ctrl+g and Alt+v; while the preview's box has the keys, it lists the box's keys.
- `[tui.profiles.NAME]` merges over `[tui]` table by table; every profile is checked whichever is chosen, an unknown one is an error. `vendetta config check` runs `vendetta-tui check` for `[tui]`. `exit_on_jump = false` shows the jump's target and keeps the chooser open; only Abort (Ctrl+C) closes it (`leave!` in `event_loop.rs`).
- The chooser manages no people, sharing, or sandboxes: those are the CLI's (`vendetta people`, `share`, `sandbox`). It lists their agents and opens them.

## Chats' chat menu and page letters

- Alt+. lists the chat's actions as `vendetta_kit::chat_menu` decides them (the iOS and web row menus, open-chat bar menus and swipes too; cases in `fixtures/kit/chat_menu.json`), then plugins' `chat_menu` items (read from `ui` frames before the chat engine, which drops them); open, retry, voice and voice mode left out. Interrupt shows only while the agent is Running (not Starting or team-working); other items the kit disables (Restart while a Stop reached it, an action on its way) are dimmed and do nothing. Toasts are the kit's `agent_toast`; the list is `list_view::view` (exited, once); rows draw `chat_row::look`'s mark. Restart asks first, and again with force when refused as busy. Pins are per device (`chat_pins`). Usage & context reads `agents info` at once and every 10 s while shown (never a toast) and offers `set_choice` only where the harness has `changes_model_live` and the chat is not ended, shared, or a sandbox's.
- A plugin page's letter is the `letter` the worker gives its contribution ([plugin-ui.md](plugin-ui.md)), the same on every client; `g` then the letter opens it in Chats, the preview's chat, and the Overview.
- The list holds its order for `HOLD` after a key, so a digit opens the chat it showed; added or removed chats list at once. Ctrl+c in a box with text clears it (Ctrl+z undoes) before quitting.

## Validation

`cargo nextest run -p vendetta-tui profiles the_preview_shows an_agent_outside`; `tests/tmux_chats.py` (a `--profile` chooser: preview chat, Alt+v, `exit_on_jump = false`); `tests/tmux_chats_fleet.py` (another worker's agent's read-only screen and chat).
