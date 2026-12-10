# Agent restart

These rules are the owner's, as `docs/dev/agents.md`'s are.

Restart (`restart_agent`, `src/control/methods/restart.rs`; issue 55, owner 2026-12-01)
is the owner's and the worker's: the exact process stops and its conversation resumes
through the same restore a resume uses, declared ones paused while they stop and resumed
as the owner's. Refused mid-turn or with a question or approval open unless forced.
Prompts the bridge held are withdrawn first and sent again exactly once, never on
failure; their text and the newest read prompt's stay in memory only. The worker
restarts on its own (`agents::restarts`) only an agent whose turn ended on a
refused login renewed since it started, once per 30 minutes, sending again only the
prompt it read within ten minutes before; and, with `[harnesses]
restart_stale_when_idle`, one idle ten minutes on an older build, once per build; and
one whose native bridge (no Mod) reports `replaced`, its integration rewritten by a deploy
with nothing typed, once idle a minute with no question open, once per process (owner,
2026-12-08, #327); its bridge is asked only then. Each
is noted in its chat and told to its managers. `agents::builds` judges builds
from executables alone.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

Restart changes also run `python3 tests/claude_restart.py` (real Claude on synthetic
loopback model traffic, owned worker), and for `replaced`, `python3 tests/omp_reload.py`.
