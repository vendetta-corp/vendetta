# Muxscope

A Rust tmux chooser with live Codex and [omp](https://omp.sh) status. Select sessions, windows (tabs), and individual panes, then press Enter to switch. The default view shows agents, with sessions expanded to tabs. Pane rows are available with Right or `+`.

Tabs show custom terminal titles published through shell escape codes. When Codex publishes only a project name or spinner, its generated conversation name is more useful and is shown instead. Titles stay live and are searchable. omp uses its terminal title with its duplicate pi prefix and spinner removed.

Session rows show one colored status icon per agent, in tab/pane order, with no provider badges or counts: `? ? ?` means three agents waiting. Within a pane, agents follow process-ID order. Tabs and panes show provider badges beside their titles.

| Nerd Font icon | Fallback | Color | Meaning |
| --- | --- | --- | --- |
| `nf-fa-play` | ▶ | Green | Agent is working |
| `nf-fa-question` | ? | Yellow | Answer a question or send the next prompt |
| `nf-md-shield_alert_outline` | ! | Red | Tool permission requested |
| `nf-fa-pause` | ○ | Blue | Ready for the first prompt or interrupted |
| `nf-fa-circle_question` | ◇ | Gray | Process found; lifecycle state unavailable |

Providers use purple `nf-cod-openai` and teal `nf-fae-pi`, without text beside the icons. If a glyph is unavailable, its label falls back to `Codex` or `pi`. Colored status icons stay beside the title, even when a long title is clipped. Tree controls, selection, tags, active tabs, and preview indicators also use Nerd Font glyphs with individual Unicode fallbacks. `?` opens the current icon legend.

## Install

Requires Linux, tmux 3.2+, and Rust. No daemon or API key is needed.

```sh
bash install.sh
```

This builds `~/.local/bin/muxscope`, creates the TOML config if absent, merges Codex hooks, and installs the omp extension. Existing integrations are preserved; replaced hook/extension files are backed up.

Add the line in [integrations/tmux.conf](integrations/tmux.conf) to your tmux configuration and source it. **Alt+S** opens the chooser. `muxscope` also works directly, attaching your terminal if launched outside tmux. Use `--socket /path/to/socket` for another server.

Open **`/hooks` in Codex** to review and trust the new Muxscope hooks. Codex skips new hook definitions until they are trusted. Existing running Codex sessions appear immediately through process and transcript discovery.

Restart omp or use **`/reload`** to load its extension. Newer omp versions emit native approval-request events; the installed 15.10.4 release provides running, completed, and `ask` question events, but lacks those native approval events. The extension observes them on releases that emit them. On 15.10.4, `--no-extensions` also prevents this observer from loading.

## Configuration

`~/.config/muxscope/config.toml` (respects `XDG_CONFIG_HOME`), read when the chooser opens:

```toml
view = "agents"   # all, agents, codex, omp
expand = "tabs"   # sessions, tabs, panes
icons = "auto"    # auto, nerd, text
large_openai_icon = true
large_pi_icon = true
refresh_ms = 1000
sort = "activity" # activity, name, status

[preview]
enabled = true
min_width = 120   # terminal columns
width_percent = 40
```

`icons = "auto"` checks installed Nerd Fonts for each glyph using fontconfig. If fontconfig or a glyph is missing, that icon uses its fallback. For a remote terminal or different font setup, set `icons = "nerd"` to force glyphs or `icons = "text"` to force fallbacks. Detection runs once when the chooser opens.

`large_openai_icon = true` and `large_pi_icon = true` let Muxscope draw each provider badge as a graphic occupying two columns and one row. It rasterizes the installed font glyphs itself; no terminal font configuration is needed. This currently works with Kitty and tmux passthrough enabled. Other terminals, unavailable graphics, or missing fonts keep the ordinary icon or text fallback. Set either option to `false` to use that provider’s ordinary glyph everywhere.

The preview uses a terminal emulator to mirror the live pane with its ANSI colors, attributes, Unicode, and cursor. It keeps the source terminal’s dimensions; smaller previews show a scrollable viewport without reflowing the application. It follows the cursor vertically, refreshes four times a second, and never resizes the source pane. Enter jumps into the actual terminal to interact.

The preview appears on the **right**, automatically hides below `min_width`, and returns when the terminal grows. `v` toggles it for the current opening. Expansion keys also affect only the current opening; edit TOML to change defaults. Use `--config path.toml` to choose another config.

## Keys

Press **`?`** for the shortcut popup; arrows or Page Up/Down scroll it on smaller terminals.

| Key | Action |
| --- | --- |
| ↑/↓ or j/k | Move |
| ←/→ or h/l | Fold/unfold; move to parent/child |
| Enter | Switch to selected session, tab, or pane |
| 0–9 | Jump to numbered visible row |
| aa, ab, … | Type the displayed row hint directly, such as `a h` |
| f, then row hint | Enter explicit jump mode |
| / | Search session/tab names, pane IDs, paths, commands, providers, status |
| Esc | Leave search; clear search and filters |
| c | Cycle all → agents → Codex → omp |
| ! | Filter to agents needing you |
| Tab | Next visible waiting agent tab or pane |
| + / - | Expand/collapse all |
| Space | Toggle selected branch |
| v | Toggle right preview |
| Alt + arrows | Scroll terminal preview vertically / horizontally |
| V | Resume following the preview cursor |
| O / r | Cycle sort / reverse sort |
| t / T / Ctrl+t | Tag selected / visible rows / clear tags |
| x / X | Close selected / tagged, after typing `yes` |
| R | Rename session, tab, or pane title |
| b | Open native tmux chooser for its remaining operations |
| Page Up/Down, Home/End | Page, first/last row |
| q / Ctrl+c | Close |

Mouse wheel scrolls the tree or terminal preview under the pointer; click selects a row. Enter switches to it. Search matches words case-insensitively and keeps matching panes with their ancestor sessions/windows. Jump hints are fixed while hint entry is open. Their first letters skip command keys; once a hint starts, its remaining letters select the target without triggering commands. Esc cancels hint entry. Rename and close targets use tmux IDs, including the originating session for linked windows.

## Agent state

Linux process ancestry maps agents to tmux panes. A status record is used only while the process is alive and its Linux start time matches, preventing stale PID reuse. Codex hooks receive lifecycle events and write small atomic records in `~/.local/state/muxscope`; they emit no decisions and never block a tool. omp uses its extension API and writes the same records without spawning a command for each event.

Codex's active rollout files provide a fallback for existing sessions. This transcript format is not a stable API; `source` in `muxscope snapshot` distinguishes hooks, extensions, transcripts, and process-only detection. Running agents never become idle merely because they have been quiet. Transcript discovery and hooks do not store conversation text in Muxscope's state; preview reads the selected tmux pane locally.

```sh
muxscope snapshot              # JSON view of the current server
cargo test
cargo clippy --all-targets -- -D warnings
bun test tests/omp.test.ts     # extension lifecycle checks
python3 tests/tmux_smoke.py    # isolated tmux server; requires a release build
python3 tests/tmux_live.py     # installed defaults; temporary client on the current server
python3 tests/tmux_live.py --kitty # graphics passthrough, popup placement, and cleanup
```

Integration contracts: [Codex hooks](https://learn.chatgpt.com/docs/hooks), [omp extensions](https://github.com/can1357/oh-my-pi/blob/main/docs/extensions.md), [tmux commands](https://man.openbsd.org/tmux).
