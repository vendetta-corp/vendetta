# Chooser

Rules for the chooser, `vendetta tui` (`apps/tui`, binary `vendetta-tui`), and the core pieces it relies on, in `src/chooser/`: navigation, history, the choosers that show, titles, and `vendetta open`. `vendetta` with no command prints its help; the terminals' chooser, history, and overview keys run `vendetta tui`, their navigation keys other `vendetta` commands.

## Files

- `apps/tui/src/ui.rs` and `apps/tui/src/ui/`: the chooser's state and tree; `event_loop.rs` (background reads, polling, capture, drawing, events), `keys.rs` (what keys, pastes, and clicks do), `rebuild.rs` (rows from what the worker lists), `draw.rs` (rendering), and `screen.rs`, the `Screen` trait the dialogs and the tasks and schedules screens implement.
- `apps/tui/src/config.rs`: `[tui]`, the chooser's settings, with the shared `icons` and `[master]`; the worker ignores `[tui]`.
- `apps/tui/src/chooser_layout.rs`: `[tui.layout]`, where the chooser's panels go and how big they are.
- `apps/tui/src/server.rs`: the chooser's connection to the worker's control socket. The chooser uses only wire types (`vendetta-protocol`, `vendetta-schedule`, `vendetta-app-wire`) and shared crates, never the worker's modules; what it needs from the worker is a method.
- The shared kit (`crates/kit`) words and orders what the apps also show: search folding, task order and labels (through `ui-common`'s task model), schedule run labels, and cron in words.
- `apps/tui/src/launch_options.rs`, `harnesses.rs`: the worker's `launch_options` and `harnesses`: provider names.
- `apps/tui/src/terminal.rs`: `vendetta_terminal::client::Terminals`, the terminals over their sockets: pane tree, preview, typing, navigation; launches with no place to follow go to `[launch] terminal`.
- `apps/tui/src/dialog.rs`: the shared modal look: frames, fields, menus, and hints.
- `apps/tui/src/{tasks_ui,scheduling_ui,people_ui}.rs`: the tasks/calendar, schedules, and People screens.
- `apps/tui/src/pages_ui.rs`: the overview (`w`, `--overview`): the home `nav` page (the dashboard's), other `nav` pages as tabs, through `ui_page` and `ui_call`; its cards open, message, answer, and hand the rest to the tree's flows.
- `apps/tui/src/pages_ui/forward.rs`: a page's `forward`: the live agents to pick, then the Message prompt with the draft. `apps/tui/src/clipboard.rs`: `{copy}` through OSC 52.
- `apps/tui/src/plugin_page.rs`: the generic [plugin page](plugin-ui.md) renderer: the kit's kinds, filter, search, and focus; nothing one plugin's. A page without lanes is a document (`plugin_page/document.rs`): rows that scroll, diffs line by line, marks.
- `src/chooser/navigation.rs`: the CLI's navigation (`master-focus`, `agent-focus`, `last-agent`, `agents-layout`): the worker's `master_location`, `agent_location`, and `previous_agent` name the pane, and the command shows it; the worker's `open_project` opens a project header's session for the chooser.
- `src/chooser/choosers.rs` and the chooser's `announce` (`event_loop.rs`): it says it shows (`chooser_shown`), on a connection of its own, and the Master key where it shows reaches it as `focus_master`, so its own binding decides what that does.
- `src/chooser/history.rs`: bounded lifecycle journals, deduplication, server identity, and observed fallback.
- `src/chooser/titles.rs`: terminal titles and Codex conversation names.
- `apps/tui/src/graphics.rs`: optional Kitty graphics (glyph fallbacks live in `crates/ui-common`).
- `apps/tui/src/preview.rs`: terminal emulator and viewport scrolling.
- `apps/tui/src/keys.rs`, `config.example.toml`: shortcuts, defaults.
- `apps/tui/src/chat/`, `ui/chats.rs`: Chats; see `chooser-chats.md`.
- `apps/tui/src/ui/chat_panel.rs`: the preview's chat (Alt+v), Chats' `ChatView` drawing only the open chat, and which agents only a worker's screen or only a chat can show.
- `apps/tui/src/config.rs`: also `[tui.profiles]`, merged over `[tui]` table by table; `vendetta-tui check` is what `vendetta config check` runs for `[tui]`.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- The default layout is the projects view: the projects on the left with the selected
  project's agents beneath them, as the tree shows them, history top right, and the
  preview below it. `[tui.layout]` places and sizes every panel, and lists `tree` instead
  for every project's agents in one list. A layout that makes no sense falls back to
  the default, and the chooser says why. In the projects view Enter (or a hint that
  opens at once) and Right move into a project's agents and Left from their first
  level back, returning to the agent last selected there, and Esc there goes back too;
  Enter on a project with nothing beneath it opens its session. Search filters the list
  it began in: the projects by name, or one project's agents, the other projects whole;
  Enter keeps the filter and the selection in that list. Tab, hints, Esc among the
  projects, and `g` act as in the tree. Each project row counts its agents by state and its exited conversations beside
  its name, each count before its state's icon, only the states it has. The projects view previews only a live agent
  (in the agents list or history); otherwise history takes the preview's room. Compact
  mode shows one list at a time: the projects, or the selected project's agents.
- Defaults show agents and expand sessions to tabs; panes appear on demand.
  Esc in the tree clears the search and filters and shows every project, the way
  to reach one with no agent, whatever the configured view.
- Compact mode defaults to auto below 100 columns or 24 rows. Preserve session
  names, agent badges/statuses, history, hints, and selection across resizing;
  hide auxiliary chrome and preview. Keep search/errors and help accessible on
  phone-sized terminals. Respect compact mode/threshold and history settings.
- History defaults to the top of the right column, and in compact mode to the lower
  half of the list's area. `g` changes focus; hints and
  preview follow configurable initial `focus` and the `--focus` override. If history
  is disabled, start on the tree. Popup launchers must pass the override through.
  Show the latest tracked event per live agent, matching the HUD's states, titles,
  and recency, followed by recorded exited conversations. Initialize live agents
  in HUD running-first order and exited entries newest-first, then keep history
  order for the chooser's lifetime regardless of keyboard focus. Refresh entries
  in place and append new agents; reopening picks up the current ranking. The HUD
  remains live-only and continues reordering. Mark archives as exited and never
  preview or navigate their surviving shell. Enter restores the exact recorded
  conversation into a fresh managed terminal on the same socket, retaining its
  logical project and immutable launch profile. Preserve original project tabs,
  dead/idle shells, layouts, and foreground/background jobs; never reuse a pane
  or old live tmux ID for managed restoration.
  Require usable provider/session/cwd metadata; never guess a session.
  Project headers open normally even when every conversation is archived: keep
  the existing session and active tab, or create an ordinary shell in the recorded
  project directory. Do not resume conversations or require provider resume IDs
  when opening the project header.
  `x` confirms deletion of exited history, preserving conversation files and processes
  while durably requesting cleanup of its exact associated Telegram topics.
  Live tree targets and tagged selections enumerate all affected conversations and
  topics before close confirmation. Offline cleanup stays pending in the existing
  worker's lifecycle journal; uncertain dispatch is never replayed. Persist deletion
  across refresh and reopen. A restored conversation replaces its archived process. Keep live
  idle/waiting agents. Dedupe across linked sessions
  before limits and filters. Identify agents by server, provider, PID, and process start time. Keep selection on the
  same agent when its event is replaced, and reject closed targets. Use icons for
  activity states, without redundant text
  labels. Retain archives across server/boot lifetimes on the same socket; never
  reuse old live tmux IDs. Include boot identity in live matching. Place gray
  archives at recorded project/window indices when empty or shell-only; a new
  non-shell process takes precedence, with the archive retained in history. The
  projects view lists a project's vendetta.toml row, then its schedules, then its
  live agents most recently active first, then its other tabs in order, then its
  archives most recently active first; each row keeps the rows beneath it.
  Enter restores and `x` deletes archives in either view, including with the history
  panel hidden. Immediate jump hints use the same opening path; preserve
  `confirm_jumps` and use the configured confirm key, not a separate restore action.
  Recover a missing cwd only from exact validated session metadata;
  never guess unrecorded project/window locations.
- Tab and Shift+Tab select the next and previous project headers, wrapping among
  filtered sessions and skipping their tabs and panes. Enter opens the selection.
- Provider badges and status icons accompany titles. Session rows in the tree show one
  status icon per agent in tab/pane order, without provider labels or counts.
- Every displayed jump hint works directly. Reserve command keys from hint
  prefixes; subsequent hint letters must not trigger ordinary commands. Hints
  select by default and Enter opens; `confirm_jumps = false` opens immediately.
- Relative hints default on: selection is 0, following visible rows are 1, 2, 3,
  wrapping through rows above. Freeze the hint mapping while a hint is being typed.
- Route keyboard actions through `apps/tui/src/keys.rs`. Derive help and footer keys from
  configuration and exclude bound characters from hint prefixes. Keep text input
  separate from ordinary commands.
- Nerd Font glyphs and Kitty graphics are optional. Preserve per-icon fallbacks
  and release graphics when the chooser closes.
- Preview is read-only until explicitly entered with the configured shortcut.
  Then forward keys and bracketed paste only to the pinned pane/process; Ctrl+C
  belongs to that terminal. The configured entry key toggles back to navigation;
  it and the additional return key stay local. Preserve list
  selection, reject closed/restarted targets, clean up temporary paste buffers,
  and resize only an agent's pane in its owned Agents window that no client shows
  and whose size is not set by hand: zoomed on it and sized to the preview, until
  a client shows the window again. Compact interaction uses the full content area.
  Keep its configurable frame rate independent of agent scanning; don't add input
  polling or capture time to the frame interval. Pause capture when hidden or in help.
  Keep prompt/footer rows beneath the cursor visible when following near the bottom.
- The preview shows the selected agent's terminal or its chat (owner, 2026-12-03):
  Alt+v switches, `[tui.preview] show` picks the first, per profile. The chat is
  Chats' own `ChatView` with only the open chat drawn and the list's keys ignored;
  its message box takes keys only after Shift+Enter, and Esc leaves the box, then the
  chat. An agent in a sandbox, shared, or on another worker shows the screen the
  worker's `screen` reads (routed through the coordinator), once a second, labelled
  read-only; one in no pane anywhere shows its chat with the reason on one line.
- `[tui.profiles.NAME]` overrides `[tui]` (owner, 2026-12-03); every profile is
  checked whichever is chosen, and an unknown one is an error. `exit_on_jump = false`
  shows the jump's target and keeps the chooser open: only Abort (Ctrl+C) closes it.
- Navigate with exact tmux IDs and the originating client, including linked windows.
  Pass popup commands as an argument vector to bypass shell startup; pass ordinary
  tmux arguments directly too.

## Validation

For navigation, input handling, or terminal rendering, build with
`cargo build --profile itest --locked` and run `python3 tests/tmux_smoke.py` and `python3 tests/tmux_history.py`.
Preview changes also run `python3 tests/tmux_preview.py`; use `--socket` for an
owned-session animation check on the live server and `--fps` to check overrides.
Input changes run `python3 tests/tmux_input.py`, also with `--socket` on the live
server after installing its documented extended-key settings. Never type into user panes.

Chooser tests run an owned worker (`tests/owned_worker.py`) on their isolated
state, since the chooser gets agents and history and acts through it; give the
worker a config whose `[plugins.terminal-tmux] socket` names the test's server. Every
process reaches tmux through that worker's tmux plugin, so tests of tmux alone start one too:
`owned_worker.tmux_host`, which `tests/tmux_control.py`'s `Worker` starts on its own,
with the test's config. `owned_worker.Control` is a control-socket client.
The tests use isolated servers. For a live integration check, install the current
binary, then run `python3 tests/tmux_live.py`; add `--kitty` for graphics checks.
The live popup binding launches the installed binary even when the test's
`--binary` argument points elsewhere.
