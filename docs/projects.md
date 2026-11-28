# Projects

A project is a repository. Every checkout and worktree of it, on this computer, in its
[machines](machines.md), and on your other [workers](coordinator.md), is one project, and
its agents are listed together wherever they run. An agent in a folder outside every
repository is in **Chats**.

## What makes one project

Vendetta knows a repository by its `origin` remote. Its https, ssh, and `git@HOST:` forms
are the same project. A repository with no `origin` goes by its default branch's upstream
remote. One with no remote at all stays on the computer it is on: it is never cloned
anywhere else.

Two repositories with the same folder name are two projects; the second is named after its
remote, such as `else/api`. A pane's tmux session no longer decides its project: its
folder does.

Inside a project, agents are grouped by the checkout or worktree they run in, once there is
more than one. The chooser gives each checkout its own row, the apps their own section.

## Places

A **place** is where an agent can run: this computer (`host`), a project machine, or, with
a [coordinator](coordinator.md), another worker. A machine holds one project's clone, so a
project's places are this computer, its own machine (offered to be made when it has none
yet), and your other workers. Each place shows its OS (`linux` or `macos`) and its tags.

- This computer's tags are `[worker] tags` in the [configuration](configuration.md).
- A machine's are its project's (`vendetta machine project set NAME --tags a,b`) and its
  box's (`[machines.boxes.NAME] tags`).

Every project has a **default place**: this computer, or a container project's machine.
Change it, the project's name, and its colour with **Y** in the chooser, or in the
project's settings in the apps.

## Starting an agent

A new agent starts on the project's default place. To pick another, use **Place** in the
chooser's new-agent dialog (**←** and **→**), or the place under the project in the apps'
New Agent. Each place says whether it has a checkout, would clone one, or cannot take the
project, and why.

- **A checkout there:** the agent starts in the same folder of it.
- **No checkout:** Vendetta clones `origin` first. On this computer it goes into
  `[machines] checkouts`/NAME. For its own machine, Vendetta makes the project's container,
  named after it, from `origin`, with git through your
  [git login](machines.md#your-git-login). The apps follow the clone as a job, and the agent
  starts once it is done.
- **Refused**, before anything starts:
  - the project has no remote
  - its remote does not answer from there
  - nothing there serves its git host
  - the machine runs another project
  - a person's machine is given no git

A [project file](project-file.md)'s agents run where their `on` selectors put them
([placement](project-file.md#placement)).
