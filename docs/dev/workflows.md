# Workflows

Rules for `workflows`, `src/control/methods/workflows.rs`, and `crates/protocol/src/rpc/workflows.rs`. Guide: `docs/workflows.md`; design and decisions: `docs/dev/plans/workflows.md`; methods: docs/protocol.md, "Workflows".

## Where things live

- `workflows/default/` is the built-in `default`, compiled in and always loaded; `[workflows.default]` holds only its settings.
- Delivery by harness capability: `system_instructions` harnesses read `agent_instructions` themselves (root sessions only, 30 s cache, last text kept on a failed read); `launch_instructions` (Codex) gets them as launch arguments at create and each restore (at most 8 KiB, never in the launch journal); others, or any whose text changed, get `workflows::preamble` ahead of the first send, once per process and digest.
- A sandbox's asks go to its host (`host.rs`); the host takes only the agent's key and named role and finds it in the sandbox's listing.

## Behavior to preserve

- Nothing from a repository applies before the owner saw that commit's text: install and update name the commit and are refused (`changed`) if the source moved. Local folders are the owner's and read live.
- Only the owner installs, updates, sets, or removes (`require_owner_decision`); anyone may list, review, and read what applies.
- A project file's `workflows` are approved as its agents are (`workflow:NAME`); only approved ones apply, the last applied while the file does not check. The owner's `enabled = false` and `skip_projects` win over a file. An uninstalled name goes in the file's `note`.
- Stacking: every-project workflows, then the file's in its order, then the owner's for the project; by `order` then name; each under a heading naming it and its commit, its text then the owner's `add`, params filled. Never merged. Several get a line to ask on conflicts.
- With a coordinator, the worker that runs a file (`runs_declared`) sends its applied names; others take them from the sync, their own files first.
- A format-2 workflow's agents and schedules apply only in a trusted file's project, checked as the file's own, ids `NAME.ID` (a file's own ids have no `.`); project trust approves them. One that does not check is skipped and noted. A changed workflow re-applies the files.
- Inside a sandbox, `agent_instructions`, the preamble, `team_settings`, and a named role are the host's, never the sandbox's config.
- Composed text lives in memory only; state keeps names, commits, and digests.
- A harness's own subagents and teammates get no workflow text.
- Fetches run in a method's connection thread or a page job, never a watched loop; `agent_instructions` and `team_settings` read only what the worker holds.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it. Delivery changes also run the extensions' tests (`tests/omp.test.ts`, `tests/opencode*.test.ts`, the Mod's `bridge.test.mjs`).
