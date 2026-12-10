# Hostless Core Plan

**Goal:** Vendetta works in a plain terminal with no multiplexer. tmux becomes one optional host that adds placement, navigation, screen capture, raw input, and launch locations. Other hosts can follow without touching the core.

**Architecture:** The core owns agents: discovered from `/proc`, identified by boot, PID, and process start time, grouped into logical projects, observed through hooks and transcripts, and controlled through native provider channels and signals. A host only answers where an agent is shown and what it can do there. Every agent has an optional placement; features that need one degrade when it is missing.

## Core and host

| Core (always) | Host (optional) |
|---|---|
| Agent registry from `/proc`, own uid, with a controlling terminal | Placement: pane holding an agent's process |
| Logical projects: git root, else cwd | Session/window/pane tree, linked windows |
| Status, hooks, transcripts, history, lifecycle | Focus, popup |
| Native prompts, questions, images; stop by signal | Raw keys and paste for providers without native input |
| Transcript preview | Screen-capture preview |
| Messaging, MCP, scheduler, chooser | Launch location, tab labels |

Without a host, `launch` runs a configured terminal command (for example `kitty --detach --directory {cwd} -- {command}`) in the project directory.

## Status

Phases 1, 2, 4, 5, and 6 shipped on 2026-10-22, and the live state was rewritten
to the new keys (backup in `~/.local/state/vendetta.backup-2026-10-22`). Phase 3's
runtime goal shipped too: the worker, scheduler, MCP, and chooser start without a
tmux server. Phase 3 shipped as `crates/agents/src/terminals/`: `Control` and schedule dispatch reach
tmux only through the `Host` trait. The chooser's session/window/pane tree is still a
tmux frontend.

## Phases

Each phase passes `cargo fmt --check`, workspace tests, and strict clippy, plus the tmux smokes for the areas it touches, and is committed before the next starts. Identity keys and state locations stay unchanged until phase 6.

1. **Registry.** `codex::Monitor` discovers agents without panes, then places them. Unplaced agents are returned, not dropped. Titles come from the placement when present, else conversation metadata, else the cwd name. No behavior change under tmux.
2. **Core snapshot.** `Control` works on agents with an optional placement. Native control (Claude Mod, OMP/OpenCode bridge), foreground, ancestry, and stop guards use the agent process, not the pane. Raw terminal input, idle reclamation, and pane ambiguity checks require a placement. `list_agents` keeps its fields; placement fields are empty for unplaced agents.
3. **Host boundary.** A `Host` trait with a capability set; the tmux code (`tmux.rs` discovery and navigation, `managed.rs`, preview capture, `input.rs`, popup) moves behind it. The worker, scheduler, and MCP start without a tmux server.
4. **Hostless chooser.** The tree groups agents by logical project; placed agents keep their session/window/pane rows. Transcript preview for unplaced agents; actions a host lacks are hidden. Runs outside tmux.
5. **Hostless launch.** `[launch] terminal` command template used by the TUI, schedules, messaging, and Master when no host is attached.
6. **Identity.** One worker per user. Host-neutral server identity and state directories; schedules and history keyed without a tmux socket. Back up `~/.local/state/vendetta` first, then reset history and schedule state. Systemd units drop the socket argument. README, AGENTS.md, `docs/protocol.md`, and the example config describe the result.

## Phase 1 detail

1. `Monitor::discover() -> Vec<Discovered>`: every process of this uid that the existing detection accepts (provider name, runtime, or exact hook record), with its pid ancestry, cwd, controlling terminal, and conversation title (Codex index, OMP/Codex header).
2. `place(discovered, panes) -> Vec<Discovered>`: attach each to the nearest pane in its ancestry with the current title rules; return the rest, dropping those without a controlling terminal.
3. `Monitor::refresh(&mut panes)` becomes `place(self.discover(), panes)` and returns the unplaced agents. Callers ignore them until phase 2.
4. Test: an owned process outside any pane is discovered and returned unplaced; one inside a pane is placed with the pane title.
