# Workflows

A **workflow** is a folder in a git repository: a manifest, instructions per role (the
Master, managers, team members, plain agents), and team settings (what agents a manager
starts, on which harness, model, and effort, and how managers run their teams). The owner
installs one the way a plugin is installed, from the same index or any repository, pinned
to the commit they read. It applies everywhere or to chosen projects. Several stack. The
owner overrides any part of one in the config. Core, not a plugin, for now; the git and
config code is the plugin installer's.

Status: the owner accepted every recommendation (2026-12-08); phase 2 builds it in
merges: core, delivery per harness, the apps, migration. Built so far: see
`docs/dev/workflows.md`.

## What exists today

| What | Where | Reaches |
|---|---|---|
| The `vendetta` skill line | the Mod's `prompt.compose` section `vendetta:owner` (`plugins/harness-claude/integrations/hooks/register.js`); omp's `before_agent_start` (`plugins/harness-omp/integrations/omp.ts`) | Claude and omp root sessions, each turn's system prompt; never a teammate, task agent, or `--bare` session. OpenCode, Codex, and Antigravity get nothing |
| The Master's prompt | `~/.config/vendetta/master-prompt.md`, through its launcher's `--append-system-prompt-file` (Claude) or `--append-system-prompt` (omp), rebuilt at every start | the Master |
| The manager prompt | `crates/agents/src/agents/teams.rs` `instructions()`: `~/.config/vendetta/manager-prompt.md`, else the shipped `integrations/manager-prompt.md`; `brief()` adds the project, team, relay, reporting, and request, sent once as the first prompt | managers, once; compaction can drop it |
| Team defaults | `[harnesses.PROVIDER] team = {model, effort}`; a team's `choices` set at creation or later; `harnesses::team_choice`: the create's, else the manager's team's, else the config's | agents a manager creates |
| Sandbox instructions | `[sandboxes] instructions`, Claude's managed `CLAUDE.md` mounted read-only at `/etc/claude-code` | every Claude session in a sandbox, Vendetta's or not |
| Project files | `vendetta.toml` agents with briefs, schedules; trust per project, approved ids, content digests | that project's declared agents |
| Plugin install | `src/plugins/install/`: `Source` (`OWNER/REPO//FOLDER`, `ref`), review to staging, the owner confirms the commit, `<data>/plugins/NAME/COMMIT/` + `install.json`, config text edits, the index `vendetta.sh/plugins.json`, Settings → Plugins | plugins |
| The apps marketplace | `plugins/apps`: https JSON sources, trust per source, optional review pinned to an entry's digest | marketplace apps; not git, so not the model here |
| Shared skills | the tools plugin copies picked skills into a Claude plugin folder and reloads idle sessions | Claude sessions |

Two findings shape the design:

- `install.sh` writes `manager-prompt.md` into the config once and never again, and
  `instructions()` prefers it. On the owner's host it is the shipped text of an older
  release (32 diff lines behind: no plan list, branch-per-feature, approval, or
  background-job rules) plus one line of the owner's. Managers there run stale rules.
- Agent-facing text has no home between "Vendetta's mechanics" (core) and "the owner's
  way of working" (their copy of a file). Workflows are that home.

## The workflow folder

```
vendetta-workflow.toml
all.md  master.md  manager.md  member.md  agent.md      # any subset
```

```toml
vendetta_workflow = 1            # format version; a newer one is refused with "update Vendetta"
name = "careful-teams"           # [a-z0-9-]{1,40}
version = "1.3.0"                # shown; updates go by commit
description = "Small teams, each change reviewed by a second agent before merge."
tags = ["teams", "review"]

[instructions]                   # files in this folder
all = "all.md"                   # every role below
master = "master.md"
manager = "manager.md"
member = "member.md"
agent = "agent.md"

[team]                           # what a manager's new agents run on, unless it names them
harness = "claude"               # default provider for agents a manager creates
claude = { model = "opus", effort = "medium" }
codex = { model = "gpt-5.5", effort = "high" }

[manager]                        # how teams run; only what the worker enforces
remind_after = "15m"             # [teams] remind_after for these managers
max_members = 6                  # create refused past it, with why
sub_managers = true              # may start sub-managers
```

