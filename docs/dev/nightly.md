# Deploy checks and nightly

## Deploy

Each Deploy round runs `tests/run.py --tier deploy --changed LAST --round --run` on the owner's host, where LAST is
the commit the round before installed (`~/.local/bin/.vendetta-commit`). It runs the gate's checks for the
round's diff, less those with `deploy = false`, and
every round, the deploy smoke: the checks at `tier = "deploy"` in `tests/map.toml`.

A deploy check slower than ten seconds goes to nightly.

Checks with `hosted = false` stay in Deploy, run when their files change, those with `deploy = "after"`
after the push (`--after`).

## Nightly

`after-merge.yml` runs the Mac jobs and the nightly checks the gate left (`run.py --tier nightly
--after-gate`) for all merges since its last green run, one run at a time; a red one names them. It also builds what a deploy
installs (`build.yml`). Red only for want of a runner, it is run again (`ask-again.yml`).
Two `programs` jobs build the tests' programs, half each, while the others set up; a job that gets none builds
them itself (`tests/fixtures/itest_build.py`). Ubuntu's packages come from the Actions cache, which main's runs
fill (`.github/actions/packages`).
`nightly.yml` runs every check at 01:00 UTC, those marked `whole = true` only then: `fleet_vm.py --source`
builds Vendetta in a VM, over an hour (after a merge the VM installs that commit's build). For a branch:
`gh workflow run nightly.yml --ref BRANCH -f since=main` (or `paths`; `only` names jobs).

## No logins

Harnesses run on loopback models and synthetic logins. A check that needs a real login has `paths = []`:
by hand only.
