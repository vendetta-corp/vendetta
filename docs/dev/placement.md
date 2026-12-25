# Placement rules

Which harness, with which logins, may start on which place (`[[placement]]`; contract: `plans/placement-rules.md`). Read with `agents.md` and `coordinator.md`.

## Where it's enforced

Every new start path must check: `create_agent`, `resume_agent`, the sandbox route (`Above::check_start`, before a stopped sandbox starts and before `check_only` returns), schedule edits naming a place (`Agents::check_place`), project-file placement (`reconcile::allowed_places`), and `coordinator::master`.

## Behavior to preserve

- Default allow; last match wins. Running agents are never stopped by a rule change.
- A joined worker uses the coordinator's rules, never its own (warned once).
- A login named explicitly is never swapped: denied is refused. A start naming no login moves to the first allowed.
- A schedule names no login, so it fails only where every start is denied.
- Another worker's place is judged with this worker's logins; the worker that starts the agent checks again with its own, so a start shown allowed can still be refused there.
- A create naming no harness in a stopped sandbox is judged by the harnesses it last ran with (`sandboxes/NAME/harnesses.json`, dropped when its container's image changes); one never run, by the default and every harness made for sandboxes, then again once it runs.
- The coordinator picks the Master's worker by what each worker last said its Master starts on: the link's `hello`, then `master_start` on each change (while the config can't be read, the last one, `coordinator/master-start.json`).
- Clients read `placement` through the kit: the apps by a new agent's form (`new_agent::new_agent`), the chooser by `logins::row` and `placement::denied`.