- Roles: **master** the Master; **manager** an agent with a team; **member** an agent in a
  team; **agent** any other Vendetta-listed root session. A sub-manager takes manager then
  member. A harness's own subagents and teammates take none, as with the skill line.
- Prose carries everything the worker cannot enforce (review habits, commit rules,
  reporting style). Settings carry only what the worker checks, so a typo fails `check`
  rather than being ignored.
- Bounds: UTF-8 text, 16 KiB per file, 64 KiB per workflow, the manifest's files only
  (no links followed, nothing else copied); at most 16 workflows apply to one agent.
- `vendetta workflow new DIR` scaffolds one; `check DIR` validates it.

## Install, update, remove

Shared with plugins: `Source` parsing and fetch, bounded commands, staging and its sweep,
config text edits (`config.rs`), and the index. The git half of `install::review` moves to
`crates/base/src/install/fetch.rs` (fetch a source to staging, return the commit); plugins and
workflows both call it. Workflows add `crates/projects/src/workflows/` (manifest, store, resolve, page,
CLI).

- **Review** (`vendetta workflow review SOURCE [--ref REF]`, the page's Review): fetch,
  read the manifest, print every instruction file whole, the settings, the commit. Nothing
  written outside staging.
- **Install** (owner only, `Control::require_owner_decision`): names the commit the owner
  saw and is refused if it moved. Copies the manifest's files to
  `<data>/workflows/NAME/COMMIT/` with `install.json` `{source, ref, commit, digest,
  installed_ms}`, and writes `[workflows.NAME]`. Applies nowhere until the owner picks a
  scope (decision 5).
- **Update**: fetch `ref` again; the page shows each changed file's diff and each changed
  setting, pinned to the new commit; the old commit applies until the owner confirms.
  A daily check in a thread marks "Update available". Never automatic for a third-party
  repository (decision 4).
- **Remove**: the folder and the table.
- **Local folders** (`source = "~/work/my-workflow"`): the owner's own, read live, no pin;
  how editing works.
- **Fork** (`vendetta workflow fork NAME`): copies the pinned files to
  `~/.config/vendetta/workflows/NAME/` and points `source` there.
- **Index**: `vendetta.sh/plugins.json` gains `workflows: [{name, description, source,
  tags}]`; Vendetta's own live in the repository's `workflows/ID/`, shipped like
  `marketplace/`.

Trust: a workflow's text steers agents with the owner's authority, so the plugin rule
holds: nothing applies before the owner saw that commit's text. Agents may `review` and
`show`; only the owner installs, updates, enables, scopes, edits, or removes.

## Scope, stacking, overrides

Decided (owner, 2026-12-08): workflows apply both globally and per project.

```toml
[workflows.careful-teams]
source = "vendetta-corp/workflows//careful-teams"
ref = "v1"                         # branch or tag; install.json pins the commit
enabled = true
projects = ["shop", "vendetta"]    # absent: every project
skip_projects = ["Chats"]
roles = ["manager", "member"]      # absent: every role it has

[workflows.careful-teams.add]      # the owner's own text, after the workflow's
manager = "Merge only after the owner says go."
member = { file = "~/notes/member-extra.md" }

[workflows.careful-teams.team]     # over the workflow's [team], key by key
claude = { effort = "high" }

[workflows.careful-teams.manager]
max_members = 4
```

Built differently from the first draft: order within a scope is an explicit `order`
key (then name), not the config's table order, since edits rewrite a table at the end;
the short source form is `OWNER/REPO/FOLDER` (`//FOLDER` follows a URL or path).

A project's `vendetta.toml` may name workflows too, so they travel with the repository:

```toml
workflows = [
  "vendetta-corp/workflows//careful-teams@v1",   # pinned by the project's trust
  ".vendetta/workflows/release",                 # a folder in this repository
]
```

Trusting the project approves each at the commit (or in-repo digest) shown, as
declared agents are approved; a moved tag or edited folder waits as "awaiting approval"
while the approved version keeps applying. The owner's config can switch a project-file
workflow off (`[workflows.NAME] enabled = false` matches by name).

**Order.** Text is stacked, never merged:

1. Vendetta's base: the skill line, the manager brief's mechanics (team listing, relay,
   reporting, turn ends). Core, not a workflow.
2. Global workflows, in config order.
3. The project file's, in file order.
4. The owner's project-scoped workflows (`projects = [...]`), in config order.

Each workflow's `all` text, then its role's, then the owner's `add` for it, under a
heading naming it and its commit. When more than one applies, a line before them says:
"These come from several workflows; where they conflict, ask the owner (your managers,
as a member)."

