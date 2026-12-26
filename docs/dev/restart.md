# Agent restart

These rules are the owner's, as `agents.md`'s are (`restart_agent`, `src/control/methods/restart.rs`, `agents::restarts`).

- Restart is the owner's and the worker's: the exact process stops and its conversation resumes through the same restore a resume uses; declared ones are paused while they stop and resumed as the owner's.
- Refused mid-turn or with a question or approval open unless forced; one of unknown state also unless its transcript's newest turn is over and its empty prompt shows.
- Prompts the bridge held are withdrawn first and sent again exactly once, never on failure; their text and the newest read prompt's stay in memory only.
- The worker restarts on its own only:
  - an agent whose turn ended on a refused login renewed since it started, once per 30 minutes, resending only a prompt it read within the ten minutes before;
  - with `[harnesses] restart_stale_when_idle`, one idle ten minutes on an older build, once per build (`agents::builds`);
  - one whose native bridge (no Mod) reports `replaced`, once idle a minute with no question open, once per process; its bridge is asked only then;
  - one with a Mod, unknown for two minutes and at rest as above, once until its state is known.
- Each restart is noted in its chat and told to its managers.
