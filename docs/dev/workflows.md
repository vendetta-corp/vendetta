# Workflows

Rules for `workflows`, `src/control/methods/workflows.rs`, and
`crates/protocol/src/rpc/workflows.rs`. The owner's guide: `docs/workflows.md`; the design
and its decisions: `docs/dev/plans/workflows.md`; the methods: docs/protocol.md, "Workflows".

## Files

- `base::install::fetch`: a source cloned to staging and its commit, shared with
  plugins; `config.rs`'s `*_in` edits take a `Section` (`[plugins.*]`, `[workflows.*]`).
- `workflows/default/`: the built-in `default` (`resolve::DEFAULT`, `resolve::builtin`), the
  manager's text, compiled in; always loaded, `[workflows.default]` its settings alone.
- `workflows`: `[workflows.NAME]` (`Configured`) and its checks.
  `manifest.rs`: `vendetta-workflow.toml`, its files, bounds, params, named roles, digest;
  format 2's `[agents]`/`[schedules]` as TOML tables, checked without a folder by
  `projects::file::check_declared`, and `declared()` (a review's one line each).
  `store.rs`: installs under `<data>/workflows/NAME/COMMIT12/` with `install.json`, local
  folders, updates with their diff, fork, remove. `resolve.rs`: the workflows read per config
  change (local folders again after 3 s), stacked for a project and roles, and the team
  settings with origins; the names each trusted project file applies, by project, which the
  reconciler sets each pass (`set_project_files`), so a read is a map lookup. `cli.rs`:
  `vendetta workflow`. `host.rs`: a sandbox's asks to its host (`host_calls`, payload
  `{workflows: instructions|team, args}`), each answer kept 30 s and asked again in the background,
  a first one waited for 5 s, none on failure; the host's side (`serve`, from
  `link.rs`'s `serve_host_call`) takes only the agent's key and named role, finds it in the sandbox's
  listing, and composes for its project as the host lists it (`route::listed_as`) and its
  roles by the sandbox's teams and the host's.
- `workflows::page`: Settings → Workflows (`docs/dev/plugin-ui-settings.md`), answered in
  `control/server.rs` as the Plugins page is, the owner's alone.
- `src/control/methods/workflows.rs`: the methods, `roles` of a listed agent, and
  `check_create` (`max_members`, `sub_managers`) for `create_agent`.
- Delivery: a harness declaring `system_instructions` reads `agent_instructions` itself
  (the Mod's `prompt.compose` section `vendetta:workflows` through the helper's `workflows`,
  omp's `before_agent_start`, OpenCode's `experimental.chat.system.transform`; root sessions
  only, 30 s cache, the last text kept on a failed read). One declaring `launch_instructions`
  (Codex) gets them as launch arguments at create and at each restore
  (`workflows::launch`, at most 8 KiB, never in the launch journal), noted by process
  or conversation key and digest. Others, and any whose text changed since, get
  `workflows::preamble` ahead of `send_first` and `brief`, once per process and digest.
- Named roles: `create_agent {role}` checks a workflow applying in the project declares it,
  takes its harness, model, and effort under the create's own, and saves it by key
  (`workflows::assigned`, `workflow-roles.json`, renamed and forgotten as mutes are).
  Composition adds the role's `base` (member unless named) and its text.
- `launch_options` `project_teams`: each project a workflow names or skips whose team
  settings differ from every project's (`resolve::scoped_projects`), for the creation sheets.
- Team settings reach `harnesses::team_choice` (a team's choice, then the workflows'), `create_agent`'s default harness for an agent's create, and the
  relay's reminders (`relay::remind_ms`, by the member's project).

## Behavior to preserve

- A project file's `workflows` (`projects::file`) name installed workflows and are
  approved as its agents are (`workflow:NAME` in its trust's `approved`, a later name
  `pending` with kind `workflow`); only the approved apply, the last applied while the file
  does not check. The owner's `enabled = false` and `skip_projects` hold over a file. A name
  not installed goes in the file's `note`. Stacking: every project's, the file's in its
  order, then the owner's for the project.
- With a coordinator, the worker that runs a file (`runs_declared`) sends its applied names
  (`projects_workflows`) when they change; every other worker takes them from the sync
  (`registry::shared_workflows`) for that project's name, its own files first.
- A format-2 workflow's agents and schedules apply only in a trusted file's project, added
  to its applied `Checked` after the owner's approvals (`reconcile::with_workflows`,
  `resolve::declares`, `file::check_workflow`) and checked there as the file's own, ids
  `NAME.ID`. Project trust approves them (`Trust::approves`, `file::from_workflow`); a file's
  own ids have no `.`. One that does not check in a project is skipped and noted. A changed
  workflow (`resolve::digests`) applies the files again. `role` is kept on the agent and its
  binding's spec and sent with its create (`reconcile::create_args`). `trigger_schedule` takes
  `workflow:NAME/ID[@PROJECT]` (`file::workflow_schedules`): each trusted project's synced
  schedule `NAME.ID`.
- Inside a sandbox, `agent_instructions`, the preamble, `team_settings`, and a create's
  named role (`resolve::named_role`, the `role` ask) are the host's (decision 10): never the
  sandbox's own config.

- Nothing from a repository applies before the owner saw that commit's text: install and
  update name the commit and are refused (`changed`) when the source moved. Local folders are
  the owner's and read live. Only the owner installs, updates, sets, or removes
  (`require_owner_decision`); anyone may list, review, and read what applies.
- Text stacks: every-project workflows, then project-scoped ones, by `order` then name, each
  under a heading naming it and its commit, its own text then the owner's `add`, params
  filled in; never merged. Several get a line to ask on conflicts.
- Composed text lives in memory only; state keeps names, commits, and digests.
- A harness's own subagents and teammates get no workflow text, as with the skill line.
- Fetches run in a method's connection thread or a page job, never a watched loop;
  `agent_instructions` and `team_settings` read only what the worker holds.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`cargo nextest run -p vendetta workflows team_choice relay plugins::install`,
`world::workflows` (a local repository: review, install, a live folder, stacking, settings,
the owner's text and params, scope, update, remove, the Workflows page) in process,
`python3 tests/workflows.py` (nightly: the same through the CLI, `--yes`, a hand edit's reload),
`world::workflow_delivery` (roles, the preamble, team limits, a project file's workflows) in process,
`python3 tests/workflow_delivery.py` (nightly: Codex's launch argument, omp's system channel),
`world::workflow_agents` (a format-2 workflow's agent and triggered schedule), and
the extensions' tests (`tests/omp.test.ts`, `tests/opencode.test.ts`, the Mod's
`bridge.test.mjs`).
