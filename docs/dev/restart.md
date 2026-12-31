# Agent restart

The owner's rules, as `agents.md`'s are (`src/control/methods/restart.rs`, `agents::restarts`).

- Restart is anyone's, agents included, and the worker's own: the exact process stops and its conversation resumes where it began, wherever the process went; a declared one is paused meanwhile.
- When anything is uncertain, don't restart. Refused mid-turn or with a question or approval open unless forced; of unknown state, unless its transcript shows its turn over, and the background work last named or started since (`turn_over`), and its prompt is empty.
- A login picked for a restart changes that provider's login only, judged as a create's before anything stops; refused in a sandbox, for a declared agent, and where `[master.start] command` starts the Master.
- The Master restarts for its owner alone, never by the worker or an agent.
- Prompts the bridge held are withdrawn first and sent again exactly once, never on failure; their text stays in memory only. Saved ones wait in the log again.
- The worker restarts on its own only:
  - an agent whose turn ended on a refused login renewed since it started, resending only a prompt read within ten minutes before;
  - one with a Mod, unknown two minutes;
  - with `[harnesses] restart_stale_when_idle`, one idle ten minutes on an older build, once per build;
  - one whose native bridge (no Mod) reports `replaced`, once idle a minute, once per process.
- The first two are once per 30 minutes, and only of agents Vendetta launched: the chat of one started by hand is told once what its owner can do.
- A session idle on another Mod than the installed one is told of in its chat, once while the worker runs, and never restarted for it; its managers hear nothing.
- A stop at the same moment wins over the worker's restart.
- Each is noted in its chat and told to its managers.
