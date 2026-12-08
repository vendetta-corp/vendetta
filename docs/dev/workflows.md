# Workflows

Draft (phase 1): rules for `src/workflows/` once built. The design, its survey, and the
open decisions: `docs/dev/plans/workflows.md`.

A workflow is a repository folder holding `vendetta-workflow.toml`: instructions for the
Master, managers, members, and plain agents, and team settings (default harness, model and
effort per provider, `remind_after`, `max_members`, `sub_managers`). Installed like a
plugin, it applies to every project or to chosen ones; several stack.

## Files (planned)

- `src/plugins/install/fetch.rs`: a source fetched to staging and its commit, shared by
  plugins and workflows.
- `src/workflows/manifest.rs`: the manifest and its bounds. `store.rs`: installed
  workflows (`<data>/workflows/NAME/COMMIT/`, `install.json`), local folders, the
  `[workflows.NAME]` tables. `resolve.rs`: what applies to an agent, by scope and role, and
  the effective settings with their origins. `page.rs`: Settings → Workflows. `cli.rs`:
  `vendetta workflow`.
- `workflows/ID/`: Vendetta's own workflows, `default` holding the manager instructions.

## Behavior to preserve

- Nothing from a repository applies before the owner saw that commit's text; an update
  waits for the owner while the approved commit applies. Local folders are the owner's
  and read live. Only the owner installs, updates, enables, scopes, edits, or removes.
- A project file's workflows apply only once the project is trusted, each at the commit or
  digest approved.
- Text stacks in order (base, global, project file, owner's project-scoped), each under a
  heading naming its workflow and commit, never merged. Settings take the last scope that
  sets a key, then the owner's tables, a team's owner-set choices, and the create's own.
- Composed instructions live in memory only: state keeps names, commits, and digests. A
  launch file is in the runtime folder, 0600, removed when its agent exits; the launch
  journal holds its digest, never its text.
- A harness's own subagents and teammates get no workflow text, as with the skill line.
- Fetches run in threads of their own, never in a watched loop; `agent_instructions`
  reads only what the worker holds.

## Validation (planned)

`cargo nextest run -p vendetta workflows`, `python3 tests/workflows.py` (owned worker, a
local repository: install, scope, stack, update, remove; fixture agents get their roles'
text), and the harness tests of each channel changed.
