# Install

## Requirements

Vendetta runs on Linux (x86_64 and arm64) and on macOS 13 or newer (Apple silicon). The
rest depends on how you install and the plugins you pick:

| For | You need |
| --- | --- |
| Installing a release | curl and tar; on Linux, glibc 2.36 or newer (Debian 12, Ubuntu 23.04, or newer) |
| Dictation and speech, on Linux | ALSA and PipeWire: their libraries for a release, their development files from source |
| tmux panes, previews, and managed agents | tmux 3.3+; 3.5+ for `extended-keys-format`. Tested with 3.5a and 3.8. On macOS, tmux from Homebrew |
| Building from source | A stable Rust toolchain; on Linux, a C toolchain, pkg-config, and clang |
| The web client, from source | [Bun](https://bun.sh), Rust's `wasm32-unknown-unknown` target, and `wasm-bindgen-cli` at the version `crates/kit/Cargo.toml` pins, at install time; binaryen's `wasm-opt` makes it smaller. A release has it built |
| The Hyprland HUD and dictation frontend | GTK 4.20+ and gtk4-layer-shell 1.3+: their libraries for a release, which also needs glibc 2.42+ (Fedora 43, Ubuntu 26.04, Arch); their development files from source |
| Icons | A Nerd Font, optional; every glyph has a text fallback |

### Programs Vendetta runs

| Program | Needed by |
| --- | --- |
| git, curl, tar | The core: projects and worktrees, plugin and release downloads, updates |
| ffmpeg 6.0 or newer, with its `fd` protocol | The app, speech, Telegram, and Discord plugins: voice notes and recordings other than 16-bit mono WAV, and video replies |
| curl with HTTP/2 | iPhone push, from the app plugin |
| tmux | The tmux plugin |
| qrencode | A QR code when pairing; optional |

`install.sh` installs the missing ones for the plugins you pick through apt, pacman, dnf
(`ffmpeg-free`), or Homebrew, with `sudo` on Linux. Where it cannot, it stops and names
each one with the command that installs it. `vendetta plugin install` and
`vendetta coordinator setup` refuse in the same way. A worker or coordinator whose
plugins need a program that is missing logs a warning once at startup, as on a host
built with `cargo` alone.

## Install

Install the latest release:

```sh
curl -fsSL https://vendetta.sh/install.sh | bash
```

It downloads the release's kit, checks it against the release's `SHA256SUMS`, keeps it in
`~/.local/share/vendetta/kit`, and runs its `install.sh`, which asks which plugins to
download. Arguments after `bash -s --` go to `install.sh`
(`curl -fsSL https://vendetta.sh/install.sh | bash -s -- --plugins app,tmux --yes`), and
`VENDETTA_VERSION=v0.1.0` installs another release. Run it again to update.

### From source

Install [Rust](https://rustup.rs), and clone the repository:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
git clone https://github.com/vendetta-corp/vendetta
cd vendetta
```

For the web client, which comes with the **app** plugin, add its build tools; without them
the install skips it and says so. Install [Bun](https://bun.sh) (with Homebrew,
`brew install oven-sh/bun/bun`), then:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --locked \
  --version "$(sed -n 's/^wasm-bindgen = { version = "=\([^"]*\)".*/\1/p' crates/kit/Cargo.toml)"
```

Then run the install script, which builds what you pick:

```sh
bash install.sh
```

The Hyprland HUD and dictation frontend come only this way.

### Choose plugins

At a terminal, `install.sh` lists the plugins, with these on:

- **app**: the iPhone and web apps
- **telegram**
- **tui**: the chooser
- **overview**: the apps' Overview
- **speech**: voice notes and reading replies aloud
- **dictation**, with its hotkey
- **tmux**, when tmux is installed, and **kitty**, when you run the installer in Kitty

Press Enter to install those, or type names or numbers to switch some first. The rest
(Discord, the HUD, voice calls, sandboxes and people, Tailscale, GitHub, forges, Proton
Pass, ntfy, webhooks, Personal Hub) stay off until you pick them. A group that needs
another adds it and says so. The core always comes: the worker, every agent harness,
desktop alerts, scopes, changes, the marketplace, resources, and usage.

```sh
bash install.sh --yes                       # the defaults, without asking
bash install.sh --plugins app,discord,tmux  # exactly these
bash install.sh --all                       # every plugin
```

A rerun starts from your last choice, kept in `~/.config/vendetta/install.toml`, and
removes the binaries of groups you drop; their settings stay in your config. Add or
remove one later with `vendetta plugin install NAME` and `vendetta plugin remove NAME`
([Plugins](plugins.md#plugins-that-ship-with-vendetta)): on a release install it is
downloaded from the same release; from source, built from the same checkout while it is
at the commit Vendetta was built from.

### What it does

`install.sh` installs the [programs](#programs-vendetta-runs) the core and the plugins you
chose run, builds them, then:

- puts their binaries into `~/.local/bin`, with `vt` as a short name for `vendetta`;
  `vendetta-hud` only on macOS and on Linux with GTK layer shell, and
  `vendetta-dictation-hyprland` only on the latter;
- creates a short `~/.config/vendetta/config.toml` and `master-prompt.md`
  when they are absent; `vendetta config` and `vendetta plugin` change your settings
  ([Configuration](configuration.md));
- installs each provider's integration, keeping your settings and backing up any provider
  file it replaces; a provider that is missing or too old is skipped with a note;
- builds the web client with the app plugin, when Bun and `wasm-bindgen` are installed
  (otherwise it says what to install at the end), and installs the official
  [apps](marketplace.md);
- takes out the links earlier installs made in `~/.claude/skills` and `~/.codex/skills` for the
  `vendetta`, `vendetta-teams`, `vendetta-pages`, and `vendetta-alerts` skills (which the
  [library](skills-and-tools.md) delivers now), never anything under `~/.agents` or in a git checkout;
- runs the scheduler at login: a systemd user service on Linux, a launchd agent on macOS,
  where launchd runs the worker too;
- on Linux, makes `vendetta open` the handler for `vendetta://` links unless another is set;
- places the worker's and the coordinator's units, off until you turn them on
  ([Run at login](https://docs.vendetta.sh/running/run-at-login/)).

The skills tell an agent what reaches you away from the terminal: images, questions,
voice and quoted messages, pages, alerts, timers, and follow-ups it schedules. Claude's
Mod and the omp extension point each root session at the `vendetta` skill.

Put `~/.local/bin` on your `PATH`. The installer starts the worker, which the chooser,
the apps, and every plugin get their agents from. On Linux it offers to run it as its
systemd user unit at each login; declined, or without systemd, it runs until the computer
restarts, and `vendetta notify start` starts it again. On macOS a LaunchAgent runs it at
each login.

Next, set up your [terminal](terminals.md), or run `vendetta tui` in any terminal.

## Provider integrations

An integration reports each agent's lifecycle: working, question, approval, done.
Without one, an agent is still found, titled, and navigable, but its state shows as
unknown and it takes no remote input. Codex falls back to its rollout files.

| Provider | Install | Then |
| --- | --- | --- |
| Codex | `vendetta install codex` | Trust the hooks under `/hooks` in Codex. |
| omp | `vendetta install omp` | Restart omp and resume; `/reload` does not reload extensions. After an update the worker restarts idle omp sessions itself. |
| Claude Code 2.1.333+ | `vendetta install claude` | Restart Claude and resume; an idle session also reloads it by itself. |
| OpenCode | `vendetta install opencode` | Restart OpenCode 1. OpenCode 2 loads it by itself. |
| Antigravity CLI | `vendetta install agy` | Restart agy. |

When Vendetta changes a file of yours (`settings.json`, `config.toml`, `config.yml`, `mcp.json`, …), it
keeps what the file held as `NAME.vendetta.bak` beside it, replacing the last one. Files only
Vendetta writes, such as the Claude Mod and the extensions, get no backup.

- **Claude Code** gets a Mod in `$CLAUDE_CONFIG_DIR/skills/vendetta` (default
  `~/.claude/skills/vendetta`). It keeps Claude's own UI; what it adds is in
  [Claude Code](agents.md#claude-code). Installing it changes no login, permission,
  trust setting, or other plugin.
- **omp** questions need omp 18.1.14+, and permission dialogs a release with
  `tool_approval_requested`. Its async jobs keep a finished turn running until they end,
  servers included.
- **OpenCode 1** takes messages once its first prompt is typed in its terminal. Its questions
  need its v2 SDK APIs, and its `opencode attach` panes are process-only, as the plugin runs
  in the server.
- **OpenCode 2**'s terminals share a background server: each is an agent, and the server is none.
  - Stopping the last terminal that shows a session ends its turn and its background commands;
    the server stays. A turn left running with `/new` goes on, as when you close OpenCode
    yourself; you are told how it ends while the terminal that left it is open.
  - `opencode mini` and `opencode run` load no terminal plugins, so they are process-only and
    don't count as showing a session: stopping the last full terminal on it ends the turn
    they follow.
  - A first message from an app starts its session with OpenCode's default agent, whichever the
    terminal's prompt has chosen. It is refused while that prompt holds text you have not
    sent; what you start typing just as it arrives goes into the new session's prompt.
  - A background command keeps its agent working until it ends, and you are told the agent
    finished only then. One that listens on a TCP port for 5 s, or that OpenCode marks
    `persistent` (its `experimental.subagent_join`), does neither.
- **Antigravity CLI** gets a Vendetta plugin in `~/.gemini/config/plugins/vendetta/`: its
  `hooks.json`, and two links, `skills` and `mcp_config.json`, to the `skills/` and `.mcp.json`
  of the folder of skills and tools you share with this worker's own agents. Its transcripts are
  read from `~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript_full.jsonl`.
  Its questions and permission prompts are answered from the apps. agy runs only Google
  models, on its own login. Agents Vendetta launches have their folder added to agy's
  `trustedWorkspaces`, and its feedback survey turned off (`showFeedbackSurvey: false`) unless
  you set it. If agy shows it anyway, a message skips it once the turn has ended; mid-turn the
  message waits and says why.

`vendetta uninstall NAME` takes one out again: its hooks, extension, or Mod. The
provider's other hooks and settings stay.

## Upgrading

Rerun the install command, or from source `install.sh` after a `git pull`. It restarts the
scheduler, and on macOS the worker. Then:

- on Linux, restart the worker;
- restart OpenCode 1 agents to load their new integrations (OpenCode 2 loads them by itself); Claude Code reloads its Mod by
  itself, an idle session at once and a working one when its turn ends; the worker
  restarts each omp agent idle for a minute with nothing typed, resuming its
  conversation, and never one mid-turn or with a question or approval open;
- approve Codex's rewritten hooks under `/hooks`.

agy's hooks use the new binary on their next event. To update other hosts from this
one, see [Upgrade](https://docs.vendetta.sh/running/upgrade/).

## Uninstalling

Remove one plugin group with `vendetta plugin remove NAME` (or `vendetta plugin uninstall
NAME`): its binaries and data go, its settings stay. Remove Vendetta with the
`install.sh` you installed with, the release's kit or your checkout's:

```sh
bash ~/.local/share/vendetta/kit/install.sh --uninstall   # asks first; --yes doesn't
bash install.sh --uninstall --purge                       # from a checkout; also deletes your config, chats, and state
```

It stops the worker and scheduler, removes their services, the `vendetta://` handler, the
skills, every binary, the web client, and each provider's integration, leaving the
provider's other hooks and settings. Without `--purge`, `~/.config/vendetta`,
`~/.local/share/vendetta`, and `~/.local/state/vendetta` stay, so a later install picks up
your config and chats. Agents that are running keep running until you stop them.

## macOS

`install.sh` works the same on macOS. Building from source needs Apple's command line tools
(`xcode-select --install`). [Homebrew](https://brew.sh) installs the programs your plugins
need, such as ffmpeg; `install.sh` finds it in `/opt/homebrew` even when it is not on your
`PATH`. Without it, install those programs yourself first.

launchd runs the worker and the scheduler from login, as `dev.vendetta.notify` and
`dev.vendetta.schedule` in `~/Library/LaunchAgents`, with the `PATH` you install from.
They, and what they start, may each have 10240 files open.
Sockets live in `~/.local/state`, as macOS has no `XDG_RUNTIME_DIR`. Desktop alerts go
to Notification Center. Kitty's HUD and the Hyprland pieces are Linux-only. The Vendetta
menu-bar app (`plugins/dictation-macos`) adds hotkey dictation and draws the
[HUD](hud.md#desktop-hud).
