# Configuration keys

<!-- Generated from the config types by `python3 tests/config_docs.py --write`. Do not edit. -->

Every key each config file takes, with its default. A worker reads `config.toml`; a coordinator, `coordinator.toml`; neither takes the other's keys. [Configuration](configuration.md) says how each file applies and links each table's guide. `NAME` in a table stands for any name, as in `[plugins.NAME]`; a table listed as `table` takes keys of its own, which its guide lists.

## The worker: config.toml

Every key the worker's `~/.config/vendetta/config.toml` takes. Shared says whether a coordinator may set it for every worker ([shared settings](coordinator.md#shared-settings)): `yes`; `enforced`, only the coordinator while joined; `some`, a table with shared keys below it; blank, this worker's own.

| Key | Type | Default | Shared | What it sets |
| --- | --- | --- | --- | --- |
| `[auto_delete]` | table |  | yes | Deleting stopped conversations from Vendetta after a while. |
| `[auto_delete] after` | string | `"72h"` | yes | How long a conversation stays after it stopped, as `72h`, `3d`, or `1d12h`. |
| `[auto_delete] enabled` | boolean | `false` | yes | Delete stopped conversations once `after` has passed. |
| `[auto_delete] ephemeral_after` | string | `"30m"` | yes | How long an ephemeral conversation stays idle before it goes, enabled or not. |
| `[auto_delete] projects` | list of string | `[]` | yes | Regexes over project names; empty means every project. |
| `[auto_delete] skip_projects` | list of string | `[]` | yes | Regexes over project names; a match is never auto-deleted. |
| `[claude]` | table |  | some | Where targets' Claude login comes from by default. |
| `[claude] login` | `"own"`, `"coordinator"`, `"auto"` | `"auto"` | yes | `auto`: the coordinator's while joined to one that runs it, else this worker's own; `own` or `coordinator` always. |
| `[coordinator]` | table |  |  | The coordinator this worker joined; `vendetta coordinator join` writes it. Without it, the worker works alone. |
| `[coordinator] url` | string |  |  | The coordinator's address, as `vendetta coordinator join` wrote it. |
| `[harnesses]` | table |  | some | How this host launches each harness (`[harnesses.NAME]`). |
| `[harnesses] default` | string |  | yes | The harness preselected for new agents; the first that launches without. |
| `[harnesses] restart_stale_when_idle` | boolean | `false` | yes | Restart an agent idle for 10 minutes on an older build of its harness on the one installed now, resuming its conversation. |
| `[harnesses] resume_after_limit` | boolean | `false` | yes | Prompt an agent whose turn ended on its usage limit to continue a minute after the limit resets, once, if it still waits there. |
| `[harnesses.NAME]` | table |  | some | One harness, by id: the program, arguments, environment, models, and logins this host launches it with. |
| `[harnesses.NAME] args` | list of string |  |  | Launch arguments, after the harness's own ([Launch arguments](agents.md#launch-arguments)). |
| `[harnesses.NAME] command` | list of string |  |  | The argv that starts the harness, in place of its own. |
| `[harnesses.NAME] login` | string |  | yes | The login a new agent starts on when its create names none (`claude`, `codex`, `google`, `native`); its source is `logins`'. Unset: the first its harness runs on. |
| `[harnesses.NAME] models` | list of string |  | yes | Models the pickers offer; any other may be typed. |
| `[harnesses.NAME.env.NAME]` | string |  |  | Environment for the launched process only. |
| `[harnesses.NAME.logins.NAME]` | string |  | yes | Where its agents take each provider's login: `own` or `coordinator`, by provider (`claude`, `codex`, `google`); one left out follows the host's Claude login. |
| `[hosts.NAME]` | table |  |  | SSH hosts that run sandboxes. |
| `[hosts.NAME] runtime` | string | `"podman"` |  | `docker` or `podman` there. |
| `[hosts.NAME] runtime_path` | string |  |  | The runtime's program there, else found on its `PATH`. |
| `[hosts.NAME] ssh` | string |  |  | The SSH destination: `user@host`, or a host in `ssh_config`. |
| `[hosts.NAME] ssh_config` | string |  |  | An SSH config file read in place of `~/.ssh/config`. |
| `[hosts.NAME] tags` | list of string |  |  | The owner's tags for its sandboxes, which agents select by: the core's, never the provisioner's. |
| `[hosts.NAME] vendetta` | boolean |  |  | The host runs its own Vendetta: its sandboxes are attached to (`vendetta sandbox attach`), linked only, never made or removed here. |
| `[hosts.NAME] vendetta_path` | string |  |  | Its `vendetta` there, else found on its `PATH`. |
| `icons` | `"auto"`, `"nerd"`, `"text"` | `"auto"` | yes | Glyphs for the chooser and HUD: `auto` checks the installed fonts per glyph, `nerd` or `text` force one. Use `nerd` or `text` when the terminal runs on another host. |
| `[instances]` | table |  |  | What people you add see you called. |
| `[instances] display_name` | string |  |  | What other people see this person called; the login name when absent. |
| `[launch]` | table |  | some | Where launches go: the terminal, and the window for agents outside one. |
| `[launch] terminal` | string | `""` | yes | The terminal a launch goes to when nothing says where: `tmux`, or `kitty`; empty for tmux. |
| `[launch] window` | list of string | `[]` |  | The argv that opens a terminal window; the agent command is appended and `{cwd}` is replaced. |
| `[master]` | table |  |  | The Master: how it starts, and session profiles. No Master without `[master.start]`. |
| `[master.sessions]` | table |  |  | Session profiles for the Master's launches. |
| `[[master.sessions.profiles]]` | list of table | `[]` |  | The session capability profiles launches may name (`[[master.sessions.profiles]]`). |
| `[[master.sessions.profiles]] description` | string | `""` |  | What it is for, shown where it is picked. |
| `[[master.sessions.profiles]] model` | string |  |  | The model its agents run; the harness's default when left out. |
| `[[master.sessions.profiles]] name` | string | `""` |  | What a launch names it by; unique among the profiles. |
| `[[master.sessions.profiles]] provider` | string |  |  | The harness its agents run on. |
| `[[master.sessions.profiles]] skills` | list of string |  |  | The skills its agents may use; the harness's own set when left out. |
| `[[master.sessions.profiles]] tools` | list of string |  |  | The tools its agents may use; the harness's own set when left out. |
| `[master.start]` | table |  |  | How the Master starts: its harness's own launcher, given `arguments`, or a `command` of the owner's instead. It runs in Chats, in the Master's folder. |
| `[master.start] arguments` | list of string | `[]` |  | Passed to the harness's launcher, such as `--model`. |
| `[master.start] command` | list of string | `[]` |  | An argv of the owner's own that starts it instead of a harness's. |
| `[master.start] harness` | string |  |  | The harness whose launcher starts it, by id; the default harness without, unless `command` is set. |
| `[notifications]` | table |  | yes | What desktop and ntfy alerts show. |
| `[notifications] include_reply` | boolean | `false` | yes | Finished-turn alerts show the start of the agent's final reply. |
| `[notifications] include_title` | boolean | `false` | yes | Alerts name the agent by its title, which may hold private text. |
| `[notifications] label` | string | `""` |  | A host name shown in each alert; empty for none. |
| `[owner]` | table |  |  | What agents may do in the owner's place (`[owner]`). |
| `[owner] agents_may` | list of string | `[]` |  | Owner-only methods agents may call in the owner's place, once the owner confirms them (`vendetta owner confirm`). |
| `[people]` | table |  |  | Limits on each person's sandboxes, and whether they get a Master. |
| `[people] cpus` | number | `2.0` |  | Each sandbox's CPUs. |
| `[people] master` | boolean | `true` |  | Make each person's Master: an agent in their `master` sandbox project. |
| `[people] memory` | string | `"2g"` |  | Each sandbox's memory, as `podman run --memory` takes it. |
| `[people] pids` | integer | `1024` |  | Each sandbox's processes. |
| `[people] sandboxes` | integer | `5` |  | Sandboxes per person. |
| `[person]` | table |  |  | Written by the admin into a person's config; do not edit. |
| `[person] admin` | string |  |  | The admin's name, whose worker they link to. |
| `[person] links` | string |  |  | Where every worker's link sockets are. |
| `[person] name` | string |  |  | Their name: the admin's registry's. |
| `[person] root` | string |  |  | Their folder, `<admin state>/people/NAME`. |
| `[[placement]]` | list of table | `[]` | enforced | Which harness, with which logins, may start on which place (`[[placement]]`); a joined worker takes its coordinator's instead. |
| `[[placement]] allow` | string or list of string |  | enforced | The harnesses it allows, as an exception to an earlier `deny`. |
| `[[placement]] deny` | string or list of string |  | enforced | The harnesses it denies: an id, a list of ids, or `"*"` for all. |
| `[[placement]] login.NAME` | `"own"`, `"coordinator"` |  | enforced | The logins it applies to: `{PROVIDER = SOURCE}`, each provider's start taking that source; a harness using none of them never matches. |
| `[[placement]] on` | table |  | enforced | The places it applies to, every key given matching; absent: every place. |
| `[[placement]] on.kind` | `"host"`, `"sandbox"`, `null` |  | enforced | A host or a sandbox. |
| `[[placement]] on.os` | `"linux"`, `"macos"`, `null` |  | enforced | The place's own OS (a sandbox is `linux`). |
| `[[placement]] on.tag` | string |  | enforced | One of the place's tags (`[worker] tags`, a sandbox's `[hosts.NAME] tags`). |
| `[[placement]] on.worker` | string |  | enforced | A worker's name: its host and its sandboxes. |
| `[[placement]] reason` | string |  | enforced | What a refused start says. |
| `[plugins.NAME]` | table |  | yes | Turn a plugin on and set it: `enabled`, `command`, and the plugin's own keys. |
| `[sandboxes]` | table |  |  | Sandbox projects' runtime, image, and limits. |
| `[sandboxes] checkouts` | string | `"~/projects"` |  | Where new and cloned sandbox projects are made. |
| `[sandboxes] claude_proxy` | `"socket"`, `"token"` | `"socket"` |  | How sandboxes' Claude reaches the admin's Claude proxy. |
| `[sandboxes] cpus` | number |  |  | Each sandbox's CPUs, when limited. |
| `[sandboxes] image` | string | `"vendetta-sandbox"` |  | The sandbox image's name. |
| `[sandboxes] instructions` | string | `""` |  | What every agent in these sandboxes reads first, as Claude's managed `CLAUDE.md` (`/etc/claude-code`); empty for none. |
| `[sandboxes] max_projects` | integer |  |  | The most sandbox projects, when limited. |
| `[sandboxes] memory` | string | `"2g"` |  | Each sandbox's memory, as `podman run --memory` takes it. |
| `[sandboxes] pids` | integer |  |  | Each sandbox's processes, when limited. |
| `[sandboxes] prefix` | string | `"vendetta-"` |  | What each sandbox container's name starts with. |
| `[sandboxes] registry` | string | `"ghcr.io/vendetta-corp/vendetta-sandbox"` |  | Where CI publishes the image (`:latest`); empty to build locally. |
| `[sandboxes] runtime` | string | `"docker"` |  | The provisioner, `vendetta-provision-NAME`: `docker` or `podman` ship with Vendetta. |
| `[sandboxes] runtime_path` | string |  |  | The runtime's own program, passed to the provisioner. |
| `[schedules]` | table |  | some | How many finished one-time schedules the scheduler keeps. |
| `[schedules] keep_finished` | integer | `20` | yes | Completed one-time schedules kept for browsing; older ones are removed. |
| `[secrets]` | table |  |  | What agents see of your password manager, and what they read without asking. It applies as far as you confirmed it (`vendetta secret confirm`). |
| `[secrets] agent_vaults` | list of string |  |  | Vaults agents see, search, and may ask for: `SCHEME://VAULT` or `SCHEME://*`. None by default. |
| `[secrets] fillers` | list of string |  |  | systemd user units whose processes may call `secret_fill`, such as `brave-mcp.service`; on macOS, launchd job labels. |
| `[secrets] save_vaults` | list of string |  |  | Of those, vaults agents save new items into without asking. |
| `[secrets] yolo` | boolean | `false` |  | Every request granted without asking; still audited, still never shown. |
| `[[secrets.allow]]` | list of table |  |  | Items agents read without asking. |
| `[[secrets.allow]] item` | string |  |  | A password manager item's field: SCHEME://VAULT/ITEM[/FIELD]. |
| `[[secrets.allow]] projects` | list of string |  |  | The projects whose agents read it without asking; every project when left out. |
| `[secrets.approvals.NAME]` | boolean |  |  | Approval cards by messaging platform (`telegram`, `discord`): `false` turns that platform's off. Off in config's or the apps' part, or in the platform's own `secret_approvals`, wins. |
| `[teams]` | table |  | yes | What a manager hears of its team: reminders, held turns, idle members. |
| `[teams] hold_background` | string | `"30m"` | yes | How long a member's turn that ended with background work still running waits for its next event, which replaces it, before its managers hear of it; `off` or `0` tells them at once. |
| `[teams] idle_after` | string | `"2h"` | yes | How long a member idle with nothing to do may stay so before its managers are told, once, and the Overview marks it; `off` or `0` never. |
| `[teams] remind_after` | string | `"15m"` | yes | How long after a team update a manager that has not acted on a member's finished turn, question, or error is reminded of it, once: `15m`, `1h`, `30s`; `off` or `0` never. |
| `[tui]` | table |  | yes | The chooser: start view, layout, preview, profiles, keys. `vendetta tui` reads it, the worker does not. |
| `[updates]` | table |  |  | Release keys this worker trusts besides its own. |
| `[updates] release_keys` | list of string | `[]` |  | The Ed25519 keys (base64) whose releases this worker installs, beside its own (`vendetta release key` on the host that publishes them). |
| `[vms]` | table |  |  | The VM folder, its budget, and VMs' default sizes, for VM sandboxes and hosts. |
| `[vms] budget` | string | `"40G"` |  | The most the folder may hold, allocated. |
| `[vms] ch_remote` | string |  |  | `ch-remote`, when not found on `PATH`. |
| `[vms] cloud_hypervisor` | string |  |  | Programs a micro VM runs, when not found on `PATH`: their paths, `~` the home folder. |
| `[vms] cpus` | integer | `2` |  | Each VM's CPUs. |
| `[vms] dir` | string | `"~/.local/share/vendetta/vms"` |  | The VM folder; `~` is the home folder. |
| `[vms] disk` | string | `"20G"` |  | Each VM's OS disk's most, thin. |
| `[vms] images` | string | `"podman"` |  | The container runtime that builds and pulls the images. |
| `[vms] libvirt` | string | `"qemu:///session"` |  | The libvirt connection VMs run under. |
| `[vms] memory` | string | `"2g"` |  | Each VM's memory, as `2g`. |
| `[vms] min_free` | string | `"30G"` |  | The least its filesystem keeps free. |
| `[vms] passt` | string |  |  | `passt`, when not found on `PATH`. |
| `[worker]` | table |  |  | This host as a place agents run: its tags. |
| `[worker] tags` | list of string | `[]` |  | What a project's agents select this worker by, beside its OS. |
| `[workflows.NAME]` | table |  | yes | Installed workflows: where each comes from, where it applies, your text and team settings. |
| `[workflows.NAME] enabled` | boolean |  | yes | Off keeps it installed, applying nowhere. |
| `[workflows.NAME] order` | integer |  | yes | Lower first among workflows of its scope, then by name. |
| `[workflows.NAME] path` | string |  |  | A local folder, read live. |
| `[workflows.NAME] projects` | list of string |  | yes | The projects it applies in; every project when left out. |
| `[workflows.NAME] ref` | string |  | yes | The tag, branch, or commit of `source` it follows. |
| `[workflows.NAME] roles` | list of `"master"`, `"manager"`, `"member"`, `"agent"` |  | yes | The roles its text reaches; every role it has text for when left out. |
| `[workflows.NAME] skip_projects` | list of string |  | yes | Projects it never applies in. |
| `[workflows.NAME] source` | string |  | yes | The repository, as `vendetta workflow install` took it. |
| `[workflows.NAME.add]` | table |  | yes | The owner's text after the workflow's, by part. |
| `[workflows.NAME.add] agent` | string |  | yes | After its text for agents outside a team. |
| `[workflows.NAME.add] all` | string |  | yes | After the workflow's text for every role. |
| `[workflows.NAME.add] manager` | string |  | yes | After its text for managers. |
| `[workflows.NAME.add] master` | string |  | yes | After its text for the Master. |
| `[workflows.NAME.add] member` | string |  | yes | After its text for team members. |
| `[workflows.NAME.manager]` | table |  | yes | How managers run their teams: only what the worker enforces. |
| `[workflows.NAME.manager] max_members` | integer |  | yes | The most members a manager's team takes from its own creates. |
| `[workflows.NAME.manager] remind_after` | string |  | yes | A member's news unanswered this long reminds its manager (`[teams] remind_after`'s form: `15m`, `2h`, `off`). |
| `[workflows.NAME.manager] sub_managers` | boolean |  | yes | Whether a manager may start sub-managers. |
| `[workflows.NAME.params.NAME]` | boolean or integer or string |  | yes | The owner's values for the workflow's params. |
| `[workflows.NAME.team]` | table |  | yes | Over the workflow's `[team]`, key by key. |
| `[workflows.NAME.team] harness` | string |  | yes | The harness a manager's new agents run on, by id. |
| `[workflows.NAME.team.NAME]` | table |  | yes | A launch's model and effort; one left out takes the harness's own default. |
| `[workflows.NAME.team.NAME] effort` | string |  | yes | The reasoning effort, as the harness names it (`medium`). |
| `[workflows.NAME.team.NAME] model` | string |  | yes | The model, as the harness names it (`opus`). |

