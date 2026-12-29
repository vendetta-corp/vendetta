# Deploy checks and nightly

## Deploy

Each Deploy round runs `tests/run.py --tier deploy --changed LAST --round --run` on the owner's host, where LAST is
the commit last installed (`~/.local/bin/.vendetta-commit`): `run.py`'s header says which checks that is.

A deploy check slower than ten seconds goes to nightly.

## Nightly

`after-merge.yml` runs the Mac jobs and what the gate left (`run.py --tier nightly --after-gate`)
since its last green run, one at a time; red names the merges. `nightly.yml` splits `rust` (up to 3),
`web` (4, `vitest --shard`, rerunning failed files), `vm` (1 per check), `containers` (3), `other` (4).
Builds run by hand (`gh workflow run build.yml --ref main -f commit=SHA`).
`nightly.yml` runs all at 01:00 UTC (`whole = true` only then: `fleet_vm.py --source`; after a merge
`fleet_vm.py` installs test programs). Branch: `gh workflow run nightly.yml --ref BRANCH -f since=main`.

## No logins

Harnesses run on loopback models and synthetic logins. A check that needs a real login has `paths = []`:
by hand only.
