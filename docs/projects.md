# Projects

A project is a repository. Every checkout and worktree of it, on this host and on your
other [workers](coordinator.md), is one project, and its agents are listed together
wherever they run. A [sandbox](sandboxes.md) project is its own project, named after its
sandbox, even when a checkout here has the same remote. An agent in a folder outside every
repository is in **Chats**.

## What makes one project

Vendetta knows a repository by its `origin` remote. Its https, ssh, and `git@HOST:` forms
are the same project. A repository with no `origin` goes by its default branch's upstream
remote. One with no remote at all stays on the host it is on: it is never cloned
anywhere else.

Its id is `git:` and that remote without the scheme, such as
`git:git.example.dev/team/api`. Two repositories with the same folder name are two
projects; the second is named after its remote, such as `else/api`. A pane's folder decides its project, never its tmux session.

Inside a project, its agents are listed beneath it whatever checkout or worktree each runs
in.
An agent started by folder alone opens in its project's tmux session.

## Where agents run

On one host, agents run in your terminals, as you. Add more places as you need them:

| Place | What it is | What it needs | Set it up |
|---|---|---|---|
| This host (`host`) | Your own checkouts, your logins | Nothing | |
| A sandbox | A container or VM for one project, on a private clone | Docker, Podman, or the VM tools here (`vendetta sandbox runtimes`) | [Sandboxes](sandboxes.md) |
| A sandbox on an SSH host | The same container on another host, which your worker drives over SSH | SSH and Docker or Podman there; no Vendetta | [On another host](sandboxes.md#on-another-host) |
| Another worker | Another host that runs Vendetta and its own agents, linked to yours | Vendetta there, and a [coordinator](coordinator.md) | [Coordinator](coordinator.md#set-up-a-coordinator) |

An SSH host is the lighter choice: nothing of Vendetta runs on it but its sandboxes, and your
logins reach them through your worker. A worker is a full Vendetta with its own terminals,
logins, and sandboxes; with a coordinator, every worker lists and controls the agents of
all of them.

## Places

A **place** is where an agent can run: this host (`host`), a project's sandbox, or, with
a [coordinator](coordinator.md), another worker. A sandbox holds one project's clone, so a
project's places are this host, its own sandbox (offered to be made when it has none
yet), and your other workers with theirs. Each place shows its OS (`linux` or `macos`) and
its tags.

- This host's tags are `[worker] tags` in the [configuration](configuration.md).
- A sandbox's are its project's (`vendetta sandbox project set NAME --tags a,b`) and its
  host's (`[hosts.NAME] tags`).
- Another worker's place is its name, such as `studio`, and its sandboxes are
  `studio/NAME`.
- A run is a machine a [plugin](plugin-authoring.md#runs) starts for the agents on it, gone with
  the last of them: `github` is [a GitHub Actions runner](hosts.md#github-actions). `--place KIND` makes a new one, named after the agent's `--name`, else the project; `--place KIND-NAME`
  is the one of that name, made if there is none.

Every project has a **default place**: this host, or a sandbox project's sandbox. With several
computers it is **Auto** in the apps and the chooser: the coordinator picks one of yours in turn,
until you set a place. Change it, the project's name, and its colour with **Y** in the chooser, or in the
project's settings in the apps.

## Starting an agent

A new agent starts on the project's default place; on Auto, its chat says which computer it got,
and it runs on that computer's own login. To pick another, use **Place** in the
chooser's new-agent dialog (**←** and **→**), or the host after the project in the apps'
New agent. Each place says whether it has a checkout, would clone one, or cannot take the
project, and why. From the command line, `vendetta agent create --place NAME`;
`vendetta agent options` lists the places. With a coordinator, `--place auto` takes your
computers [in turn](coordinator.md#auto).

- **A checkout there:** the agent starts in the same folder of it: the main checkout, or with
  none there, the worktree used last. Of several clones, the one Vendetta knew first. The
  chooser's Folder starts there too; type another clone's or a worktree's folder, or give
  `--cwd`, to start in that one.
- **No checkout:** Vendetta clones `origin` first. On this host it goes into
  `[sandboxes] checkouts`/NAME. For its own sandbox, Vendetta makes the project's sandbox,
  named after it, from `origin`, with git through your
  [git login](sandboxes.md#your-git-login). The apps, the chooser, and `vendetta agent create`
  follow the clone as a job, and the agent starts once it is done; Esc closes the
  chooser's dialog meanwhile, and the clone and the start go on.
- **Refused**, before anything starts:
  - the project has no remote
  - its remote does not answer from there
  - nothing there serves its git host
  - the sandbox runs another project
  - a person's sandbox is given no git

## The project file

A [`vendetta.toml`](project-file.md) at the repository's root declares agents that always
run, their teams, and schedules. Vendetta reads it from the default branch as pushed, never
your working tree, and sees a push from anywhere within 5 minutes. Nothing in
it runs until you trust the project, once, from the chooser or the apps; trust belongs to
the project, so every checkout and every worker shares it.

Its agents run where their `on` selectors put them, by OS, tag, or place name, and keep that
place until it is gone ([placement](project-file.md#placement)). While nothing matches, an
agent waits for a place and you are told.

## Schedules

A schedule can run in a project rather than a folder: `vendetta schedule add --project ID
--place NAME` starts or prompts its agent in that place's checkout, cloning one first when
there is none ([schedules](scheduling.md)), by the project's id.
With a coordinator, a place may name another worker ([schedules](coordinator.md#schedules)).
