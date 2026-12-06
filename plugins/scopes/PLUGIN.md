---
title: Agent scopes
summary: Each agent in a systemd scope with its own limits
category: Agents
platforms: linux
requires: A systemd user manager
media: scopes-focus
docs: running/plugins#agent-scopes
turn-on: `[plugins.scopes]`
---

Linux: each agent in its own systemd user scope with CPU, IO, task, and memory limits, stopped with whatever the agent left running once it exits.
