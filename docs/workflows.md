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
vendetta workflow show --project shop --role manager   # what a manager there reads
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
codex = { effort = "high" }

[team]                    # what a manager's new agents run on, unless it names them
harness = "claude"
claude = { model = "opus", effort = "medium" }

[manager]
remind_after = "15m"      # a member's news unanswered this long reminds its manager
max_members = 6           # a manager's create refused past it
sub_managers = true       # whether a manager may start sub-managers
```

An agent takes a named role at its create: `vendetta agent create --role reviewer`, or
`role` in `create_agent`. It reads the role's text after its base role's, and starts on the
role's harness, model, and effort unless the create names them. Each file is plain text, at most 16 KiB; a workflow at most 64 KiB. `vendetta workflow new
DIR NAME` starts one; `vendetta workflow check DIR` checks it.

## How agents get it

Claude, omp, and OpenCode sessions read their workflows in their system prompt, read again
at most every 30 seconds, so a change or a new role applies to the next turn. A Codex agent
Vendetta starts or resumes gets them as its developer instructions, which outlast
compaction; past 8 KiB, or when its role changes, they go once ahead of its next prompt or
brief. Other harnesses get them once, ahead of the first prompt Vendetta sends. A harness's
own subagents and teammates get none. `vendetta workflow mine` prints
what the calling agent reads.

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

`vendetta workflow add default manager FILE`, `vendetta workflow disable default`, and
Settings → Workflows do the same. It takes no `source` or `path`, and can't be removed.

## Installing and trust

A workflow's text reaches your agents as your own instructions, so nothing applies before
you have read it: `install` prints the whole of it and pins the commit you saw. `update`
fetches it again, shows what changed, and moves to the new commit once you confirm; until
then the old one applies. Only you install, update, change, or remove one, at your terminal
or in the Vendetta app; agents may `review` and `show`.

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

`vendetta workflow scope`, `add`, `param`, `enable`, and `disable` write these for you, as
does Settings → Workflows in the Vendetta app: review and install, your text for each
role, where each applies, Update, and Remove.

Workflows for every project come first, then those for chosen projects; within each, by
`order`, then name. An agent reads each one's text under a heading naming it; when several
apply, it is told to ask you (a member: its managers) where two conflict.

Team settings take the last workflow that sets each one, your `[workflows.NAME.team]`
over the workflow's. A team's own model and effort, set in the apps, and what a create
names, come before any workflow. `show` says where each value comes from.
