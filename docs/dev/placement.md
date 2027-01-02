# Placement rules

Which harness, with which logins, may start on which place, and which computers run a plugin (`[[placement]]`; contract: `plans/placement-rules.md`). Read with `agents.md` and `coordinator.md`.

## Where it's enforced

Every new start path must check: `create_agent`, `resume_agent`, the sandbox route (`Above::check_start`, before a stopped sandbox starts and before `check_only` returns), a restart that changes the login (`login_change`), schedule edits naming a place (`Agents::check_place`), project-file placement (`reconcile::allowed_places`), and `coordinator::master`. A chat's move is checked by the coordinator (`homes::begin`), a launch that would clone or make a container first by `rules::none_starts`.

## Behavior to preserve

- A `plugins` rule only chooses computers: the manifest's `runs` alone says whether a plugin runs on one (`once`, with a grant) or on every match. `"*"` is the run-once ones. Harness rules ignore `plugins` rules.
- Default allow; last match wins. Running agents are never stopped by a rule change.
- A joined worker uses the coordinator's rules, never its own (warned once).
- While `[coordinator] agents` is off, the coordinator adds one last rule of its own (`placement::no_agents_on`, in `coordinator/settings.rs` `Held`) that denies `*` on its own computer's worker: no `allow` opens it. Lists leave that place out (`joins::leave_out_closed`).
- A login named with its source is never swapped: denied is refused. One named by its provider alone (`--login claude`) moves to that provider's allowed source, never to another provider. A start naming no login moves to the first allowed.
- A schedule names no login, so it fails only where every start is denied.
- Another worker's place is judged with this worker's logins; the worker that starts the agent checks again with its own, so a start shown allowed can still be refused there.
- Clients read `placement` through the kit: the apps by a new agent's form (`new_agent::new_agent`), the chooser by `logins::row` and `placement::denied`, and a running agent's Login by `logins::running` everywhere.
