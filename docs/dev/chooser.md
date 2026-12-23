# Chooser

`vendetta tui` (`apps/tui`, binary `vendetta-tui`) and the core's side in `src/chooser/`. Start, jump dialog, Place: [chooser-start.md](chooser-start.md); Chats: [chooser-chats.md](chooser-chats.md); preview's chat, menus, profiles: [chooser-views.md](chooser-views.md); secrets and page controls: [chooser-secrets.md](chooser-secrets.md).

## Files

- `apps/tui/src/server.rs`: the worker's control socket. A message, an answer or a launch may wait for a sandbox's link: it goes over `server::dedicated`, off the key thread (`App::wait_for`). The chooser uses only wire types (`vendetta-protocol`, `vendetta-schedule`, `vendetta-app-wire`) and shared crates, never the worker's modules: what it needs is a worker method.
- Wording and order the apps also show (search folding, task order and labels, run labels, cron in words) live in `crates/kit`.
- `[tui]` (`apps/tui/src/config.rs`) is the chooser's alone; the worker ignores it.
- `apps/tui/src/plugin_page.rs`: the generic [plugin page](plugin-ui.md) renderer; nothing one plugin's goes there.
- The Master key where a chooser shows reaches it as `focus_master` (announced by `chooser_shown`, `src/chooser/choosers.rs`), so its own binding decides.

## Behavior to preserve

The owner's rules: change only when asked; add new ones here.

### Layout and navigation

- Default is the projects view: projects left with the selected project's agents beneath, history top right, preview below. `[tui.layout]` places and sizes panels; `tree` lists every project's agents in one list. A nonsensical layout falls back to the default and says why.
- Projects view: Enter (or an immediate hint) and Right enter a project's agents; Left from their first level and Esc go back, reselecting the agent last selected there. Enter on a project with nothing beneath opens its session. Search filters the list it began in (projects by name, or one project's agents, other projects whole); Enter keeps filter and selection. Tab, hints, Esc among projects, and `g` act as in the tree.
- A project row counts its agents per state, then exited conversations, each count before its state icon, only states present. The projects view previews only a live agent; otherwise history takes the preview's room. Compact mode shows one list at a time.
- Agents shown and sessions expanded to tabs by default; panes on demand. Esc in the tree clears search and filters and shows every project, whatever the view.
- Compact mode: auto below 100 columns or 24 rows (configurable). Across resizes keep names, badges, statuses, history, hints, selection; hide chrome and preview; keep search, errors, and help reachable.
- Tab/Shift+Tab move between project headers, wrapping among filtered sessions, skipping tabs and panes. Enter opens; an agent per `[tui] enter`, or `picker_enter` under `--picker`.
- Session rows: one status icon per agent in tab/pane order, no provider labels or counts. Titles carry provider badges and state icons, no redundant text.
- Navigate with exact tmux IDs and the originating client, linked windows included. Pass popup commands and ordinary tmux arguments as argv, never through a shell.

### By state, peek, approve

- `U` shows every live agent by group (`ui/states.rs`; the Master first, then the kit's sections from `list_state::by_state`: Needs you, Review, Working, Snoozed and Settled folded), drawn in place of the lists with the tree untouched; it never makes a group a project row. Snoozed, settled and git come from the Chats model by conversation key; with Chats not connected every agent lists as awake. The right column is `chat_row::right`.
- Snooze and Settle live in the Chats Alt+. menu (`chat/chat_actions.rs`, `chat/snooze.rs`): the kit's `snooze::choices` and a typed time; the worker's app plugin keeps them. Alt+. on a By state row opens the same menu for its chat (`ChatView::open_menu_for`); the entries that need the open chat are dimmed there, so no digit moves.
- A peek reads the open question or approval and answers only a single pick or an allow or deny; an approval is allowed together with others only after a list the owner confirms. Never persist what a peek reads.

### Hints and keys

- Every shown hint works. Command keys (all bound characters) are excluded from hint prefixes; later hint letters never trigger commands. Hints select, Enter opens; `confirm_jumps = false` opens at once.
- Relative hints default on: selection 0, following rows 1, 2, 3, wrapping through rows above. Freeze the mapping while a hint is typed.
- Route keys through `apps/tui/src/keys.rs`; help and footer come from configuration. Text input stays separate from commands.
- Nerd Font glyphs and Kitty graphics are optional: keep per-icon fallbacks; release graphics on close.

### History

- Top of the right column by default; in compact mode the lower half of the list's area. `g` moves focus; initial `focus` and `--focus` set it (popup launchers pass the override). History disabled: start on the tree.
- Show each live agent's latest tracked event, matching the HUD's states, titles, and recency, then exited conversations; muted below a Muted line, and last in the jump dialog. Order live running-first, exited newest-first, then keep that order while open (refresh in place, append new); reopening re-ranks. The HUD stays live-only and reorders.
- Dedupe across linked sessions before limits and filters. Identify agents by server, provider, PID, process start time, and boot. Keep selection on an agent whose event is replaced; reject closed targets.
- Archives are exited: never preview or navigate their surviving shell. Keep them across server/boot lifetimes on the same socket; never reuse old live tmux IDs. Place gray archives at recorded project/window indices when empty or shell-only; a new non-shell process takes precedence, the archive stays in history.
- A project's rows follow its sort ([chooser-start.md](chooser-start.md)). Pins and the steady order: `apps/tui/src/ui/order.rs` (`*` pins via `set_pin`).
- Enter on an archive restores the exact recorded conversation into a fresh managed terminal on the same socket, keeping its logical project and launch profile; never reuse a pane or old tmux ID. Keep original tabs, dead/idle shells, layouts, and jobs. Needs usable provider/session/cwd metadata: never guess a session, project, or window; recover a missing cwd only from exact validated session metadata. A restored conversation replaces its archive. Hints restore through the same path, honoring `confirm_jumps` and the confirm key.
- Project headers open normally even when all conversations are archived: existing session and active tab, else a plain shell in the recorded directory; never resume or require resume IDs.
- `x` confirms deleting exited history (keeps conversation files and processes) and asks to clean up its chats; another worker's agent goes through `delete_agent`. Enter and `x` work on archives in either view, history panel hidden or not.
- Closing live targets or tagged selections lists every affected conversation and topic before confirming. Offline cleanup stays pending in the worker's lifecycle journal; uncertain dispatch is never replayed. Deletion persists across refresh and reopen. Keep live idle/waiting agents.

### Preview

- Read-only until entered with the configured key. Then keys and bracketed paste go only to the pinned pane/process; Ctrl+C belongs to it. The entry key toggles back; it and the extra return key stay local. Keep list selection, reject closed/restarted targets, clean up temp paste buffers.
- Resize only an owned Agents window not sized by hand, zoomed on the agent; one a client shows is restored before any open. Compact interaction uses the full content area.
- Frame rate is configurable and independent of agent scanning; never add input polling or capture time to the frame interval. Pause capture when hidden or in help. Keep prompt/footer rows under the cursor visible when following near the bottom.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

Flows are tested in process against `server::fake::Worker` (the real wire); flows ending in a worker call go in `ui/flow_tests.rs`.

tmux tests need `cargo build --profile itest --locked` first and run an owned worker (`tests/owned_worker.py`); never type into user panes. `tests/tmux_preview.py` and `tests/tmux_input.py` take `--socket` to use an owned session on the live server (input after installing its extended-key settings). `tests/tmux_live.py` (`--kitty` for graphics) checks the installed binary: its popup binding ignores `--binary`.
