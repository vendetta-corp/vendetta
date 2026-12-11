# Configuration

All settings live in `~/.config/vendetta/config.toml`. A missing key takes its default, and
an unknown key is an error. [Configuration keys](configuration-keys.md) lists every key with its
default, generated from the code. [config.example.toml](../config.example.toml) shows every key
with a comment. `--config PATH`, before any subcommand, reads another file;
`XDG_CONFIG_HOME` and `XDG_STATE_HOME` move the config and state folders.

## Applying changes

The worker applies the file about a second after you save it:

- A plugin turned on starts, one turned off stops, and one whose table changed restarts.
  A terminal plugin's `keys`, and `[plugins.shortcuts]`, are bound again without a restart.
- A change to `[master]` or `icons` restarts every plugin.
- A new `[plugins.terminal-tmux] socket` or `[person]` restarts the worker; its log says so.
- Everything else applies in place.

A file with an error changes nothing: the worker keeps the last good one, logs why, and
sends you an alert.

```sh
vendetta config check    # parse and validate the file, [tui] and its profiles included
vendetta config reload   # apply it now and print what changed
```

## Tables

| Table | What it sets | Default | Where |
|---|---|---|---|
| `icons` | Glyphs for the chooser and HUD: `auto` checks the installed fonts per glyph, `nerd` or `text` force one. Use `nerd` or `text` when the terminal runs on another host. | `"auto"` | |
| `[tui]` | The chooser: start view, layout, preview, profiles, keys | | [Chooser settings](chooser.md#settings), [keys](chooser.md#keys) |
| `[notifications]` | `label`, `include_title`, `include_reply` for desktop and ntfy alerts | off | [Notifications](notifications.md) |
| `[master]` | The Master: `[master.start]`, session profiles | no Master | [Master](master.md) |
| `[schedules] keep_finished` | Completed one-time schedules kept, 0 to 1000 | `20` | [Schedules](scheduling.md) |
| `[auto_delete]` | Delete stopped conversations after a while: `enabled`, `after`, `projects`, `skip_projects`, `ephemeral_after` | off, `"72h"`, ephemeral `"30m"` | [Auto-delete](agents.md#auto-delete) |
| `[teams] remind_after` | Remind a manager, once, of a member's finished turn, question, or error it has not acted on: `"15m"`, `"1h"`, `"30s"`; `"off"` or `"0"` never | `"15m"` | [Managers](master.md#managers) |
| `[teams] hold_background` | Hold a member's turn that ended with background work still running until its next event replaces it, or this long, before its managers hear of it; `"off"` tells them at once | `"30m"` | [Managers](master.md#what-reaches-you) |
| `[teams] idle_after` | List members idle with nothing to do this long to their managers, once per idle stretch, and mark them on the Overview; `"off"` never | `"2h"` | [Managers](master.md#what-reaches-you) |
| `[harnesses]` | How this host launches each harness | | [below](#harnesses) |
| `[launch]` | `terminal`: where launches with no place to follow go (`tmux` or `kitty`). `window`: the argv that opens a terminal window for agents outside tmux and Kitty, `{cwd}` replaced | `"tmux"`, none | [Terminals](terminals.md) |
| `[plugins.NAME]` | Turn a plugin on and set it | | [Plugins](plugins.md) |
| `[secrets]` | What agents see of your password manager, and what they read without asking | nothing | [Secrets](secrets.md#in-your-config) |
| `[sandboxes]` | Sandbox projects' runtime, image, and limits | `"docker"`, `"2g"` | [Sandboxes](sandboxes.md#configuration) |
| `[hosts.NAME]` | SSH hosts that run sandboxes | none | [Sandboxes](sandboxes.md#on-another-host) |
| `[vms]` | The VM folder, its budget, and VMs' default sizes | | [Hosts](hosts.md#the-vm-folder) |
| `[worker] tags` | This host's tags as a place agents run | `[]` | [Places](projects.md#places) |
| `[coordinator] url` | The coordinator this worker joined; `vendetta coordinator join` writes it | none | [Coordinator](coordinator.md) |
| `[updates] release_keys` | Release keys this worker trusts besides its own | `[]` | [Coordinator](coordinator.md#update-every-host) |
| `[claude] login` | Where targets' Claude login comes from: `auto`, `own`, or `coordinator` | `"auto"` | [Coordinator](coordinator.md#where-each-claude-login-comes-from) |
| `[instances] display_name` | What people you add see you called | your login name | [People](people.md) |
| `[people]` | Limits on each person's sandboxes, and whether they get a Master | | [People](people.md#what-add-makes) |
| `[person]` | Written by the admin into a person's config; do not edit | | |
| `[owner] agents_may` | Owner-only methods agents may call in your place, once you confirm them with `vendetta owner confirm` | `[]` | [below](#agents-in-your-place) |
| `[[placement]]` | Which harness, with which logins, may start on which place | allow all | [below](#placement) |

## Agents in your place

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

A name applies only once you confirm it, at your terminal or on the card in an agent's chat
in the Vendetta app or the chooser, so an agent that edits the file grants itself nothing.
Removing a name applies at once; put back later, it waits for your confirm again.

```sh
vendetta owner status    # what each name lets agents do, what is in force, what waits for you
vendetta owner confirm   # review agents_may as it stands, and confirm it
```

An agent that changed it at your request runs `vendetta owner confirm` too: that puts the
card in its chat, with a line per name saying what it lets agents do, the new ones marked.

Each call an agent makes this way is a line in the worker's log and a note in that agent's
chat. The config file is yours: agents run as you and can write it, which is why nothing in
`[owner]` applies before you confirm it.

## Harnesses

`[harnesses]` and one `[harnesses.ID]` table per harness. Each worker reads its own, so two
hosts may run the same harness through different programs.

| Key | Does | Default |
|---|---|---|
| `default` | The provider preselected for new agents | the first that launches |
| `resume_after_limit` | An agent whose turn ended on its usage limit is prompted to continue a minute after the limit resets, once, if it still waits there | `false` |
| `restart_stale_when_idle` | An agent idle for 10 minutes on an older build of its harness is restarted on the one installed now, resuming its conversation | `false` |
| `[harnesses.ID] command` | The program, then leading arguments | the ID on `PATH` |
| `[harnesses.ID] args`, `env` | Launch arguments and environment | none |
| `[harnesses.ID] models` | Models the pickers offer | the harness's own list |
| `[harnesses.ID] login` | The login a new agent starts on when its create names none: `claude`, `codex`, `google`, or `native` (the harness's own) | the first it runs on |
| `[harnesses.ID] logins` | Where each login comes from, by provider: `own` or `coordinator` | the host's Claude source |
| `[workflows.default.team] ID` | `{model, effort}` for agents a manager starts ([Workflows](workflows.md)) | none |

```toml
[harnesses]
default = "claude"

[harnesses.claude]
command = ["claude"]

[workflows.default.team]
claude = { model = "opus", effort = "medium" }   # what a manager's agents run on
```

What `args` and `env` do to approvals: [Launch arguments](agents.md#launch-arguments).

## Placement

`[[placement]]` rules say which harness, with which logins, may start on which place. Without
rules every start is allowed. Rules are read in order, and the last one matching a start
decides.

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
| `deny`, `allow` | The harnesses it applies to; exactly one of them |
| `on` | The places, every key given matching: `worker` (a worker's name: its host and its sandboxes), `os` (`linux` or `macos`; a sandbox is `linux`), `tag` (one of `[worker] tags` or a sandbox's tags), `kind` (`host` or `sandbox`) |
| `login` | `{PROVIDER = SOURCE}`: matches a start taking that source for each provider listed, whether it starts on that login or its harness routes it there. A harness that uses none of them never matches |
| `reason` | What a refusal says; else one naming the rule's config |

A denied harness can't be picked on that place in the apps or the chooser, and a create
naming it is refused `harness_denied`. A denied login is grayed out on the Login row. A
create naming it is refused `login_denied`; a create naming no login takes the first allowed
one there, and `vendetta agent create` prints it under `login`. Resumes and Retry are checked
the same way. A schedule naming a place is checked when you create or change it; a run that
is denied fails with the refusal. A [project file](project-file.md#placement)'s agents skip
places where their harness is denied. The coordinator doesn't pick a worker that denies its
Master's harness to run the Master. Running agents keep running when a rule changes.

A worker joined to a [coordinator](coordinator.md#placement-rules) applies the coordinator's
rules and ignores its own; `vendetta config check` and the log warn when it has some.
`vendetta config check` reports a rule with both or neither of `deny`/`allow`, or an unknown
harness, provider, source, `on` key, or OS.
