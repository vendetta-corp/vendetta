# Deploying

`scripts/deploy/deploy.py` installs GitHub's build (`docs/deploy.md`); `host.sh` runs on each machine, in bash 3.2.
`iphone.py` uploads the iPhone app `ios-app.yml` built, once `after-merge` is green. Ask for that build before, as soon as the commit is on main: `gh workflow run ios-app.yml --ref main -f commit=SHA` (the full one).

## A checkout

`scripts/deploy/round.sh COMMIT TAG` (`docs/deploy.md`).

- **Steps:** snapshot scripts → tier → builds → stage rollback → gated switch → install + web → stale/request/hash checks → probes + sampler → push.
- **Load:** one cargo build at a time; `[deploy] build_jobs` (half the cores); nice 19, idle IO, `vendetta_tests.slice`.
- **Gate:** no active request within `quiet_wait_secs`, else at most `busy_max_active` within `busy_wait_secs` more; match processes by binary path; remote scripts mawk-safe.
- **Watchers:** what a round leaves running beside it (`watch_claude.py`, `request_probe.sh`) takes the round's PID and ends with it.
- **Fail:** stale worker, missing web, switch, unreplied probe, or 15 stale samples block push; `--rollback TAG`.
