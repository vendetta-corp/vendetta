# Install

## Requirements

Vendetta runs on Linux, and on macOS 13 or newer. It builds with a stable Rust
toolchain. The rest depends on the plugins you pick:

| For | You need |
| --- | --- |
| Building on Linux | A C toolchain, pkg-config, and clang |
| Dictation, on Linux | The ALSA and PipeWire development files |
| tmux panes, previews, and managed agents | tmux 3.3+; 3.5+ for `extended-keys-format`. Tested with 3.5a and 3.8. On macOS, tmux from Homebrew |
| The web client | [Bun](https://bun.sh), Rust's `wasm32-unknown-unknown` target, and `wasm-bindgen-cli` at the version `crates/kit/Cargo.toml` pins, at install time; binaryen's `wasm-opt` makes it smaller |
| The Hyprland HUD and dictation frontend | GTK 4.20+ and gtk4-layer-shell |
| Icons | A Nerd Font, optional; every glyph has a text fallback |

## Install

Clone the repository and run its install script:

```sh
git clone https://github.com/vendetta-corp/vendetta
cd vendetta
bash install.sh
```

### Choose plugins

At a terminal, `install.sh` lists the plugins it can build, with these on:

- **app**: the iPhone and web apps
- **telegram**
- **tui**: the chooser
- **overview**: the apps' Overview
- **speech**: voice notes and reading replies aloud
- **dictation**, with its hotkey
- **tmux**, when tmux is installed, and **kitty**, when you run the installer in Kitty

Press Enter to build those, or type names or numbers to switch some first. The rest
(Discord, the HUD, voice calls, sandboxes and people, Tailscale, GitHub, forges, Proton
Pass, ntfy, webhooks, Personal Hub) stay off until you pick them. A group that needs
another adds it and says so. The core always comes: the worker, every agent harness,
desktop alerts, scopes, changes, the marketplace, and resources.

```sh
bash install.sh --yes                       # the defaults, without asking
bash install.sh --plugins app,discord,tmux  # exactly these
bash install.sh --all                       # every plugin
```

A rerun starts from your last choice, kept in `~/.config/vendetta/install.toml`, and
removes the binaries of groups you drop; their settings stay in your config. Add or
remove one later with `vendetta plugin install NAME` and `vendetta plugin remove NAME`
([Plugins](plugins.md#plugins-that-ship-with-vendetta)), which build from the same
checkout while it is at the commit Vendetta was built from.

### What it does

`install.sh` builds the core and the plugins you chose, then:

- puts their binaries into `~/.local/bin`, with `vt` as a short name for `vendetta`;
  `vendetta-hud` only on macOS and on Linux with GTK layer shell, and
  `vendetta-dictation-hyprland` only on the latter;
- creates `~/.config/vendetta/config.toml`, `master-prompt.md`, and `manager-prompt.md`
  when they are absent;
- installs each provider's integration, keeping your settings and backing up any provider
  file it replaces; a provider that is missing or too old is skipped with a note;
- builds the web client with the app plugin, when Bun and `wasm-bindgen` are installed
  (otherwise it says what to install at the end), and installs the official
  [apps](marketplace.md);
- installs the `vendetta`, `vendetta-pages`, and `vendetta-alerts` agent skills into
  `~/.agents/skills`, linked from `~/.claude/skills` and `~/.codex/skills` when those exist;
- runs the scheduler at login: a systemd user service on Linux, a launchd agent on macOS,
  where launchd runs the worker too;
- on Linux, makes `vendetta open` the handler for `vendetta://` links unless another is set;
- places the worker's and the coordinator's units, off until you turn them on
  ([Run at login](https://docs.vendetta.sh/running/run-at-login/)).

The skills tell an agent what reaches you away from the terminal: images, questions,
voice and quoted messages, pages, alerts, timers, and follow-ups it schedules. Claude's
Mod and the omp extension point each root session at the `vendetta` skill.

Put `~/.local/bin` on your `PATH`. On Linux, the installer offers to run the worker as
its systemd user unit, now and at each login; the chooser, the apps, and every plugin
get their agents from it. Otherwise, start it yourself:

```sh
vendetta notify start
```

Next, set up your [terminal](terminals.md), or run `vendetta tui` in any terminal.

## Provider integrations

An integration reports each agent's lifecycle: working, question, approval, done.
Without one, an agent is still found, titled, and navigable, but its state shows as
unknown and it takes no remote input. Codex falls back to its rollout files.

| Provider | Install | Then |
| --- | --- | --- |
| Codex | `vendetta install codex` | Trust the hooks under `/hooks` in Codex. |
| omp | `vendetta install omp` | Restart omp and resume; `/reload` does not reload extensions. |
| Claude Code 2.1.326+ | `vendetta install claude` | Restart Claude and resume; an idle session also reloads it by itself. |
| OpenCode | `vendetta install opencode` | Restart OpenCode. |
| Gemini CLI | `vendetta install gemini` | Restart Gemini and review `/hooks`. Settings must be strict JSON. |

- **Claude Code** gets a Mod in `$CLAUDE_CONFIG_DIR/skills/vendetta` (default
  `~/.claude/skills/vendetta`). It keeps Claude's own UI; what it adds is in
  [Claude Code](agents.md#claude-code). Installing it changes no login, permission,
  trust setting, or other plugin.
- **omp** questions need omp 18.1.14+, and permission dialogs a release with
  `tool_approval_requested`. Its async jobs keep a finished turn running until they end,
  servers included.
- **OpenCode** questions need its v2 SDK APIs. With `opencode attach` the plugin runs in
  the server, so that pane is process-only.
- **Gemini** has no cancel or error hook: an interrupted Gemini keeps its last state
  until its next event.

`vendetta uninstall NAME` takes one out again: its hooks, extension, or Mod. The
provider's other hooks and settings stay.

## Upgrading

Rerun `install.sh`. It restarts the scheduler, and on macOS the worker. Then:

- on Linux, restart the worker;
- restart omp and OpenCode agents to load their new integrations; Claude Code reloads
  its Mod by itself, an idle session at once and a working one when its turn ends;
- approve Codex's rewritten hooks under `/hooks`.

Gemini's hooks use the new binary on their next event. To update other hosts from this
one, see [Upgrade](https://docs.vendetta.sh/running/upgrade/).

## Uninstalling

Remove one plugin group with `vendetta plugin remove NAME` (or `vendetta plugin uninstall
NAME`): its binaries and data go, its settings stay. Remove Vendetta from its checkout:

```sh
bash install.sh --uninstall            # asks first; --yes doesn't
bash install.sh --uninstall --purge    # also deletes your config, chats, and state
```

It stops the worker and scheduler, removes their services, the `vendetta://` handler, the
skills, every binary, the web client, and each provider's integration, leaving the
provider's other hooks and settings. Without `--purge`, `~/.config/vendetta`,
`~/.local/share/vendetta`, and `~/.local/state/vendetta` stay, so a later install picks up
your config and chats. Agents that are running keep running until you stop them.

## macOS

`install.sh` works the same on macOS. launchd runs the worker and the scheduler from
login, as `dev.vendetta.notify` and `dev.vendetta.schedule` in `~/Library/LaunchAgents`,
with the `PATH` you install from. Sockets live in `~/.local/state`, as macOS has no
`XDG_RUNTIME_DIR`. Desktop alerts go to Notification Center. Kitty's HUD and the Hyprland
pieces are Linux-only. The Vendetta menu-bar app (`plugins/dictation-macos`) adds hotkey
dictation and draws the [HUD](hud.md#desktop-hud).
