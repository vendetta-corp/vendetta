# People

A person is a Vendetta of their own on this host: their own worker, Master,
schedules, address, and paired devices, running under your account. Their agents run
only in their sandbox projects' sandboxes, in your rootless Podman, never on the host itself. They own
their Vendetta; it never sees your agents, and yours never see theirs. Their workers are
systemd user units, so people live on a Linux host; on macOS `vendetta people` refuses.

- **A person** has one address and a pairing code. They open the address, enter the
  code, and they are in.
- **A project** belongs to whoever made it and runs in a sandbox. Either of you can
  share a whole project with the other.
- **Sharing** is one list: Claude, Git, Voice, Skills, MCP servers, and Passwords. It goes
  on Everyone, on a person, or on a project. Your credentials never leave your account.

```sh
vendetta people add ana             # their folder, workers, address, Master; then Connect
                                    # --display-name "Ana" sets what people see them called
vendetta people connect ana         # address, a new code, a QR, and an invite to send
vendetta people list                # each person: status, address, what they have
vendetta people rename ana "Ana"    # what people see them called; two people of one name show by login name
vendetta people update              # after you deploy: config written again, workers restarted
vendetta people update ana --master off   # no Master for them (--master on: theirs again)
vendetta people remove ana          # confirm, then their workers, projects, and folder go

vendetta share ana                  # what Ana has, and where each item comes from
vendetta share ana --skill writing-plans  # --off turns it off
vendetta share groceries --with ana # share your project groceries with Ana
```

Run them as yourself; nothing needs `sudo`. `--dry-run` on `add`, `update`, and `remove`
prints every step and runs nothing. Every step checks before it acts, so rerunning a
command that failed finishes it; `list` shows an unfinished one as setting up, with its step.

## Once, before the first person

- Rootless Podman. People's projects always run in it, on an image `people add` gets for
  them (`people/image.json`) and `people update` gets again after an install, as
  `sandbox image build` does, whatever runtime your own projects use; when CI has no
  image of your install's sources, it builds it here. Without a Master
  (`[people] master = false`), the image is got by the first `update` after they have a
  project.
- `loginctl enable-linger`, so your user manager, and their Vendetta with it, keeps
  running when you log out.
