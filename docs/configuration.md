# Configuration

Change everyday settings with commands, and leave the file for the host itself:

| To change | Run |
| --- | --- |
| Everyday settings: the default agent, alerts, clean-up, reminders, icons | `vendetta config`, and pick from the list |
| Plugins: on, off, and what each needs | `vendetta plugin`, or `vendetta plugin enable NAME` |
| Skills and MCP servers for your agents | `vendetta skill`, `vendetta mcp` ([Skills and tools](skills-and-tools.md)) |
| Workflows and a team's settings | `vendetta workflow` ([Workflows](workflows.md)) |
| What people and projects get from you | `vendetta share`, `vendetta people` ([People](people.md)) |
| Sandbox projects | `vendetta sandbox` ([Sandboxes](sandboxes.md)) |
| Schedules | `vendetta schedule` ([Schedules](scheduling.md)) |
| Any other key | `vendetta config set KEY VALUE` |
| The host: programs and arguments, sandbox limits, VMs, SSH hosts, placement | `vendetta config edit` |

`vendetta status` says how this host stands, and what to run for anything wrong.

```sh
vendetta config set auto_delete.enabled on
vendetta config set auto_delete.skip_projects work notes   # a list: each entry in turn
vendetta config set plugins.ntfy.url https://ntfy.sh/my-topic
vendetta config unset auto_delete.after                    # back to its default
```

`set`, `unset`, and `edit` check the whole file before they write it, keep its comments and
order, and have the worker apply it. Setting a plugin's key never turns the plugin on:
`vendetta plugin enable NAME` does. A password or token is asked for, or read from stdin
(`vendetta config set KEY -`), never taken from the command line, and the file is then yours
alone to read; most keys take a reference to one ([Secrets](secrets.md)).

## The files

Vendetta reads two config files:

- **`~/.config/vendetta/config.toml`**: every worker's own. Agents, harnesses, plugins,
  sandboxes, and everything else this host runs.
- **`~/.config/vendetta/coordinator.toml`**: the [coordinator](coordinator.md)'s, read
  by `vendetta coordinator run`, with the `[plugins.*]` it runs. For a plugin in several
  files, `config.toml` wins over `coordinator.toml`, then `shared.toml`.

Each file takes only its own keys, and a table of the same name means different things
in each: `[coordinator]` in `config.toml` names the coordinator this worker joined, in
`coordinator.toml` it sets up the coordinator itself.

