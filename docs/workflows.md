# Workflows

A workflow is a folder in a git repository holding instructions for your agents by role,
and settings for teams. Install one and every agent it applies to reads it: the Master,
managers, team members, and plain agents each get their part. Several workflows can apply
at once.

```sh
vendetta workflow review OWNER/REPO/FOLDER     # print it whole; installs nothing
vendetta workflow install OWNER/REPO/FOLDER    # review, confirm, install at that commit
vendetta workflow install ~/my-workflow --live # a folder of yours, read as you edit it
vendetta workflow list
vendetta workflow show shop --role manager   # what a manager there reads
```

A source is `OWNER/REPO[/FOLDER]` on GitHub, `HOST/OWNER/REPO[/FOLDER]`, or any git URL or
path with `//FOLDER` after it; `--ref` follows a branch or tag.

## What it holds

```toml
# vendetta-workflow.toml
vendetta_workflow = 1
name = "careful-teams"
version = "1.3.0"
description = "Small teams, each change reviewed before merge."

[instructions]            # files in this folder, each optional
all = "all.md"            # every role
master = "master.md"
manager = "manager.md"
member = "member.md"
agent = "agent.md"        # agents in no team

[params]                  # values the text reads as {{review_rounds}}
review_rounds = 10

[roles.reviewer]          # a role of its own, beside the four
description = "Reviews each change on its own"
base = "member"           # also reads the member text
instructions = "reviewer.md"
harness = "codex"         # what an agent in this role runs on
# headless = true         # start headless (without a terminal) or false for regular (in a terminal)
codex = { effort = "high" }

[team]                    # what a manager's new agents run on, unless it names them
harness = "claude"
# headless = true         # start team agents headless (without a terminal) by default
claude = { model = "opus", effort = "medium" }

[manager]
remind_after = "15m"      # a member's news unanswered this long reminds its manager
max_members = 6           # a manager's create refused past it
sub_managers = true       # whether a manager may start sub-managers
```

An agent takes a named role at its create: `vendetta agent create --role reviewer`, or
`role` in `create_agent`. It reads the role's text after its base role's, and starts on the
role's harness, model, effort, and `headless` setting unless the create names them. Each file is plain text, at most 16 KiB; a workflow at most 64 KiB. `vendetta workflow new
DIR NAME` starts one; `vendetta workflow check DIR` checks it.

## Agents and schedules

With `vendetta_workflow = 2`, a workflow can also start agents and keep schedules in each
project it applies in. They take the keys of a [project file's](project-file.md)
`[agents]` and `[schedules]`:

```toml
# vendetta-workflow.toml
vendetta_workflow = 2
name = "issue-flow"

[roles.reviewer]
base = "member"
instructions = "reviewer.md"

[agents.general]
name = "General manager"
manager = true
brief = "Start a manager for each issue. Merge what the reviewer approves."

[schedules.review]        # no cron or at: only a trigger runs it
agent = "general"
quiet = true              # its turns alert nobody unless the agent flags its reply
prompt = "A pull request changed: have a reviewer check it, then tell me."
```

They run only in projects whose file you trusted, under the workflow's name: here
`issue-flow.general` in each, started and kept running as the file's own agents are, and
shown with the file. A schedule's `agent` names one of the workflow's agents. An agent's
`role` names one of its `[roles]`, which it starts in. An update
that changes them applies on the worker's next pass. Format 1 refuses these sections.

A [webhook](webhooks.md) runs such a schedule:

```toml
[plugins.webhooks.hooks.pr]
schedule = "workflow:issue-flow/review"          # in each trusted project that has it
# schedule = "workflow:issue-flow/review@shop"   # in shop only
secret = { env = "PR_HOOK_SECRET" }
body = true
```

`vendetta workflow check` and `review` list what a workflow starts.

## How agents get it

Claude (in a terminal), omp, and OpenCode sessions read their workflows in their system
prompt, read again at most every 30 seconds, so a change or a new role applies to the next
turn. A headless Claude gets them at start in its system prompt (or on its first prompt when started
by a schedule); when they or its role change, they go once on its next prompt (and again after
compaction). Antigravity gets them as its conversation starts, and once more on the next prompt after
they change. A Codex agent
Vendetta starts or resumes gets them as its developer instructions, which outlast
compaction; past 8 KiB, or when its role changes, they go once ahead of its next prompt or
brief. Other harnesses get them once, ahead of the first prompt Vendetta sends. A harness's
own subagents and teammates get none. `vendetta workflow mine` prints
what the calling agent reads.

An agent in a [sandbox](sandboxes.md) reads the workflows of the Vendetta that hosts it,
for the sandbox's project, with roles from its teams there, and takes its named roles; the
sandbox's own config has none. While the sandbox cannot reach its host, its agents read none.

[Reviewed pull requests](review-workflow.md) is a complete one: a manager per GitHub issue,
and an independent reviewer bot for each pull request. [vendetta.sh/workflows](https://vendetta.sh/workflows)
lists it with the other examples that ship in this repository (solo work with review, bug
triage, docs upkeep), each with its install command and params.

## Vendetta's own: default

The `default` workflow ships with Vendetta and applies everywhere: its manager text is how a
manager leads its team (`workflows/default/manager.md`), updated with each release. Add your
own lines after it, set team defaults, or turn it off:

```toml
[workflows.default.add]
manager = "Merge only after I say go."

[workflows.default.team]          # what a manager's new agents run on
claude = { model = "opus", effort = "medium" }
```

`vendetta workflow add default manager FILE` and `vendetta workflow disable default` do the
same. It takes no `source` or `path`, and can't be removed.

## Installing and trust

A workflow's text reaches your agents as your own instructions, so nothing applies before
you have read it: `install` prints the whole of it and pins the commit you saw. `update`
fetches it again, shows what changed, and moves to the new commit once you confirm; until
then the old one applies. Only you install, update, change, or remove one, at your terminal;
agents may `review` and `show`.

`vendetta workflow fork NAME DIR` copies an installed workflow into a folder of yours and
reads it from there, live, to change any part of it.

## Where it applies

```toml
[workflows.careful-teams]
source = "me/workflows/careful-teams"
ref = "v1"
projects = ["shop"]         # absent: every project
skip_projects = ["Chats"]
roles = ["manager", "member"]   # absent: every role it has text for
order = -1                  # lower first among its scope, then by name
enabled = true

[workflows.careful-teams.add]   # your text after the workflow's, by part
manager = "Merge only after I say go."

[workflows.careful-teams.params]
review_rounds = 5

[workflows.careful-teams.team]  # over the workflow's [team], key by key
claude = { effort = "high" }
```

`vendetta workflow scope`, `add`, `param`, `enable`, and `disable` write these for you.

### From a project's file

A project's [`vendetta.toml`](project-file.md) can name workflows you installed, so they
travel with the repository:

```toml
# vendetta.toml
workflows = ["careful-teams", "release"]
```

They apply to that project once you trust the file, as its agents do; a name added later
waits for your approval. One you turned off, or whose `skip_projects` lists the project,
stays off; a name you have not installed is shown with the file and applies nothing.

### Order

Workflows for every project come first, then those the project's file names, in its
order, then those you scoped to the project; within each, by `order`, then name. An agent reads each one's text under a heading naming it; when several
apply, it is told to ask you (a member: its managers) where two conflict.

Team settings take the last workflow that sets each one, your `[workflows.NAME.team]`
over the workflow's. A team's own model and effort, set in the apps, and what a create
names, come before any workflow. `show` says where each value comes from.
