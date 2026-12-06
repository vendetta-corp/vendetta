---
title: Claude Code
summary: Claude Code's agents: state, questions, approvals, and launches
category: Agents
platforms: linux, macos
requires: Claude Code 2.1.326 or newer
media: approval, question-buttons
docs: start/install#provider-integrations
turn-on: On when installed and `claude` is on `PATH` (looked for at start and at each config reload); with a `[plugins.harness-claude]` table, whatever `PATH` holds; `[plugins.harness-claude] enabled = false` turns it off
---

Claude Code's agents: their transcripts, usage and limits, launches, and the Mod `vendetta install claude` puts in Claude's folder, whose helper is this plugin's binary; in sandboxes, it reloads sessions for what the admin shares (`claude-shared`).