A missing key takes its default. Unknown top-level tables and unknown keys in other sections of
`config.toml` are ignored with a warning in `vendetta config check` and the worker log;
sections that grant, restrict, limit, or delete stay strict and reject unknown keys (keeping
the last good config and alerting): `[secrets]` (`[[secrets.allow]]`), `[[placement]]`,
`[sandboxes]`, `[hosts.NAME]`, `[vms]`, `[person]`, `[people]`, `[auto_delete]`, `[owner]`,
`[claude]`, `[coordinator]`, `[updates]`, `[[master.sessions.profiles]]`, and
`[workflows.NAME.manager]`. In `coordinator.toml`, any unknown key is an error.
[Configuration keys](configuration-keys.md) lists every key of both files with its default,
generated from the code. [config.example.toml](../config.example.toml) shows the worker's
keys with a comment. Editors that read JSON Schema check each file against
[config.schema.json](https://docs.vendetta.sh/schema/config.schema.json) and
[coordinator.schema.json](https://docs.vendetta.sh/schema/coordinator.schema.json). `--config PATH`, before any subcommand, reads another file;
`XDG_CONFIG_HOME` and `XDG_STATE_HOME` move the config and state folders.

## The worker: config.toml

### Shared settings

A worker joined to a coordinator reads two files: the coordinator's shared settings, which
it keeps in `~/.config/vendetta/shared.toml`, and its own `config.toml` over them. A key set
in both takes this worker's value; tables merge key by key, and a list is replaced whole.
`[[placement]]` comes only from the coordinator while joined. [Shared
settings](coordinator.md#shared-settings) says what the coordinator shares and how to change
it; the Shared column of [Configuration keys](configuration-keys.md) says which keys it can.

```sh
vendetta config show              # every value set, and where it comes from
vendetta config show auto_delete  # one key or table, its unset keys' defaults too
```

Each value is marked `default`, `coordinator`, `coordinator, enforced`, or `this worker`.
A new install sets few keys of its own, so what the coordinator shares applies.

### Applying changes

The worker applies the file about a second after you save it:

- A plugin turned on starts, one turned off stops, and one whose table changed restarts.
  A terminal plugin's `keys`, and `[plugins.shortcuts]`, are bound again without a restart.
- A change to `[master]` or `icons` restarts every plugin.
- A new `[plugins.terminal-tmux] socket` or `[person]` restarts the worker; its log says so.
- Everything else applies in place.

A file with an error changes nothing: the worker keeps the last good one, logs why, and
sends you an alert.

```sh
vendetta config check    # validate the file, its plugins' settings, [tui] and its profiles, and shared.toml
vendetta config reload   # apply it now and print what changed
```

A plugin whose own settings are wrong does not start, while the rest of the file applies:
`check` names each one, and each setting a plugin that is on still needs, and fails.

### Tables

Every top-level key and table of `config.toml`. Their keys and defaults:
[Configuration keys](configuration-keys.md#the-worker-configtoml).

<!-- generated: config-tables config.toml -->
| Key or table | What it sets | Guide |
| --- | --- | --- |
| `[auto_delete]` | Deleting stopped conversations from Vendetta after a while. | [Auto-delete](agents.md#auto-delete) |
| `[claude]` | Where targets' Claude login comes from by default. | [Coordinator](coordinator.md#where-each-claude-login-comes-from) |
| `[coordinator]` | The coordinator this worker joined; `vendetta coordinator join` writes it. Without it, the worker works alone. | [Coordinator](coordinator.md) |
| `[deploy]` | Deploy round settings: checkout, hosts, roles, probes, TestFlight, and people updates. `scripts/deploy/` reads it, the worker does not. | [Deploy](deploy.md) |
| `[features]` | Parts that can be turned off. | [Group chats](groups.md#turn-groups-off) |
| `[harnesses]` | How this host launches each harness (`[harnesses.NAME]`). | [Harnesses](configuration.md#harnesses) |
| `[hosts.NAME]` | SSH hosts that run sandboxes. | [Sandboxes](sandboxes.md#on-another-host) |
| `icons` | Glyphs for the chooser and HUD: `auto` checks the installed fonts per glyph, `nerd` or `text` force one. Use `nerd` or `text` when the terminal runs on another host. |  |
| `[instances]` | What people you add see you called. | [People](people.md) |
| `[launch]` | Where launches go: the terminal, and the window for agents outside one. | [Terminals](terminals.md) |
| `[master]` | The Master: how it starts, and session profiles. No Master without `[master.start]`. | [Master](master.md) |
| `[notifications]` | What desktop and ntfy alerts show. | [Notifications](notifications.md) |
| `[owner]` | What agents may do in the owner's place (`[owner]`). |  |
| `[people]` | Limits on each person's sandboxes, and whether they get a Master. | [People](people.md#what-add-makes) |
| `[person]` | Written by the admin into a person's config; do not edit. | [People](people.md) |
| `[[placement]]` | Which harness, with which logins, may start on which place (`[[placement]]`); a joined worker takes its coordinator's instead. | [Placement](configuration.md#placement) |
| `[plugins]` | Turn a plugin on and set it: `enabled`, `command`, and the plugin's own keys. | [Plugins](plugins.md) |
| `[sandboxes]` | Sandbox projects' runtime, image, and limits. | [Sandboxes](sandboxes.md#configuration) |
| `[schedules]` | How many finished one-time schedules the scheduler keeps. | [Schedules](scheduling.md) |
| `[secrets]` | What agents see of your password manager, and what they read without asking. It applies as far as you confirmed it (`vendetta secret confirm`). | [Secrets](secrets.md#in-your-config) |
| `[teams]` | What a manager hears of its team: reminders, held turns, idle members. | [Managers](master.md#managers) |
| `[tui]` | The chooser: start view, layout, preview, profiles, keys. `vendetta tui` reads it, the worker does not. | [Chooser settings](chooser.md#settings) |
| `[updates]` | Release keys this worker trusts besides its own. | [Coordinator](coordinator.md#update-every-host) |
| `[vms]` | The VM folder, its budget, and VMs' default sizes, for VM sandboxes and hosts. | [Hosts](hosts.md#the-vm-folder) |
| `[worker]` | This host as a place agents run: its tags. | [Places](projects.md#places) |
| `[workflows.NAME]` | Installed workflows: where each comes from, where it applies, your text and team settings. | [Workflows](workflows.md) |
<!-- /generated -->

### Agents in your place

Some calls are yours alone: an agent asking for them is refused `owner_only:`. Name those
your agents may make for you:

```toml
[owner]
agents_may = ["workflow_install", "workflow_update", "workflow_remove", "trust_project"]
```

It may name `workflow_install`, `workflow_update`, `workflow_remove`, `workflow_set`,
`trust_project`, and `approve_project_item`; any other name makes the file invalid.
Approvals stay yours whatever it says: permission prompts, secret requests and grants, the
secrets policy, vault settings.

A name applies only once you confirm it: the worker puts a card under **Needs you** in the
Vendetta app and among the chooser's secret requests, with a line per name saying what it lets
agents do, the new ones marked. You can confirm at your terminal too. An agent that
edits the file grants itself nothing.
Removing a name applies at once; put back later, it waits for your confirm again.

```sh
vendetta owner status    # what each name lets agents do, what is in force, what waits for you
vendetta owner confirm   # review agents_may as it stands, and confirm it
```

An agent that changed it at your request can run `vendetta owner confirm` to wait for your
answer on that card.

The same two commands show and confirm changed
[confirmed shared settings](coordinator.md#confirmed-shared-settings) from the coordinator.

Calls `agents_may` does not name are still the owner's, but an agent can ask for one:
`vendetta owner run METHOD '{"arg": 1}'` puts a card in its chat with the method and every
argument. It runs once, as you, only when you allow it there, and what it answers goes back
to the agent; if you decline, it does not run. Approvals (permission prompts, secrets, credentials, sharing) never
run this way. A fleet plugin install waiting for you raises the same card when an agent runs
`vendetta plugin fleet confirm ID`.

Each call an agent makes this way is a line in the worker's log and a note in that agent's
chat. The config file is yours: agents run as you and can write it, which is why nothing in
`[owner]` applies before you confirm it.

### Harnesses

`[harnesses]` and one `[harnesses.ID]` table per harness. Any key can come from the
coordinator ([Shared settings](coordinator.md#shared-settings)); `command`, `args`, and `env`
wait for confirmation on each worker.

<!-- generated: config-keys config.toml [harnesses] -->
| Key | Type | Default | What it sets |
| --- | --- | --- | --- |
| `[harnesses]` | table |  | How this host launches each harness (`[harnesses.NAME]`). |
| `[harnesses] default` | string |  | The harness preselected for new agents; the first that launches without. |
| `[harnesses] restart_stale_when_idle` | boolean | `false` | Restart an agent idle for 10 minutes on an older build of its harness on the one installed now, resuming its conversation. |
| `[harnesses] resume_after_limit` | boolean | `false` | Prompt an agent whose turn ended on its usage limit to continue a minute after the limit resets, once, if it still waits there. |
| `[harnesses.NAME]` | table |  | One harness, by id: the program, arguments, environment, models, and logins this host launches it with. |
| `[harnesses.NAME] args` | list of string |  | Launch arguments, after the harness's own ([Launch arguments](agents.md#launch-arguments)). |
| `[harnesses.NAME] command` | list of string |  | The argv that starts the harness, in place of its own. |
| `[harnesses.NAME] headless` | boolean |  | Start new agents of this harness headless (without a terminal) by default when no placement is named; refused on harnesses that cannot run headless. |
| `[harnesses.NAME] login` | string |  | The login a new agent starts on when its create names none (`claude`, `codex`, `google`, `native`); its source is `logins`'. Unset: the first its harness runs on. |
| `[harnesses.NAME] models` | list of string |  | Models the pickers offer; any other may be typed. |
| `[harnesses.NAME.env.NAME]` | string |  | Environment for the launched process only. |
| `[harnesses.NAME.logins.NAME]` | string |  | Where its agents take each provider's login: `own` or `coordinator`, by provider (`claude`, `codex`, `google`); one left out follows the host's Claude login. |
<!-- /generated -->

An example, with what a manager's new agents run on, a workflow's `[team]` ([Workflows](workflows.md)):

```toml
[harnesses]
default = "claude"

[harnesses.claude]
command = ["claude"]
# headless = true   # start new Claude agents headless (without a terminal) by default; regular (in a terminal) otherwise

[workflows.default.team]
claude = { model = "opus", effort = "medium" }   # what a manager's agents run on
```

What `args` and `env` do to approvals: [Launch arguments](agents.md#launch-arguments).

### Placement

`[[placement]]` rules say which harness, with which logins, may start on which place, and which
computers run a plugin. Without rules every start is allowed. Rules are read in order, and the last
one matching decides.

```toml
[[placement]]
deny = "claude"                 # "claude", ["claude", "omp"], or "*"
on = { os = "macos" }           # absent: every place
reason = "Claude stays off the Mac"

[[placement]]
allow = "claude"                # an exception to the rule above
on = { worker = "studio" }

[[placement]]
deny = "*"
login = { claude = "own" }      # starts taking these logins
on = { tag = "shared" }
```

| Key | Does |
|---|---|
| `deny`, `allow` | The harnesses it applies to |
| `plugins` | The plugins it places: a name, a list, or `"*"` for all that run once. Each rule has exactly one of `deny`, `allow`, and `plugins` |
| `on` | A table, or a list of them of which one matches; absent, every place. A table matches when every key given does: `worker` (a worker's name: its host and its sandboxes), `os` (`linux` or `macos`; a sandbox is `linux`), `tag` (one of `[worker] tags` or a sandbox's tags), `kind` (`host` or `sandbox`) |
| `login` | `{PROVIDER = SOURCE}`: matches a start taking that source for each provider listed, whether it starts on that login or its harness routes it there. A harness that uses none of them never matches |
| `reason` | What a refusal says; else one naming the rule's config |

For plugins, the last rule naming one decides which computers run it; `login` doesn't go with it:

```toml
[[placement]]
plugins = "*"                   # the plugins that run once
on = [{ worker = "studio" }, { os = "linux" }]   # preferred first

[[placement]]
plugins = ["usage", "telegram"]
on = { tag = "server" }
```

A plugin that [runs once](plugins.md#plugins-that-run-once) still runs on one computer, the first in
the list that can. Any other runs on every computer the rule matches, and `"*"` leaves it out. A
computer without a coordinator ignores these rules.

A denied harness can't be picked on that place in the apps or the chooser, and a create
naming it is refused `harness_denied`. A denied login is grayed out on the Login row. A
create naming it with its source is refused `login_denied`. One naming only the provider
(`--login codex`) takes that provider's other source, and is refused when that is denied too; it
never takes another provider's login. One naming no login takes the first allowed there.
`vendetta agent create` prints the login taken under `login`. Resumes and Retry keep the login
they had, and are refused where it is denied. A schedule naming a place is checked when you create or change it; a run that
is denied fails with the refusal. A [project file](project-file.md#placement)'s agents skip
places where their harness is denied. The coordinator doesn't pick a worker that denies its
Master's harness to run the Master. Running agents keep running when a rule changes.

A worker joined to a [coordinator](coordinator.md#placement-rules) applies the coordinator's
rules and ignores its own; `vendetta config check` and the log warn when it has some. No rule opens the
coordinator's own computer: [`[coordinator] agents`](coordinator.md#agents-on-the-coordinators-computer) does.
`vendetta config check` reports a rule without exactly one of `deny`, `allow`, and `plugins`, or an unknown
harness, provider, source, `on` key, or OS.

## The coordinator: coordinator.toml

`vendetta coordinator setup` writes it; [The coordinator's config](coordinator.md#the-coordinators-config)
says how to run and reach it. It takes these keys, and refuses any other section:

<!-- generated: config-keys coordinator.toml -->
| Key | Type | Default | What it sets |
| --- | --- | --- | --- |
| `[coordinator]` | table |  | The coordinator itself: where it listens and how workers reach it. |
| `[coordinator] agents` | boolean | `false` | Whether agents may start on the coordinator's own computer. |
| `[coordinator] listen` | string | `"127.0.0.1:8760"` | Where workers dial, a loopback address: TLS comes from `tailscale serve` or a reverse proxy. |
| `[coordinator] master_worker` | string |  | The worker that runs the Master, by name; the first enrolled when unset. |
| `[coordinator] public_url` | string |  | The URL workers join with, as they reach it. |
| `[coordinator] updates` | string | `"notify"` | `auto` starts a rollout when a release arrives; `notify` waits for you. |
| `[features]` | table |  | Parts that can be turned off. |
| `[features] groups` | boolean | `true` | Group chats: one chat with several agents. |
| `[[placement]]` | list of table |  | The placement rules every joined worker takes instead of its own. |
| `[[placement]] allow` | string or list of string |  | The harnesses it allows, as an exception to an earlier `deny`. |
| `[[placement]] deny` | string or list of string |  | The harnesses it denies: an id, a list of ids, or `"*"` for all. |
| `[[placement]] login.NAME` | `"own"`, `"coordinator"` |  | The logins it applies to: `{PROVIDER = SOURCE}`, each provider's start taking that source; a harness using none of them never matches. |
| `[[placement]] on` | table or list of table |  | The places it applies to, every key given matching, or a list of such tables, one of which matches; absent: every place. For `plugins`, earlier in the list is preferred. |
| `[[placement]] plugins` | string or list of string |  | The plugins it places: a name, a list of names, or `"*"` for all that run once. They run only on the computers `on` names; one that runs once goes to the first of them that can run it. |
| `[[placement]] reason` | string |  | What a refused start says, and why a plugin does not run where the rule keeps it from. |
| `[plugins.NAME]` | table |  | Plugins on the coordinator's computer: the eight the coordinator's process serves itself (`app`, `ntfy`, `claude-proxy`, `git-proxy`, `tools`, `local-secrets`, `webhooks`, `places`), and every other plugin, which runs on the worker of the coordinator's computer. |
| `[[shared]]` | list of table |  | Settings joined workers take under their own config: each entry's `settings` where its `on` selects, a later entry winning per key. |
| `[[shared]] on` | table |  | The workers it applies to, every key given matching; absent, every worker. |
| `[[shared]] on.os` | `"linux"`, `"macos"`, `null` |  | `linux` or `macos`. |
| `[[shared]] on.tag` | string |  | One of a worker's `[worker] tags`. |
| `[[shared]] on.worker` | string |  | A worker by name. |
| `[[shared]] settings` | table |  | Settings in `config.toml`'s shape, the shared keys only. |
<!-- /generated -->

```toml
# ~/.config/vendetta/coordinator.toml
[coordinator]
listen = "127.0.0.1:8760"
public_url = "https://coordinator.example.ts.net"

[plugins.app]
listen = "127.0.0.1:8743"
```
