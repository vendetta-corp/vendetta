---
title: Run recurring work with leads and teams
description: Declare a chief, leads, and their members in one project file, add a Monday schedule, and hear from one agent.
---

This guide sets up agents that always run, arranged as a :term[team] that reports to
you through one of them. The structure lives in a :term[project file], so it is
versioned with the work.

The examples follow Ilya, who runs a two-person company selling a booking tool. The
project is `northwind`.

## Set it up

::::path
### Write the project file

Put a `vendetta.toml` at the root of the project's git repository:

```toml title="~/projects/northwind/vendetta.toml"
[agents.chief]
name = "Chief of staff"
manager = true
brief = """
You run Northwind's recurring work through three leads. Collect their reports,
tell me what needs a decision, and keep the rest moving.
"""

[agents.eng]
name = "Engineering lead"
manager = "chief"
brief = "You lead engineering for the booking tool. Your team is the backend agent."

[agents.backend]
name = "Backend"
manager = "eng"
brief = "You own the booking API in api/."

[agents.growth]
name = "Growth lead"
manager = "chief"
brief = "You own pricing and the landing page."

[agents.support]
name = "Support lead"
manager = "chief"
brief = "You triage the support inbox."

[schedules.monday]
cron = "0 8 * * 1"
timezone = "Europe/Berlin"
agent = "chief"
prompt = "Collect last week's work from each lead and report."
```

Each `[agents.ID]` is a :term[declared agent]: one that always runs. Vendetta starts
it with its `brief` as its first prompt and resumes the same conversation whenever it exits. Without
`provider`, an agent runs on `[harnesses] default`; omp, Codex, and Claude Code can be
declared.

### Get the team shape right

`manager = true` makes an agent a :term[manager]. `manager = "chief"` puts an agent in
the chief's team, :term[muted], so its news goes to the chief.

:::caution
A lead is a manager only if `manager = true`, or if another declared agent names it,
as `backend` names `eng` above. In this file `growth` and `support` have no declared
members, so they are plain members of the chief's team: agents they start land
outside every team until they :term[adopt] them. Declare a member under each lead that
should run a team, or say in its brief that it must adopt the agents it starts.
:::

Teams nest to any depth and may not form a cycle. A file holds up to 32 agents and
64 schedules.

### Trust the project

Nothing in the file runs until you :term[trust] its project. Only you can, from the app or
the chooser; an agent, the Master, a schedule, and a shell cannot.

Vendetta finds the file once the project is known to it: a tmux session in that
folder, or an agent that runs or ran there. Check what it found:

```sh
vendetta project status
```

- **Web client:** open the project. A card for the file says nothing in it runs
  until you trust the project. Choose **Trust**, read the agents and schedules it
  lists, and confirm with **Trust project**.
- **iPhone:** open the project, find its `vendetta.toml` section, and tap **Trust**.
- **Chooser:** select the project and press <kbd>A</kbd>.

The agents start a few at a time. Later edits to agents and schedules you trusted
apply without asking. An agent or schedule the file adds afterwards waits for your
approval, so a `git pull` can't add work that runs unasked.

### See the team

The chief appears with its team beneath it, and each lead with its own members
beneath that. In the overview, each card names its team: **Manages N**, or its
manager. Fold a team under its manager to shorten the list; folded, it still marks a
member that waits on a question or an approval.

::clip{slug=team-tree}

Members are muted. Their finished turns, questions, and errors reach their manager,
and the manager tells you what matters, with links that open the member's exact
reply.

### Hear from the chief on Monday

The `monday` schedule prompts the chief at 08:00 on Mondays. The chief asks its
leads, and you get one report. A link in it opens the lead's chat at the reply it
refers to.

File schedules show on the schedules screen, where you can pause one, run it now,
and acknowledge a failed run. To change one, edit the file. A run while the chief is
paused or failed fails and is not retried.
::::

## Start a run from another service

A schedule with no `cron` or `at` runs only on demand: by **Run now**, or by a
[webhook](/using/webhooks/). Add one for support triage and point a hook at it:

```toml
[schedules.triage]
agent = "support"
prompt = "New support mail arrived. Triage it and report what needs me."
```

The hook names the schedule by its ID, which for a file schedule starts with `file-`;
`vendetta schedule list` shows it.

## Decide on a page

Ask a lead for a comparison and it can answer with a page: three pricing options
side by side, with a button for each. Open it in the chat, pick one, and the page
sends your choice to the agent as a message. See
[A checklist page you reuse](/guides/checklist-page/).

## Ask the Master by voice

With a [Master](/using/master/) configured, **Talk to Master** starts a hands-free
conversation in the app: it sends when you pause, reads the reply aloud, and listens
again. The Master can list and read every agent, so "what is engineering blocked
on?" is a question for it.

## Keep approvals

Declared agents are started by Vendetta, so on your computer they ask before they run
commands. An :term[approval] is never answered by a manager, the Master, or a
schedule. It waits for you in the app's **Needs you** lane and at the agent's
terminal. A muted member's approval is reported to its manager, whose job is to tell
you.

## Stop and change agents

- **Stopping** a declared agent from the app or the chooser pauses it until you
  start it again. Typing `/exit` in its terminal does not: Vendetta resumes it.
- **Renaming** happens in the file.
- **Model and effort** come from the file (`model`, `effort`). A member without them
  takes its manager's team choices, then `[harnesses.PROVIDER] team`.
- **An agent that keeps exiting** soon after it starts is marked failed, and you are
  told. It waits for you to start it.

With many agents on one login, watch your plan's limits. See
[Usage and context](/using/progress/#usage-and-context) for where each app shows
them.

The full format is in [Project file](/running/project-file/).
