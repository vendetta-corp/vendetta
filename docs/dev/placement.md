# Placement rules

Which harness, with which logins, may start on which place (`[[placement]]`; the contract is
`plans/placement-rules.md`). Read with `agents.md` and `coordinator.md`.

## Files

- `vendetta_base::settings::placement`: the `[[placement]]` table and its checks, for
  `config.toml` and `coordinator.toml`; a joined worker's own rules ignored, warned once.
- `vendetta_base::placement`: the evaluation, pure: last match wins, each start a harness can
  make enumerated (its pick and the sources of its other logins), a start naming no login
  moved to the first allowed, refusals `harness_denied`/`login_denied`. The rules in force:
  `configure` at the worker's start and reload, `active`; a joined worker's are the
  coordinator's shared layer, never its own.
- `vendetta_projects::rules`: a place's facts by name (`host`, a sandbox, `WORKER`,
  `WORKER/SANDBOX`), a create's logins with rules applied (`resolve`), a resume's `check`,
  and `launch_options`' `placement`. Rules are the fleet's, so another worker's place is
  judged with this worker's logins; the worker that starts the agent checks again.
- Enforced in `create_agent` and `resume_agent`, the sandbox route (people's
  `Above::check_start`), schedule edits naming a place (`Agents::check_place`), project-file
  placement (`reconcile::allowed_places`), and `coordinator::master` (a record's
  `master_harness`, from its link's hello).
- The apps read `placement` and the Login row through the kit: `logins::row`,
  `placement::verdict`, `logins::models` (`fixtures/kit/logins.json`).

## Behavior to preserve

- Default allow; running agents are never stopped by a rule change.
- A login named explicitly is never swapped: denied is refused.

## Validation

Unit tests in `vendetta-base` (`placement`, `settings::placement`), `vendetta-kit`'s
fixtures, `coordinator::master`, and `world::placement` (a denied create, `launch_options`,
an exception after the deny).