## The coordinator: coordinator.toml

Every key the coordinator's `~/.config/vendetta/coordinator.toml` takes.

| Key | Type | Default | What it sets |
| --- | --- | --- | --- |
| `[coordinator]` | table |  | The coordinator itself: where it listens and how workers reach it. |
| `[coordinator] listen` | string | `"127.0.0.1:8760"` | Where workers dial, a loopback address: TLS comes from `tailscale serve` or a reverse proxy. |
| `[coordinator] master_worker` | string |  | The worker that runs the Master, by name; the first enrolled when unset. |
| `[coordinator] public_url` | string |  | The URL workers join with, as they reach it. |
| `[coordinator] updates` | string | `"notify"` | `auto` starts a rollout when a release arrives; `notify` waits for you. |
| `[[placement]]` | list of table |  | The placement rules every joined worker takes instead of its own. |
| `[[placement]] allow` | string or list of string |  | The harnesses it allows, as an exception to an earlier `deny`. |
| `[[placement]] deny` | string or list of string |  | The harnesses it denies: an id, a list of ids, or `"*"` for all. |
| `[[placement]] login.NAME` | `"own"`, `"coordinator"` |  | The logins it applies to: `{PROVIDER = SOURCE}`, each provider's start taking that source; a harness using none of them never matches. |
| `[[placement]] on` | table |  | The places it applies to, every key given matching; absent: every place. |
| `[[placement]] on.kind` | `"host"`, `"sandbox"`, `null` |  | A host or a sandbox. |
| `[[placement]] on.os` | `"linux"`, `"macos"`, `null` |  | The place's own OS (a sandbox is `linux`). |
| `[[placement]] on.tag` | string |  | One of the place's tags (`[worker] tags`, a sandbox's `[hosts.NAME] tags`). |
| `[[placement]] on.worker` | string |  | A worker's name: its host and its sandboxes. |
| `[[placement]] reason` | string |  | What a refused start says. |
| `[plugins.NAME]` | table |  | The plugins the coordinator runs, each `enabled` and its own keys. NAME is one of `app`, `ntfy`, `claude-proxy`, `git-proxy`, `tools`, `webhooks`. |
| `[[shared]]` | list of table |  | Settings joined workers take under their own config: each entry's `settings` where its `on` selects, a later entry winning per key. |
| `[[shared]] on` | table |  | The workers it applies to, every key given matching; absent, every worker. |
| `[[shared]] on.os` | `"linux"`, `"macos"`, `null` |  | `linux` or `macos`. |
| `[[shared]] on.tag` | string |  | One of a worker's `[worker] tags`. |
| `[[shared]] on.worker` | string |  | A worker by name. |
| `[[shared]] settings` | table |  | Settings in `config.toml`'s shape, the shared keys only. |
