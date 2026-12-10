# Chooser: the preview's chat, Chats' menus, and profiles

The preview's two views of the selected agent, Chats' chat menu and page letters, and
`[tui.profiles]`. The rest of the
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
  (`m`, Tab, `/`, Alt+↓…) go on to the Chats view, the box keeps Chats' Shift+Enter and
  Alt+q (a new line, queue), and Esc leaves the box, then the chat, as Back does. An agent in a sandbox, shared, or on another worker shows the screen the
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

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

`cargo nextest run -p vendetta-tui profiles the_preview_shows an_agent_outside`;
`python3 tests/tmux_chats.py` (a `--profile` chooser: the preview's chat, Alt+v, and
`exit_on_jump = false`); `python3 tests/tmux_chats_fleet.py` (another worker's agent's
read-only screen and chat).

## Chats' chat menu and page letters

- Alt+. (the kit's `chatActions`, `chat_actions.rs`) lists the open chat's actions in
  `vendetta_kit::chat_menu` order, then the plugins' `chat_menu` items (`ui` frames, read
  before the chat engine, which drops them); voice and voice mode are left out. Team model &
  effort opens the team dialog for the manager the worker lists under the chat's
  conversation, wherever it runs. Restart asks first, and again with force when refused
  as busy (`Model::force_restart`). Pins are per device (remembered `chat_pins`), as the
  apps keep theirs; a picture file goes as it is, refused past the server's limits.
  Usage & context (`usage.rs`) reads `agents info` at once and every 10 s while it shows
  (`Model::infos`, a read never a toast), and offers `set_choice` where the harness has
  `changes_model_live` and the chat is neither ended, shared, nor a sandbox's.
- A plugin page's letter (`nav.rs`) is the `letter` the worker gives its contribution
  (`docs/dev/plugin-ui.md`), the same on every client. `g` then the letter opens it, in
  Chats (`goToPage`), the preview's chat, and the Overview (`go_to_page`).
- The list holds its rows' order for `HOLD` after a key in it (`relist`), so a digit
  opens the chat it showed; added or removed chats list at once. Back opens the chat
  open before (`previous_chat`). Ctrl+g hands the switcher the open chat's agent to
  select (`Outcome::Hide`). Ctrl+c in a message box with text clears it
  (`clear_box`, undone by Ctrl+z) before the chooser's quit.
- `fixtures/kit/chat_menu.json` (written by `web/scripts/chat-menu-fixture.ts` from web's
  `chatMenu`) is what the kit's `chat_menu` tests and web's both check, so the menus
  can't drift; regenerate it after changing web's.

## People's actions

- `people_ui/actions.rs` calls the worker's `people_*`, `share`, `unshare`, `leave_share`,
  `sandbox_project_create`, and `sharing_*` methods off the UI thread, as the app server
  maps the apps' requests; the overview's reader shows what changed. Menu letters never
  take a key menus move or close with (`h j k l q`; a test checks).
- Add follows its job in the overview's `jobs` and calls `people_connect` once it is
  done. Copies go through `clipboard.rs` (OSC 52), so they reach the terminal you
  type in, over SSH too. The QR code paints light modules white on black, so it scans
  on any theme. A plugin page (MCP tools, Secrets) closes People with `Keyed::Page`.