**Settings** take the last scope that sets a key (project over global), then the owner's
`[workflows.NAME.*]`, then a team's `choices` the owner set, then the create's own
arguments. `vendetta workflow show --project P --role R` and the page print the result
with where each value came from.

## How instructions reach agents

The worker composes on demand: `agent_instructions {key}` returns `{roles, sections:
[{workflow, commit, role, text}], digest}` from the installed files, the config, and the
listing's teams. It writes nothing; a `workflows` change event carries per-scope digests so
holders ask again. Harness plugins call it for their extensions.

Each harness declares how it takes them (`Declaration.instructions`):

| Channel | Harness | When |
|---|---|---|
| `system` | Claude: the Mod adds section `vendetta:workflows` in `prompt.compose`, beside `vendetta:owner`, text from its helper. omp: `before_agent_start`. OpenCode: its plugin's system hook, if its API has one (verify in phase 2) | every turn; a change or a role change takes effect next turn. Manual sessions too: they are listed agents with roles |
| `launch` | Codex: an instructions option at launch and resume (which option, and whether it takes a file, verified in phase 2) | at start and every resume |
| `first_prompt` | Antigravity, and any harness that declares neither | Vendetta launches only: a preamble before the first prompt or brief (decision 8) |

Prompt rule: workflow text is owner configuration, as `master-prompt.md` is, not a prompt
or message. The composed text lives in the worker's and the extension's memory; state
keeps only names, commits, and digests. A `launch` text that must be a file goes to
`$XDG_RUNTIME_DIR/vendetta/instructions/KEY.md` (0600, removed when the agent exits); the
durable launch journal records the digest, never the text, and a resume composes again.

The Master's prompt file stays; master-role text follows it in the same channel.

**Sandboxes and people.** A sandbox agent's instructions come from the host: the
sandbox's worker asks over its link, so the host's config governs (decision 10). A
person's worker uses that person's config. `[sandboxes] instructions` stays: it covers
sessions Vendetta does not list.

## The apps

Settings → **Workflows**, a worker settings page published as plugin `vendetta`, as
Plugins is: the web, iOS, and the chooser draw it with what they have, plus one new field.

