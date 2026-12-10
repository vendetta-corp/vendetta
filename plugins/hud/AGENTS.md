# HUD

Rules for `plugins/hud` and `crates/hyprland-ui`.

## Files

- `crates/hyprland-ui`: what the Hyprland frontends share: Noctalia's theme and `panel`, cards on their own layer-shell surfaces that follow the focused monitor, one column in order in the top-right corner, dragged as one by any header; each card minimizes to its header.
- `plugins/hud`: the `vendetta-hud` plugin: a column of sections over every window, one `[plugins.hud]` for every desktop, whose `platform` picks the renderer (`auto` finds it). The desktop-neutral core: `section.rs`, the model every section builds; `sources.rs` with the built-ins `agents.rs`, `todo.rs` (with `tasks.rs`), and `notifications.rs`, the worker's alerts, and `command.rs`, a program that prints its own sections as JSON lines (`docs/hud-sections.md`); `dictation.rs`, the running dictation shown above them; `open.rs`, what a click runs. Cards' minimized state and the column's place are `vendetta-ui-common`'s `cards`. `hyprland/` draws on Hyprland (`card.rs`, `dictation.rs`). An agent click on any desktop opens it through the worker's `focus_agent` (`open.rs`), which picks the terminal and brings its window forward. `renderer.rs` serves the cards on a private socket to a program that draws them, the macOS app (`plugins/dictation-macos/Sources/VendettaDictation/HUD.swift`, protocol and layout in its Core's `HUDProtocol.swift`), which sends back clicks, minimizing, and the column's place, and never runs a click itself; the shortcuts plugin's connection to the app brings windows forward.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- The HUD never takes the keyboard and takes the pointer only over its
  cards. One `[plugins.hud]` serves every desktop; keep its settings and their
  meaning the same on each, and `platform` an override, never required. On
  Hyprland, started without a live Wayland display, as by a worker that started
  before the desktop, it connects to the live Hyprland desktop's. It is a view: an agent click opens it through the worker's
  `focus_agent` and never sends it input; it asks no terminal or desktop itself; the to-do section never edits
  tasks and shows nothing from an incomplete hub snapshot. Command sections are
  drawn as literal text, never markup; a row's click runs its argv without a
  shell, and section programs end with the HUD. The cards are one column in
  the configured order, the dictation's slot among them, each shown card
  below the one before. Each card's minimized
  state is a file under the runtime directory, so a key can flip it; with
  `collapse = "hover"` a card shows its rows while hovered, and kept open is
  that file. The
  column, dragged by any header, keeps its place, kept on screen, in a file
  under the state directory. Test it without changing the user's focus or moving the
  pointer.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

Hyprland HUD changes also run `python3 tests/hyprland_panels.py` in a Hyprland
session: an owned worker supervises the HUD with fixture agents, a scripted hub,
and a scripted plugin reporting a dictation, and the test reads each card's layer
without changing focus, checking a
dragged place through the file a drop saves. `--snapshots DIR` keeps a picture
of each card, which `VENDETTA_PANEL_SNAPSHOTS` saves.
