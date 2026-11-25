# Orchestration ideas

Backlog for showing what agents are doing. None of these changes how an agent works,
tests, or orders its work; that stays the operator's.

## Background work counts as Working

An agent whose turn ended while a sub-agent, background shell, or background task
still runs shows as Working, never Ready or idle. Check what the Claude Mod, omp, and
Codex report for background work after a turn ends, and keep the agent in Working
until it finishes.

## Sub-agents under the chat

A strip under an agent's chat lists its running sub-agents: task, model, and running
time. Opening one shows what it is doing. The Claude Mod already sees sub-agent turns.

## Fold finished work

While an agent runs, its reasoning and tool calls show. When the turn ends they fold
into one row ("Worked for 2h 10m") that opens on tap, and the final reply stays in
view. The reply is the agent's own text, never a summary.
