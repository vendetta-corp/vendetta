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

`.github/workflows/nightly.yml` runs every check at 01:00 UTC on main; after each merge, those its files
need and the gate left (`run.py --tier nightly --after-gate`). For a branch:
`gh workflow run nightly.yml --ref BRANCH -f since=main` (or `paths`; `only` names jobs).

## No logins

Harnesses run on loopback models and synthetic logins. A check that needs a real login has `paths = []`:
by hand only.