- **Installed**: a `toggle_row` each (on/off), status its scope ("All projects", "shop,
  vendetta"), actions Scope (ask: All projects or pick), Edit, Update when newer, Remove.
- **Waiting**: reviews fetched, updates to confirm, project-file workflows awaiting
  approval.
- **A workflow's page**: description, version, source and commit, each role's text,
  settings as a table; Install or Update pinned to the commit shown, its ask offering the
  scope.
- **Edit**: per role, an ask with a multi-line text field (new kit field, decision 7),
  saved as the owner's `add` for that role; "Fork to edit everything" for the rest.
- **What applies**: pick a project and role, see the stacked result and each setting's
  origin.
- **Browse**: the index's workflows, each with Review.

New-manager sheets already show model and effort; their defaults now come from the
resolved workflow settings. The chooser's project info lists the project's workflows.

CLI: `vendetta workflow list | search | review | install | update | remove | enable |
disable | scope | edit | fork | show | new | check`.

## Migration

Greenfield: no shims.

- A built-in workflow `vendetta/default` (`workflows/default/`, shipped and updated with
  Vendetta) holds today's `manager-prompt.md` as its `manager.md`, enabled for every
  project. Core keeps the brief's mechanics. `instructions()` and the config copy go;
  `install.sh` stops writing it. The owner's one personal line becomes `[workflows.default.add]
  manager`.
- `[harnesses.PROVIDER] team` leaves the config: team defaults are a workflow's `[team]`,
  the owner's own in `[workflows.default.team]`. `config check` refuses the old key and
  names the new one.
- `master-prompt.md` stays the Master's own file.
- `[sandboxes] instructions` stays.

## Open decisions

| # | Decision | Options | Recommendation |
|---|---|---|---|
| 1 | Manager prompt and team defaults | a. built-in `vendetta/default` workflow b. keep in core, workflows only add | a: one model, and it ends the stale copy problem |
| 2 | `[harnesses.P] team` | a. moves into workflows' `[team]` b. stays as the lowest layer | a: one place for team defaults |
| 3 | Manager text delivery | a. system channel where a harness has one, brief otherwise b. brief only, as today | a: survives compaction and follows edits |
| 4 | Updates | a. owner confirms each, diff shown b. auto for trusted sources | a for third-party; Vendetta's own ship with Vendetta |
| 5 | Scope at install | a. asked at install (All projects / pick / not yet) b. off until enabled c. global at once | a |
| 6 | Workflows in `vendetta.toml` | a. yes, trust-gated b. owner's config only | a: portable with the repository |
| 7 | Editing in the apps | a. multi-line ask field in the kit (web, iOS, chooser) b. "ask an agent to edit" only | a; reusable by other pages |
| 8 | Harnesses with no system channel (Antigravity) | a. preamble in Vendetta launches b. none | a |
| 9 | Workflows that bundle skills | a. later, through the tools plugin's shared plugin folder b. now | a |
| 10 | Sandbox agents | a. host's workflows apply b. sandboxes apply none | a |
| 11 | Index | a. `plugins.json` gains `workflows` b. its own index | a |
| 12 | Conflicts | a. stack with a notice to ask b. later workflow's text replaces earlier for a role | a, as the owner said |

## Vendetta's own workflow (#318)

The proof of concept the owner filed: a general manager per project, a manager per issue,
a pull request per issue reviewed by an independent bot in a loop of at most 10 rounds,
and the general manager merging. The format expresses it so:

- **Named roles** beyond the four: `[roles.reviewer]` with `base` (the built-in role whose
  text it also reads), `instructions`, and its own `harness` and per-provider model and
  effort, so the reviewer runs on another harness than the author. Parsed, checked, and
  served now; an agent takes one at its create (`create_agent {role}`, `vendetta agent
  create --role reviewer`), kept by conversation key as teams are: to build.
- **Params**: `[params] review_rounds = 10`, read by the text as `{{review_rounds}}`, the
  owner's `[workflows.NAME.params]` over it. Every placeholder must name a param. Built.
  The limit is the manager's to keep, as written; the worker counts nothing.
- **Starting agents**: `[agents.ID]` and `[schedules.ID]` as in `vendetta.toml` (a general
  manager per project it applies in, declared and kept running by the project-file
  reconciler, `role` naming a named role), and a schedule with no `cron`/`at` that only a
  trigger runs. A webhook (`[plugins.webhooks.hooks.NAME] schedule = "workflow:NAME/ID"`)
  runs it with the body as untrusted data, as webhooks run schedules today; its prompt
  goes to a declared agent (`agent = "general"`), which starts a per-issue manager. These
  sections need `vendetta_workflow = 2` and the project's trust, as a project file's
  agents do. Built (#316): ids `NAME.ID`, `workflow:NAME/ID[@PROJECT]` for webhooks; `role`
  kept on the agent until creates take one.

## Phase 2 plan

1. `fetch.rs` out of the plugin installer; `crates/projects/src/workflows/` manifest, store, CLI; official
   `workflows/default/`; `agent_instructions`; `config check` for the tables.
2. Stacking and settings resolution into `team_choice`, create's default harness,
   `max_members`, `remind_after`; manager prompt moved; `[harnesses.P] team` removed.
3. Channels: Mod and omp `system`; Codex `launch`; OpenCode `system` or `launch`; Antigravity
   `first_prompt`; change events.
4. Project files' `workflows` with trust; sandboxes over the link.
5. Settings → Workflows page; the multi-line field in the kit and three renderers.
6. Docs: `docs/workflows.md`, `docs/project-file.md`, `docs/plugins.md`, the website,
   the example config; `tests/workflows.py` (owned worker, local repository, install,
   scope, stack, update, remove; fixture agents receive the right roles) and a map entry.
