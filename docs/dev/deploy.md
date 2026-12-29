# Deploying

`scripts/deploy/deploy.py` installs `build.yml`'s build (`docs/deploy.md`) once `after-merge` is green;
start one by hand: `gh workflow run build.yml --ref main -f commit=SHA`. `host.sh` runs in bash 3.2.
`iphone.py` uploads `ios-app.yml`'s app once `after-merge` is green (`gh workflow run ios-app.yml --ref main -f commit=SHA`).

## A checkout

`scripts/deploy/round.sh COMMIT TAG` (`docs/deploy.md`).

- **Steps:** snapshot scripts → tier → builds → stage rollback → gated switch → install → stale/request/hash checks → probes + sampler → push.
- **Load:** one cargo build at a time; `[deploy] build_jobs` (half the cores); nice 19, idle IO, `vendetta_tests.slice`.
- **Gate:** no active request within `quiet_wait_secs`, else at most `busy_max_active` within `busy_wait_secs` more; match processes by binary path; remote scripts mawk-safe.
- **Watchers:** what a round leaves running beside it (`watch_claude.py`, `request_probe.sh`) takes the round's PID and ends with it.
- **Fail:** stale worker, switch, unreplied probe, or 15 stale samples block push; `--rollback TAG`.