- For their addresses on your tailnet, the [Tailscale plugin](plugins.md#tailscale), with
  `sudo tailscale set --operator=$USER` once, so it runs `tailscale serve` as you. Without
  it, serve each person's port yourself; `add` says which.

## What `add` makes

- `~/.local/state/vendetta/people/ana/` (0700): their state, their config, their
  projects (`home/projects`), and the Claude and git folders of their sandboxes.
- Their workers: `vendetta-person-schedule@ana` and `vendetta-person-notify@ana`, your
  user units, which run `vendetta person ana …` in their folder. A person runs your
  installed Vendetta. Their sandboxes run in Podman's own scopes, never in these units, so
  restarting a worker never stops one; `podman-restart.service`, which starts them after a
  reboot (Podman 5 and later: [on Podman 4](sandboxes.md#docker-or-podman) they stay stopped), gets a drop-in (`podman-restart.service.d/vendetta-scopes.conf`) for the same.
- A config you own (`people/ana/config/vendetta/config.toml`): the next free app port
  from 8744 (`--port`), their address on your tailnet host (this host's, as the
  Tailscale plugin reports it, else your own app address's, or `--tailnet-host`), their
  sandboxes' names (`vendetta.ana.PROJECT`), limits, image, and your `[sandboxes]
  instructions`. `update` writes these tables again; any other table you add (their
  `[plugins.ntfy]`, say) stays.
- Their own [apps](marketplace.md): the official apps you installed, their own sources
  and installs, and apps their agents add, kept in their state, apart from yours.
- Their Chats: a sandbox project, `chats`, that holds their Master and every agent they
  start without a project, each in a folder of its own. Their apps show it as Chats, with
  the Master as its own row. It is never shared and does not count against their projects.
- Claude, Git, and Voice on their Sharing list. Codex, Antigravity, skills, MCP servers,
  and passwords are off until you turn them on.

Then `people connect ana` (Connect a device, in the apps) gives their address, a pairing
code, a QR, and an invite to send them. Their phone needs tailnet access to this
host: invite them or share the host. Messaging bots for them are not set up; add
their own to their config.

Their projects' limits are yours to set:

```toml
[people]
memory = "2g"   # each project
cpus = 2.0      # each project
pids = 1024     # each project
sandboxes = 5   # projects per person
master = true   # make each person's Master
```

Your own agents run as you, so they can read people's folders. Their agents run in
sandboxes, which see only their own clone and their own sockets.

## Sharing

One list, set in three places. Each adds to the others; nothing takes away.

| On | Reaches |
|---|---|
| Everyone | Every person, people added later too, and every sandbox project, yours included. |
| A person | Every project they made, and their Master. |
| A project | That project, on top of the rest. |

A sandbox project's list is Everyone's, then its owner's (when the owner is a person),
then its own. Your sandbox projects get Everyone's and what you share on each. A
project shared with someone keeps its own list: Ana working in your `vendetta` gets what
`vendetta` has, not what Ana has. For a manager in a chat shared with you, the sharer's
[Manager updates](notifications.md#manager-updates) setting governs; you cannot change it.

| Item | On | Gives |
|---|---|---|
| Claude | Everyone, a person, a person's project | Your Claude login, through your [Claude proxy](sandboxes.md#your-claude-login). Your own projects always have it. Joined to a coordinator, each can take this worker's login or the coordinator's ([where each login comes from](coordinator.md#where-each-claude-login-comes-from)). |
| Codex | anywhere but your own agents | Your Codex (ChatGPT) login, from the same place as the target's Claude login, through the [proxy](coordinator.md#where-each-claude-login-comes-from). Separate from Claude: sharing Claude doesn't give it. Your own agents always have it. |
| Antigravity | anywhere but your own agents | Your Antigravity (Google) login, the same way. |
| Git | Everyone, a person, a person's project | Your git login for your [git hosts](#git). Your own projects always have it. |
| Voice | Everyone, a person | [Transcription and reading aloud](voice.md#for-people) for their apps, through your worker. |
| Skills | anywhere | Your skills, one by one. |
| MCP tools | anywhere | A server's tools, all of them (new ones too) or one by one, through one MCP server, `vendetta`. **A shared tool runs on your side, as you**: whoever has it can do with it what you can. |
| Passwords | anywhere | A whole vault or one item of your password manager. |

```sh
vendetta share TARGET                     # its list, with where each item comes from
vendetta share TARGET --claude --codex --agy --git --voice --skill NAME --mcp NAME --tool SERVER/TOOL \
                      --vault pass://Team --item "pass://Team/GitHub PAT" [--off]
vendetta share TARGET --claude-login own|coordinator|default   # whose Claude login it takes
```

TARGET is `everyone`, `host` (the agents your worker starts on its own host: they get the whole
library, so `host` takes only `--skip` and `--unskip`, [Skills and MCP servers](skills-and-tools.md#who-gets-what)), a person, one of your projects, or `PERSON/PROJECT`. When a name is
both a person and a project, say `person:NAME` or `project:NAME`. Flags repeat and run in
order; the first refusal stops the rest and says what was done. With a skill, server, or tool
it returns once the tools plugin serves the change (up to 30 s), so an agent started next has it.

- **Claude** on or off reaches a running project when it is next recreated; the list says
  "Applies when PROJECT restarts". A project without Claude uses its own login
  (`vendetta sandbox login NAME`, or its terminal in the app). A consumer Claude
  subscription is for one person: serving another person's Claude from yours is account
  sharing under Anthropic's terms.
- **Codex**, **Antigravity**, **Git**, **Voice**, skills, and passwords apply at once.
  A sandbox gets Codex's and Antigravity's sockets; the sandbox image runs neither CLI yet.
- **MCP tools**: `--mcp NAME` for a whole server and `--tool SERVER/TOOL` for one tool
  ([MCP servers](skills-and-tools.md#mcp-servers)). They reach running chats at once. A chat whose harness cannot take a first or last tool
  without a restart is told so once.
- **Passwords**: a shared vault or item shows in their agents' search; every read is a
  request the project's owner approves, as yours are. In Ana's projects Ana approves; in
  yours, you do, whoever started the agent. A save goes only into a shared vault, each one
  a card to approve. You see every read and save of what you share.
- A project's own skill or server of the same name is never replaced: `vendetta tools status`
  lists it. Something you no longer have (a removed skill, a vault the manager no longer
  lists) shows as gone and gives nothing until you turn it off.

Your agents can add, update, and remove people, share projects, and turn skills on and
off. Claude, Git, Voice, MCP servers, and passwords act with your credentials, so only
you change them: from the apps or your own terminal.

## Their own Master

On unless you turn it off (`people update ana --master off`, or "Their own Master" in the
person's settings). Without it, they have no Master row, no To Master, and their Telegram
or Discord General chat and Master schedules say there is none; they still start agents in
their projects. Their Chats sandbox stops; their other chats there can be resumed, and
the old Master's chat shows only in their history. `--master on` starts a new Master in
their Chats, as `add` does. `[people] master = false` gives no one a Master, or a Chats,
whatever each person's setting says.

Their Master starts with the harness `[master.start]` names, else one their Chats has a
login for: Claude when you share only Claude. A `sandbox recreate` or update starts it
again if it ran.

## Cleaning up their chats

You delete a person's chats from your side, without their device, as the app's Delete does:

```sh
vendetta person ana agent delete KEY                      # a chat with an agent, gone or not
vendetta person ana service call app starts '{}'          # their starting and failed chats
vendetta person ana service call app delete_start '{"topic": "t…"}'
```

## Their address

People shows one address per person, with Copy:

- **Live**: their address answers.
- **Address not live yet · Fix**: their tailnet name waits for a tailnet admin. Fix lists
  what to do in the Tailscale admin console; `people connect` gives a port address that
  works until then.
- **Offline**: their Vendetta is stopped or unreachable.

## Their own accounts

They connect GitHub (and providers like it) themselves, in their Settings → Connections,
with your `[plugins.github] client_id`, which `add` and `update` write into their config
while your GitHub plugin runs. Its token stays in their folder and reaches only their
projects; you see only the account it is ("GitHub octocat", under their name).

## Git

With `[plugins.git-proxy]` on your side ([plugins](plugins.md#git-proxy)), a project with
Git clones, fetches, and pushes your git hosts' repos with your login, which never leaves
your proxy. They can read every repo your login can and, unless a host has
`push = false`, push to it.

## Removing someone

`remove` lists what goes and asks you to type the name (`--confirm NAME` without a
terminal; `--plan` prints the list as JSON and removes nothing): their tailnet port, each project's sandbox and volumes, their workers, their
Sharing list, and their folder with their conversations, chats, paired devices, and
clones. `--keep-state` keeps the folder as `people/.removed/NAME-DATE`, with each
project's volumes exported beside it (`NAME-DATE.volumes/*.tar`).

The list ends with the work that would be lost, read as [a project's
removal](sandboxes.md#what-a-removal-would-lose) reads it: for each project, how many changes are not
committed, how many commits not pushed, and how many files are in no repository. You see how much there
is and the project's name, never their branches, files, or messages. A project that could not be read is
named too. None of this stops the removal, and `--keep-state` keeps it all, except changes that only a
container has, such as a worktree in its `/tmp`: those have a line of their own.

Only people `add` made are touched; the record is `instances.json` in your state
directory.

## From the apps

People has its own screen in the web client and the iOS app. Everyone is the row on top;
each person shows a status dot and one line of what they have ("Claude · Git · Voice · 3
more · 2 projects"). A person's screen has their address, Connect a device, their
projects, and their Sharing list; items from Everyone are dimmed and say so. Each project
has its own Sharing list. Add person asks for a name only and shows each step; a failed
one has Retry. Update shows only when a person runs an older build than yours. Remove
shows its plan first, and goes only while nothing in it changed.

A paired device of yours can add and remove people and change what they have. Revoke a
lost device at once: `vendetta app devices`, then `vendetta app revoke ID`.

People see each other's names only; yours is `[instances] display_name` in your config, your login name by default. Two people of one name go by their login names. You also see each person's projects and their state,
and can start, stop, fetch, recreate, and remove them, and make new ones in their folder:
their Vendetta does it. You never see their chats unless they share one.
