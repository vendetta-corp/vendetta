# Configuration keys

<!-- Generated from the config types by `python3 tests/config_docs.py --write`. Do not edit. -->

Every key each config file takes, with its default. A worker reads `config.toml`; a coordinator, `coordinator.toml`; neither takes the other's keys. [Configuration](configuration.md) says how each file applies and links each table's guide. `NAME` in a table stands for any name, as in `[plugins.NAME]`; a table listed as `table` takes keys of its own, which its guide lists.

## The worker: config.toml

Every key the worker's `~/.config/vendetta/config.toml` takes. Shared says how a coordinator may set it for joined workers ([shared settings](coordinator.md#shared-settings)): `yes`, applies at once; `confirm`, applies once you confirm it on that worker; `enforced`, only the coordinator's while joined; `some`, a table with both at-once and confirmed keys below it; blank, local to each worker.

| Key | Type | Default | Shared | What it sets |
| --- | --- | --- | --- | --- |
| `[auto_delete]` | table |  | yes | Deleting stopped conversations from Vendetta after a while. |
| `[auto_delete] after` | string | `"72h"` | yes | How long a conversation stays after it stopped, as `72h`, `3d`, or `1d12h`. |
| `[auto_delete] enabled` | boolean | `false` | yes | Delete stopped conversations once `after` has passed. |
| `[auto_delete] ephemeral_after` | string | `"30m"` | yes | How long an ephemeral conversation stays idle before it goes, enabled or not. |
| `[auto_delete] projects` | list of string | `[]` | yes | Regexes over project names; empty means every project. |
| `[auto_delete] skip_projects` | list of string | `[]` | yes | Regexes over project names; a match is never auto-deleted. |
| `[claude]` | table |  | some | Where targets' Claude login comes from by default. |
| `[claude] login` | `"own"`, `"coordinator"`, `"auto"` | `"auto"` | yes | `auto`: the coordinator's while joined to one that runs it, else this worker's own, which its own agents also take where the coordinator has no such login; `own` or `coordinator` always. |
| `[coordinator]` | table |  |  | The coordinator this worker joined; `vendetta coordinator join` writes it. Without it, the worker works alone. |
| `[coordinator] url` | string |  |  | The coordinator's address, as `vendetta coordinator join` wrote it. |
| `[deploy]` | table |  | confirm | Deploy round settings: checkout, hosts, roles, probes, TestFlight, and people updates. `scripts/deploy/` reads it, the worker does not. |
| `[features]` | table |  | confirm | Parts that can be turned off. |
| `[features] groups` | boolean | `true` | confirm | Group chats: one chat with several agents. |
| `[harnesses]` | table |  | some | How this host launches each harness (`[harnesses.NAME]`). |
| `[harnesses] default` | string |  | yes | The harness preselected for new agents; the first that launches without. |
| `[harnesses] restart_stale_when_idle` | boolean | `false` | yes | Restart an agent idle for 10 minutes on an older build of its harness on the one installed now, resuming its conversation. |
| `[harnesses] resume_after_limit` | boolean | `false` | yes | Prompt an agent whose turn ended on its usage limit to continue a minute after the limit resets, once, if it still waits there. |
| `[harnesses.NAME]` | table |  | some | One harness, by id: the program, arguments, environment, models, and logins this host launches it with. |
| `[harnesses.NAME] args` | list of string |  | confirm | Launch arguments, after the harness's own ([Launch arguments](agents.md#launch-arguments)). |
| `[harnesses.NAME] command` | list of string |  | confirm | The argv that starts the harness, in place of its own. |
| `[harnesses.NAME] headless` | boolean |  | yes | Start new agents of this harness headless (without a terminal) by default when no placement is named; refused on harnesses that cannot run headless. |
| `[harnesses.NAME] login` | string |  | yes | The login a new agent starts on when its create names none (`claude`, `codex`, `google`, `native`); its source is `logins`'. Unset: the first its harness runs on. |
| `[harnesses.NAME] models` | list of string |  | yes | Models the pickers offer; any other may be typed. |
| `[harnesses.NAME.env.NAME]` | string |  | confirm | Environment for the launched process only. |
| `[harnesses.NAME.logins.NAME]` | string |  | yes | Where its agents take each provider's login: `own` or `coordinator`, by provider (`claude`, `codex`, `google`); one left out follows the host's Claude login. |
| `[hosts.NAME]` | table |  | confirm | SSH hosts that run sandboxes. |
| `[hosts.NAME] runtime` | string | `"podman"` | confirm | `docker` or `podman` there. |
| `[hosts.NAME] runtime_path` | string |  | confirm | The runtime's program there, else found on its `PATH`. |
| `[hosts.NAME] ssh` | string |  | confirm | The SSH destination: `user@host`, or a host in `ssh_config`. |
| `[hosts.NAME] ssh_config` | string |  | confirm | An SSH config file read in place of `~/.ssh/config`. |
| `[hosts.NAME] tags` | list of string |  | confirm | The owner's tags for its sandboxes, which agents select by: the core's, never the provisioner's. |
| `[hosts.NAME] vendetta` | boolean |  | confirm | The host runs its own Vendetta: its sandboxes are attached to (`vendetta sandbox attach`), linked only, never made or removed here. |
| `[hosts.NAME] vendetta_path` | string |  | confirm | Its `vendetta` there, else found on its `PATH`. |
| `icons` | `"auto"`, `"nerd"`, `"text"` | `"auto"` | yes | Glyphs for the chooser and HUD: `auto` checks the installed fonts per glyph, `nerd` or `text` force one. Use `nerd` or `text` when the terminal runs on another host. |
| `[instances]` | table |  | confirm | What people you add see you called. |
| `[instances] display_name` | string |  | confirm | What other people see this person called; the login name when absent. |
| `[launch]` | table |  | some | Where launches go: the terminal, and the window for agents outside one. |
| `[launch] terminal` | string | `""` | yes | The terminal a launch goes to when nothing says where: `tmux`, or `kitty`; empty for tmux. |
| `[launch] window` | list of string | `[]` | confirm | The argv that opens a terminal window; the agent command is appended and `{cwd}` is replaced. |
| `[master]` | table |  | confirm | The Master: how it starts, and session profiles. No Master without `[master.start]`. |
| `[master.sessions]` | table |  | confirm | Session profiles for the Master's launches. |
| `[[master.sessions.profiles]]` | list of table | `[]` | confirm | The session capability profiles launches may name (`[[master.sessions.profiles]]`). |
| `[[master.sessions.profiles]] description` | string | `""` | confirm | What it is for, shown where it is picked. |
| `[[master.sessions.profiles]] model` | string |  | confirm | The model its agents run; the harness's default when left out. |
| `[[master.sessions.profiles]] name` | string | `""` | confirm | What a launch names it by; unique among the profiles. |
| `[[master.sessions.profiles]] provider` | string |  | confirm | The harness its agents run on. |
| `[[master.sessions.profiles]] skills` | list of string |  | confirm | The skills its agents may use; the harness's own set when left out. |
| `[[master.sessions.profiles]] tools` | list of string |  | confirm | The tools its agents may use; the harness's own set when left out. |
| `[master.start]` | table |  | confirm | How the Master starts: its harness's own launcher, given `arguments`, or a `command` of the owner's instead. It runs in Chats, in the Master's folder. |
| `[master.start] arguments` | list of string | `[]` | confirm | Passed to the harness's launcher, such as `--model`. |
| `[master.start] command` | list of string | `[]` | confirm | An argv of the owner's own that starts it instead of a harness's. |
| `[master.start] harness` | string |  | confirm | The harness whose launcher starts it, by id; the default harness without, unless `command` is set. |
| `[notifications]` | table |  | yes | What desktop and ntfy alerts show. |
| `[notifications] include_reply` | boolean | `false` | yes | Finished-turn alerts show the start of the agent's final reply. |
| `[notifications] include_title` | boolean | `false` | yes | Alerts name the agent by its title, which may hold private text. |
| `[notifications] label` | string | `""` | confirm | A host name shown in each alert; empty for none. |
| `[owner]` | table |  | confirm | What agents may do in the owner's place (`[owner]`). |
| `[owner] agents_may` | list of string | `[]` | confirm | Owner-only methods agents may call in the owner's place, once the owner confirms them (`vendetta owner confirm`). |
| `[people]` | table |  | confirm | Limits on each person's sandboxes, and whether they get a Master. |
| `[people] cpus` | number | `2.0` | confirm | Each sandbox's CPUs. |
| `[people] master` | boolean | `true` | confirm | Make each person's Master: an agent in their `master` sandbox project. |
| `[people] memory` | string | `"2g"` | confirm | Each sandbox's memory, as `podman run --memory` takes it. |
| `[people] pids` | integer | `1024` | confirm | Each sandbox's processes. |
| `[people] sandboxes` | integer | `5` | confirm | Sandboxes per person. |
| `[person]` | table |  |  | Written by the admin into a person's config; do not edit. |
| `[person] admin` | string |  |  | The admin's name, whose worker they link to. |
| `[person] links` | string |  |  | Where every worker's link sockets are. |
| `[person] name` | string |  |  | Their name: the admin's registry's. |
| `[person] root` | string |  |  | Their folder, `<admin state>/people/NAME`. |
| `[[placement]]` | list of table | `[]` | enforced | Which harness, with which logins, may start on which place (`[[placement]]`); a joined worker takes its coordinator's instead. |
| `[[placement]] allow` | string or list of string |  |  | The harnesses it allows, as an exception to an earlier `deny`. |
| `[[placement]] deny` | string or list of string |  |  | The harnesses it denies: an id, a list of ids, or `"*"` for all. |
| `[[placement]] login.NAME` | `"own"`, `"coordinator"` |  |  | The logins it applies to: `{PROVIDER = SOURCE}`, each provider's start taking that source; a harness using none of them never matches. |
| `[[placement]] on` | table or list of table |  |  | The places it applies to, every key given matching, or a list of such tables, one of which matches; absent: every place. For `plugins`, earlier in the list is preferred. |
| `[[placement]] plugins` | string or list of string |  |  | The plugins it places: a name, a list of names, or `"*"` for all that run once. They run only on the computers `on` names; one that runs once goes to the first of them that can run it. |
| `[[placement]] reason` | string |  |  | What a refused start says, and why a plugin does not run where the rule keeps it from. |
| `[plugins]` | table |  | some | Turn a plugin on and set it: `enabled`, `command`, and the plugin's own keys. |
| `[plugins.NAME]` | table |  | some | A `[plugins.NAME]` table: what the worker reads of it, and the manifest of a plugin Vendetta does not ship. The plugin's own keys are its settings. |
| `[plugins.NAME] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.NAME] commit` | string |  | yes | The full commit (40 hex digits) its install is pinned to, which every worker installs: set when you confirm an install for all your workers. None for Vendetta's own, built at the core's commit. |
| `[plugins.NAME] delivers_alerts` | boolean | `false` | confirm | Manifest: it delivers alerts, so `vendetta notify test` fails while it is enabled and not running. |
| `[plugins.NAME] draws_pictures` | boolean | `false` | confirm | Manifest: it draws conversations' pictures (a role). |
| `[plugins.NAME] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.NAME] exposes` | boolean | `false` | confirm | Manifest: it exposes the worker's services on a network (a role). |
| `[plugins.NAME] harness` | boolean | `false` | confirm | Manifest: it serves a harness. |
| `[plugins.NAME] host_only` | boolean | `false` | confirm | Manifest, for a plugin Vendetta does not ship: it works on this host's terminals or desktop, or serves you alone; a person's Vendetta refuses it. |
| `[plugins.NAME] live_keys` | boolean | `false` | confirm | Manifest: it reads its `keys` table again itself when it changes, so a change to them alone does not restart it. |
| `[plugins.NAME] proxies` | boolean | `false` | confirm | Manifest: it proxies Claude for sandboxes and instances (a role). |
| `[plugins.NAME] proxies_git` | boolean | `false` | confirm | Manifest: it proxies git for sandboxes and instances (a role). |
| `[plugins.NAME] runs` | `"once"`, `"every"`, `"local"` | `"local"` | confirm | Manifest, for a plugin Vendetta does not ship: where it runs in a fleet (`once`, on the one computer the coordinator granted it; `every`; or `local`). |
| `[plugins.NAME] serves_apps` | boolean | `false` | confirm | Manifest: it serves the apps (a role). |
| `[plugins.NAME] shares_tools` | boolean | `false` | confirm | Manifest: it shares skills and MCP tools (a role). |
| `[plugins.NAME] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.NAME] state` | list of string | `[]` | confirm | Manifest: with `runs = "once"`, the files it keeps in `VENDETTA_PLUGIN_STATE` that go along when it moves to another computer. |
| `[[plugins.NAME.commands]]` | list of table |  | confirm | Manifest: the `vendetta` commands it registers. |
| `[[plugins.NAME.commands]] args` | list of string | `[]` | confirm | Fixed arguments after the plugin's own argv. |
| `[[plugins.NAME.commands]] description` | string |  | confirm | Its one-line description in `vendetta --help`. |
| `[[plugins.NAME.commands]] name` | string |  | confirm | The command, `vendetta NAME`. |
| `[plugins.app]` | table |  | some | The iPhone and web apps' endpoint: your agents and their chats, pages, and calls on your devices. |
| `[plugins.app] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.app] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.app] listen` | string | `"127.0.0.1:8743"` | confirm | Where the endpoint listens, a loopback address; Tailscale or a reverse proxy carries it to your devices. |
| `[plugins.app] public_url` | string |  | confirm | The private `wss://` URL your devices connect to, shown when pairing. |
| `[plugins.app] secret_approvals` | boolean | `true` | yes | Secret requests' approval cards show here; the apps' policy can turn them off too. |
| `[plugins.app] settle_after` | string | `"7d"` | confirm | How long a chat sits idle before it settles on its own, as `7d`, `72h` or `1d12h`; `off` settles only what the owner settles or what finishes. |
| `[plugins.app] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.app] web_address` | string |  | yes | The `https://` address of the web app (`vendetta-web`). Its page may use this endpoint, as may one open at `http://127.0.0.1:8742`; other addresses' pages are refused. Links to chats, pages, and changes, and those that pair a browser, open there. |
| `[plugins.app.apns]` | table |  | confirm | Push notifications to the iPhone app through Apple; off unless set. |
| `[plugins.app.apns] key_id` | string |  | confirm | The APNs key's ID, 10 characters. |
| `[plugins.app.apns] preview` | boolean | `true` | confirm | Include a short message preview; otherwise only the chat and what happened. |
| `[plugins.app.apns] team_id` | string |  | confirm | Your Apple Developer team ID, 10 characters. |
| `[plugins.app.apns] topics` | list of string |  | confirm | The apps' bundle identifiers. A device pushes under the one it registered from; a device that did not say gets the first. |
| `[plugins.app.apns.key]` | table |  | confirm | The APNs `.p8` key, in PEM form: from the environment, a command, or the password manager. |
| `[plugins.app.idle_timeout]` | table |  | some | When the worker stops idle managed agents bound to the app's chats. |
| `[plugins.app.idle_timeout] enabled` | boolean | `true` | yes | Stop managed agents bound to these chats after they sit idle, with no question or approval open. |
| `[plugins.app.idle_timeout] timeout_secs` | integer | `21600` | yes | How long without activity, in seconds, before such an agent is stopped. |
| `[plugins.app.narration]` | table |  | some | How replies are read aloud in the app's voice. |
| `[plugins.app.narration.rewrite]` | table |  | some | A small model that first turns each reply into something made for listening; replies are read as they are when unset. |
| `[plugins.app.narration.rewrite] command` | list of string | `[]` | confirm | A command that rewrites instead of a harness: it reads the instructions and the reply on its input and prints the rewritten text. |
| `[plugins.app.narration.rewrite] effort` | string | `"low"` | yes | Reasoning effort for the harness: `minimal`, `low`, `medium`, or `high`. |
| `[plugins.app.narration.rewrite] model` | string |  | yes | The model the harness rewrites with; its own default when unset. |
| `[plugins.app.narration.rewrite] provider` | string |  | yes | The harness that rewrites, by id, such as `claude`; the default harness when neither it nor `command` is set. |
| `[plugins.app.narration.rewrite] timeout_seconds` | integer | `30` | yes | The longest one rewrite may take, in seconds: 5 to 120. |
| `[plugins.app.progress]` | table |  | some | What a running turn's progress shows; each device shows or hides it. |
| `[plugins.app.progress] commentary` | boolean | `true` | yes | Show the agent's commentary between tool calls. |
| `[plugins.app.progress] reasoning` | boolean | `true` | yes | Show the agent's thinking; always on in the app. |
| `[plugins.app.progress] separate_responses` | boolean | `true` | yes | Show each response as its own message; always on in the app. |
| `[plugins.app.progress] tool_calls` | boolean | `true` | yes | Show one line per tool call; always on in the app. |
| `[plugins.app.voice]` | table |  | some | Voice notes' longest, and the services that hold voice calls. |
| `[plugins.app.voice] brain` | string |  | yes | The service that answers in a call. |
| `[plugins.app.voice] max_minutes` | integer | `60` | yes | The longest call, in minutes: 1 to 120. |
| `[plugins.app.voice] max_seconds` | integer | `900` | yes | The longest voice note, or all of one send's voice notes together, in seconds: 60 to 1800. The app stops recording there. |
| `[plugins.app.voice] provider` | string |  | yes | The service that holds a call's voice; with `brain`, it turns calls on. |
| `[plugins.app.web_push]` | table |  | some | Web Push to browsers that subscribe from their Settings. |
| `[plugins.app.web_push] enabled` | boolean | `true` | confirm | Send Web Push to browsers that subscribe. |
| `[plugins.app.web_push] preview` | boolean | `true` | yes | Include a short message preview; otherwise only the chat and what happened. |
| `[plugins.app.web_push] subject` | string |  | confirm | The contact push services may use, a `mailto:` or `https://` URL; the app's public address when unset. |
| `[plugins.apps]` | table |  | some | The marketplace of apps agents fill in instead of writing a page, and the Apps screen. |
| `[plugins.apps] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.apps] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.apps] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[[plugins.apps.sources]]` | list of table | `[]` | confirm | Sources of apps besides the official one and your own. |
| `[[plugins.apps.sources]] name` | string |  | confirm | The source's name: a lowercase letter, then lowercase letters, digits, and dashes, at most 19 characters; never `vendetta` or `local`. |
| `[[plugins.apps.sources]] review` | boolean | `false` | confirm | Each of the source's apps waits for your Allow before agents use it. |
| `[[plugins.apps.sources]] url` | string |  | confirm | The https URL of the source's index. |
| `[plugins.claude-proxy]` | table |  | some | Your Claude login, and your Codex and Antigravity logins, for your sandboxes and people's, the tokens kept on your side. |
| `[plugins.claude-proxy] agy` | string |  | confirm | Your agy, run as `agy usage --json` to refresh the login; by default `agy` on `PATH`, else `~/.local/bin/agy`. |
| `[plugins.claude-proxy] agy_auth` | string |  | confirm | Your Antigravity login: `keyring`, or agy's token file. By default the keyring when `secret-tool` is on `PATH`, falling back to `~/.gemini/antigravity-cli/antigravity-oauth-token`. |
| `[plugins.claude-proxy] agy_upstream` | string | `"https://daily-cloudcode-pa.googleapis.com"` | confirm | Cloud Code's address, for Antigravity; `http://` only to loopback, for tests. |
| `[plugins.claude-proxy] agy_userinfo_upstream` | string | `"https://www.googleapis.com"` | confirm | Google's user info address, for Antigravity; `http://` only to loopback, for tests. |
| `[plugins.claude-proxy] claude` | string |  | confirm | Your Claude, run as one minimal `claude -p` request to refresh the login; by default `claude` on `PATH`, else `~/.local/bin/claude`. |
| `[plugins.claude-proxy] codex` | string |  | confirm | Your Codex, run as `codex app-server` to refresh the login; by default `codex` on `PATH`. |
| `[plugins.claude-proxy] codex_auth` | string | `"~/.codex/auth.json"` | confirm | Your Codex login. |
| `[plugins.claude-proxy] codex_upstream` | string | `"https://chatgpt.com"` | confirm | ChatGPT's address, for Codex; `http://` only to loopback, for tests. |
| `[plugins.claude-proxy] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.claude-proxy] credentials` | string | `"~/.claude/.credentials.json"` | confirm | Your Claude's credentials file, which holds the login; by default, on a Mac, the login keychain too, where Claude signed in at the desktop keeps it. |
| `[plugins.claude-proxy] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.claude-proxy] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.claude-proxy] upstream` | string | `"https://api.anthropic.com"` | confirm | The Claude API's address; `http://` only to loopback, for tests. |
| `[plugins.dashboard]` | table |  | some | The apps' Overview: your agents in lanes by what they need, with filters and notices. |
| `[plugins.dashboard] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.dashboard] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.dashboard] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.desktop-alerts]` | table |  | some | Alerts as desktop notifications when an agent finishes, asks a question, or waits for an approval. |
| `[plugins.desktop-alerts] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.desktop-alerts] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.desktop-alerts] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.dictation]` | table |  | some | Push-to-talk dictation: a shortcut records you, and the transcript goes to the agent in the window you were in, or is pasted. |
| `[plugins.dictation] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.dictation] delivery` | `"agent"`, `"paste"` | `"agent"` | yes | Where a transcript goes: `agent` submits it to the agent in the window you were in, pasting it where there is none; `paste` always pastes. |
| `[plugins.dictation] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.dictation] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.dictation.frontend]` | table |  | confirm | The desktop frontend each dictation starts, which shows it and pastes. |
| `[plugins.dictation.frontend] allow_multiline_paste` | boolean | `false` | confirm | Paste a transcript of several lines; otherwise it stays on the clipboard. |
| `[plugins.dictation.frontend] blocked_window_classes` | list of string | `[]` | confirm | Hyprland window classes, matched case-insensitively, that never get a paste. |
| `[plugins.dictation.frontend] command` | list of string |  | confirm | The frontend's program and arguments, such as `["vendetta-dictation-hyprland"]`; never a shell line. |
| `[plugins.dictation.frontend] command_timeout_ms` | integer | `2000` | confirm | How long `hyprctl` and `wl-copy` may take before they are stopped, in milliseconds, 100 to 10000. |
| `[plugins.dictation.frontend] hyprctl_command` | string | `"hyprctl"` | confirm | The `hyprctl` program to run. |
| `[plugins.dictation.frontend] paste_delay_ms` | integer | `20` | confirm | How long to wait after copying before pasting, in milliseconds, up to 1000. |
| `[plugins.dictation.frontend] paste_key` | string | `"V"` | confirm | The paste shortcut's key. |
| `[plugins.dictation.frontend] paste_modifiers` | string | `"CTRL"` | confirm | The paste shortcut's modifiers in most windows. |
| `[plugins.dictation.frontend] require_same_window` | boolean | `true` | confirm | Paste only into the window that had focus when recording began. |
| `[plugins.dictation.frontend] terminal_paste_modifiers` | string | `"CTRL SHIFT"` | confirm | The paste shortcut's modifiers in a terminal, which reads Ctrl+V itself. |
| `[plugins.dictation.frontend] terminal_window_classes` | list of string | `["kitty", "Alacritty", "foot", "footclient", "org.wezfurlong.wezterm", "com.mitchellh.ghostty", "org.gnome.Ptyxis", "org.gnome.Console", "org.gnome.Terminal", "gnome-terminal-server", "org.kde.konsole", "konsole", "xterm", "XTerm", "URxvt", "st-256color", "com.gexperts.Tilix", "terminator", "Rio"]` | confirm | Hyprland window classes, matched case-insensitively, that are terminals; replaces the built-in list of common terminals. |
| `[plugins.dictation.frontend] wl_copy_command` | string | `"wl-copy"` | confirm | The `wl-copy` program to run. |
| `[plugins.dictation.recording]` | table |  | some | The microphone, and how long one recording may run. |
| `[plugins.dictation.recording] device` | string |  | confirm | A microphone ID or name from `vendetta-dictation devices`; the default input otherwise. |
| `[plugins.dictation.recording] max_seconds` | integer | `1800` | yes | At this length the recording stops and is transcribed, up to 7200. |
| `[plugins.diff]` | table |  | some | Changes: each agent's committed work as diffs you read and comment on in the apps. |
| `[plugins.diff] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.diff] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.diff] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.discord]` | table |  | some | A Discord channel for each conversation, with status cards, through your own bot. |
| `[plugins.discord] category_id` | string |  | confirm | The ID of a private category, open only to you and the bot, whose permissions each project's category copies, a quoted decimal string. |
| `[plugins.discord] channel_id` | string |  | confirm | The ID of the control text channel in that category, a quoted decimal string. |
| `[plugins.discord] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.discord] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.discord] guild_id` | string |  | confirm | The ID of the Discord server (guild) the bot works in, a quoted decimal string. |
| `[plugins.discord] owner_id` | string |  | confirm | Your Discord user ID, a quoted decimal string: only your messages reach agents. |
| `[plugins.discord] secret_approvals` | boolean | `true` | yes | Secret requests' approval cards show here; the apps' policy can turn them off too. |
| `[plugins.discord] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.discord.idle_timeout]` | table |  | some | Accepted and checked, but Discord-bound agents never stop idle: only Telegram- and app-bound ones do. |
| `[plugins.discord.idle_timeout] enabled` | boolean | `true` | yes | Stop managed agents bound to these chats after they sit idle, with no question or approval open. |
| `[plugins.discord.idle_timeout] timeout_secs` | integer | `21600` | yes | How long without activity, in seconds, before such an agent is stopped. |
| `[plugins.discord.progress]` | table |  | some | What agents' progress messages show. |
| `[plugins.discord.progress] commentary` | boolean | `true` | yes | The agent's commentary between tool calls. |
| `[plugins.discord.progress] reasoning` | boolean | `true` | yes | The reasoning the provider records, which may hold sensitive context. |
| `[plugins.discord.progress] separate_responses` | boolean | `false` | yes | Show each of the agent's responses as a message of its own, as the provider's own interface does. |
| `[plugins.discord.progress] tool_calls` | boolean | `false` | yes | One line per tool call, as a terminal agent shows it: the tool and a short summary of its input. Tool output never appears. Off by default. |
| `[plugins.discord.token]` | table |  | confirm | The bot's token: from an environment variable, a command, or the password manager. |
| `[plugins.discord.voice]` | table |  | some | Your voice notes. |
| `[plugins.discord.voice] max_seconds` | integer | `900` | yes | The most of one voice note, or of all a send's voice together, that is transcribed, in seconds, 60 to 1800. Apps stop recording there; a longer note is cut. |
| `[plugins.forges]` | table |  | some | Issues and pull requests from GitHub, GitLab, and Forgejo for your projects' repositories. |
| `[plugins.forges] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.forges] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.forges] fake` | boolean | `false` | confirm | Sample items on a made-up host, for trying the page and for tests. |
| `[plugins.forges] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[[plugins.forges.hosts]]` | list of table |  | confirm | The forges to read, one table each. |
| `[[plugins.forges.hosts]] api` | string |  | confirm | The API's base URL, when not the forge's usual one for the host. |
| `[[plugins.forges.hosts]] host` | string |  | confirm | The forge's host name: `github.com` for GitHub and `gitlab.com` for GitLab when unset; a Forgejo host must name it. |
| `[[plugins.forges.hosts]] kind` | `"github"`, `"gitlab"`, `"forgejo"` |  | confirm | Which forge the host runs: `github`, `gitlab`, or `forgejo`. |
| `[[plugins.forges.hosts]] repos` | list of string | `[]` | confirm | Repositories, as `OWNER/REPO`, to list besides those your projects' remotes name. |
| `[[plugins.forges.hosts]] token` | table |  | confirm | The token to read the forge with; for GitHub, your GitHub connection when unset. Required for GitLab and Forgejo. |
| `[plugins.git-proxy]` | table |  | some | Your git login for your sandboxes and people's: clone, fetch, and push to the hosts you name, the token kept on your side. |
| `[plugins.git-proxy] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.git-proxy] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.git-proxy] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.git-proxy.hosts.NAME]` | table |  | confirm | The git hosts served, each under its lowercase host name (`[plugins.git-proxy.hosts."github.com"]`); none by default. |
| `[plugins.git-proxy.hosts.NAME] push` | boolean | `true` | confirm | Whether pushes go through; clone and fetch always do. |
| `[plugins.git-proxy.hosts.NAME] upstream` | string |  | confirm | For tests only: `http://` to a loopback address instead of `https://HOST`. |
| `[plugins.git-proxy.hosts.NAME] username` | string |  | confirm | The account the token belongs to, sent with it. |
| `[plugins.git-proxy.hosts.NAME.env.NAME]` | string |  | confirm | Environment variables set for the token command, over the plugin's own. |
| `[plugins.git-proxy.hosts.NAME.token]` | table |  | confirm | Where the token comes from: `{ command = [...] }`, `{ env = "..." }`, or `{ secret = "pass://Vault/Item" }`. |
| `[plugins.github]` | table |  | some | Your own GitHub account: your repositories for new projects, and GitHub git for you and your sandboxes from your token. |
| `[plugins.github] api` | string |  | confirm | For tests only: a stand-in for the GitHub API, on loopback. |
| `[plugins.github] client_id` | string |  | confirm | The client ID of the GitHub OAuth App you sign in through; it is public, as device sign-in needs no secret. GitHub cannot be connected while it is unset. |
| `[plugins.github] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.github] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.github] git` | string |  | confirm | For tests only: a stand-in for GitHub's git server, on loopback. |
| `[plugins.github] host` | string | `"github.com"` | confirm | The GitHub to connect: `github.com`, or a GitHub Enterprise Server's host name. |
| `[plugins.github] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.github] web` | string |  | confirm | For tests only: a stand-in for the GitHub website, on loopback. |
| `[plugins.harness-agy]` | table |  | some | Antigravity CLI's agents and their state, from its plugin's hooks. |
| `[plugins.harness-agy] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.harness-agy] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.harness-agy] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.harness-claude]` | table |  | some | Claude Code's agents: their transcripts, usage and limits, launches, and the Mod's helper. |
| `[plugins.harness-claude] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.harness-claude] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.harness-claude] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.harness-codex]` | table |  | some | Codex's agents: their state, conversations, usage, and launches. |
| `[plugins.harness-codex] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.harness-codex] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.harness-codex] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.harness-omp]` | table |  | some | omp's agents: launched, resumed, their transcripts read, and their questions and images answered. |
| `[plugins.harness-omp] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.harness-omp] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.harness-omp] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.harness-opencode]` | table |  | some | OpenCode's agents: launched and resumed, their questions and images answered. |
| `[plugins.harness-opencode] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.harness-opencode] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.harness-opencode] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.hud]` | table |  | some | A column of cards over every window: your agents, alerts, tasks, a running dictation, and sections of your own. |
| `[plugins.hud] collapse` | `"manual"`, `"hover"` | `"manual"` | yes | Whether cards open only while hovered, unless kept open. |
| `[plugins.hud] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.hud] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.hud] font_size` | number | `15.0` | yes | The rows' text size in pixels, 6 to 36; titles and notes follow it. |
| `[plugins.hud] layer` | `"top"`, `"overlay"` | `"top"` | yes | Where the cards sit among windows: `top` stays under fullscreen windows, `overlay` above everything. |
| `[plugins.hud] monitor` | string |  | confirm | A connector name such as "DP-2"; the focused monitor otherwise. |
| `[plugins.hud] opacity` | number | `0.75` | yes | How opaque the cards' background is, from 0 to 1; text stays solid. |
| `[plugins.hud] platform` | `"auto"`, `"hyprland"`, `"macos"` | `"auto"` | confirm | Which desktop's HUD runs: `hyprland` or `macos`; `auto` picks the one it finds. |
| `[plugins.hud] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.hud] width_px` | integer | `380` | confirm | The column's width in pixels, 200 to 1200. |
| `[plugins.hud-kitty]` | table |  | some | A small panel in your terminal's top-right corner on Hyprland, listing running agents first, then recent ones. |
| `[plugins.hud-kitty] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.hud-kitty] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.hud-kitty] font_family` | string |  | yes | The panel's font; Kitty's own when unset. |
| `[plugins.hud-kitty] font_size` | number |  | yes | The panel's text size, 6 to 36; Kitty's own when unset. |
| `[plugins.hud-kitty] margin_px` | integer | `12` | confirm | The gap between the panel and the terminal's edges, in pixels, up to 200. |
| `[plugins.hud-kitty] max_agents` | integer | `5` | yes | The most agents it lists, 1 to 20. |
| `[plugins.hud-kitty] min_height` | integer | `24` | confirm | The panel hides in a terminal shorter than this many rows, at least 8. |
| `[plugins.hud-kitty] min_width` | integer | `100` | confirm | The panel hides in a terminal narrower than this many columns, at least 24. |
| `[plugins.hud-kitty] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.hud-kitty] width_px` | integer | `640` | confirm | The panel's width in pixels, 160 to 1600. |
| `[[plugins.hud.sections]]` | list of table | `[{ type = "agents" }, { type = "notifications" }]` | confirm | The cards, top to bottom, up to 20; a running dictation's card goes first unless a `dictation` entry places it. |
| `[[plugins.hud.sections]] command` | list of string |  |  | The program and its arguments, never a shell line. (only `command`) |
| `[[plugins.hud.sections]] font_size` | number |  |  | The card's own text size, 6 to 36, instead of the HUD's. (only `notifications`) |
| `[[plugins.hud.sections]] interval_seconds` | integer | `30` |  | How long after the program exits it runs again, in seconds, 1 to 86400. (only `command`) |
| `[[plugins.hud.sections]] lines` | integer | `6` |  | How many lines of what an agent said each shows, 1 to 50. (only `notifications`) |
| `[[plugins.hud.sections]] max` | integer |  |  | The most rows it shows, 1 to 50. (default by kind: `agents` `8`, `todo` `10`, `notifications` `50`) |
| `[[plugins.hud.sections]] name` | string |  |  | Names the card, for `toggle` and the program's `VENDETTA_HUD_SECTION`: lowercase letters, digits, and hyphens. (only `command`) |
| `[[plugins.hud.sections]] seconds` | integer | `10` |  | How long each alert shows while the card is folded, in seconds, 1 to 3600. (only `notifications`) |
| `[[plugins.hud.sections]] type` | `"agents"`, `"todo"`, `"command"`, `"dictation"`, `"notifications"` |  |  | Which kind: `agents`: Your agents, running first, then the most recent; `todo`: The Personal Hub's tasks; needs a plugin serving tasks, such as `personal-hub`; `command`: A program of your own that prints its section as JSON lines; `dictation`: Where a running dictation's card goes; on top when not listed; `notifications`: The worker's alerts, each shown for `seconds`, with their history. |
| `[[plugins.hud.sections]] visible` | integer | `8` |  | History rows shown before the rest scroll, 1 to 50. (only `notifications`) |
| `[plugins.library]` | table |  | some | The library those skills and servers are kept in and the gateway that calls the servers, on one computer of the fleet. |
| `[plugins.library] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.library] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.library] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.library] tokens` | string | `"local://MCP"` | confirm | Where the sign-ins `vendetta mcp login` makes are kept: a vault of a provider that runs on the library's computer and can update an item. Only `local://` does this release. |
| `[plugins.local-secrets]` | table |  | some | Items sealed in files on this host, as `local://VAULT/ITEM`. |
| `[plugins.local-secrets] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.local-secrets] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.local-secrets] key` | `"auto"`, `"file"`, `null` | `"auto"` | confirm | Where the key comes from: `auto` seals it with `systemd-creds` to this host and its TPM where it has one and keeps it in a private file otherwise; `file` always keeps a private file. |
| `[plugins.local-secrets] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.local-secrets] systemd_creds` | string |  | confirm | The `systemd-creds` program: an absolute path or a name on `PATH`. Unset, `systemd-creds` on `PATH`. Changing it, or the plugin's command, asks for your confirmation again. |
| `[plugins.ntfy]` | table |  | some | Alerts pushed to an ntfy topic, so a phone without the Vendetta app still hears them. |
| `[plugins.ntfy] app_links` | boolean | `false` | yes | Tapping an alert opens its chat in the Vendetta app. |
| `[plugins.ntfy] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.ntfy] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.ntfy] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.ntfy] url` | string |  | confirm | The topic's full HTTPS URL, as `https://HOST/TOPIC`. |
| `[plugins.ntfy.token]` | table |  | confirm | The bearer token for a protected topic: from the environment, a command, or the password manager. |
| `[plugins.personal-hub]` | table |  | some | Your Personal Hub tasks in the chooser, apps, and HUD, and its reminders and captures as the Master's schedules. |
| `[plugins.personal-hub] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.personal-hub] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.personal-hub] executable` | string | `"personal-hub"` | confirm | The `personal-hub` program: a name on `PATH` or an absolute path. |
| `[plugins.personal-hub] poll_seconds` | integer | `3` | yes | How often the vault is checked for changes, in seconds, 1 to 3600. |
| `[plugins.personal-hub] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.personal-hub] vault` | string |  | confirm | Your Personal Hub vault's folder, an absolute path. Required. |
| `[plugins.pictures]` | table |  | some | Draws a picture for each conversation, which the apps show where you set none. |
| `[plugins.pictures] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.pictures] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.pictures] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.proton-pass]` | table |  | some | Your Proton Pass vaults as secrets, through `pass-cli` with a token of its own. |
| `[plugins.proton-pass] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.proton-pass] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.proton-pass] pass_cli` | string |  | confirm | The `pass-cli` program: an absolute path, `~/` for your home, or a name on `PATH`. Unset, `pass-cli` on `PATH`, else `~/.local/bin/pass-cli`: those are trusted as shipped, and any other program waits for `vendetta secret confirm`. |
| `[plugins.proton-pass] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.proton-pass.keyring.NAME]` | string |  | confirm | The attributes the plugin's Proton Pass token is stored under in the GNOME keyring, as `secret-tool store` took them: one to eight. On macOS, the login keychain item's `service` and `account`, by default `vendetta` and `proton-pass`. |
| `[plugins.resources]` | table |  | some | The apps' Resources page: CPU, memory, disks, and network of every linked host. |
| `[plugins.resources] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.resources] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.resources] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.scopes]` | table |  | some | Each agent in a systemd user scope of its own, with CPU, IO, task, and memory limits. |
| `[plugins.scopes] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.scopes] cpu_weight` | integer | `50` | yes | An agent's share of CPU time, systemd's `CPUWeight`: 1 to 10000; the desktop's apps have 100. |
| `[plugins.scopes] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.scopes] io_weight` | integer | `50` | yes | An agent's share of disk IO, systemd's `IOWeight`: 1 to 10000. |
| `[plugins.scopes] memory_high` | string | `"20%"` | confirm | Above this the kernel reclaims the agent's memory hard: bytes with K, M, G or T, a percentage of the host's memory, or "infinity". |
| `[plugins.scopes] memory_max` | string | `"30%"` | confirm | Past this the kernel kills processes in the agent's scope: bytes with K, M, G or T, a percentage of the host's memory, or "infinity". |
| `[plugins.scopes] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.scopes] tasks_max` | integer | `4096` | yes | The most processes and threads an agent runs at once, at least 16. |
| `[plugins.shared-logins]` | table |  | some | Your Claude login, and your Codex and Antigravity logins, for your sandboxes and people's, the tokens kept on your side. |
| `[plugins.shared-logins] agy` | string |  | confirm | Your agy, run as `agy usage --json` to refresh the login; by default `agy` on `PATH`, else `~/.local/bin/agy`. |
| `[plugins.shared-logins] agy_auth` | string |  | confirm | Your Antigravity login: `keyring`, or agy's token file. By default the keyring when `secret-tool` is on `PATH`, falling back to `~/.gemini/antigravity-cli/antigravity-oauth-token`. |
| `[plugins.shared-logins] agy_upstream` | string | `"https://daily-cloudcode-pa.googleapis.com"` | confirm | Cloud Code's address, for Antigravity; `http://` only to loopback, for tests. |
| `[plugins.shared-logins] agy_userinfo_upstream` | string | `"https://www.googleapis.com"` | confirm | Google's user info address, for Antigravity; `http://` only to loopback, for tests. |
| `[plugins.shared-logins] claude` | string |  | confirm | Your Claude, run as one minimal `claude -p` request to refresh the login; by default `claude` on `PATH`, else `~/.local/bin/claude`. |
| `[plugins.shared-logins] codex` | string |  | confirm | Your Codex, run as `codex app-server` to refresh the login; by default `codex` on `PATH`. |
| `[plugins.shared-logins] codex_auth` | string | `"~/.codex/auth.json"` | confirm | Your Codex login. |
| `[plugins.shared-logins] codex_upstream` | string | `"https://chatgpt.com"` | confirm | ChatGPT's address, for Codex; `http://` only to loopback, for tests. |
| `[plugins.shared-logins] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.shared-logins] credentials` | string | `"~/.claude/.credentials.json"` | confirm | Your Claude's credentials file, which holds the login; by default, on a Mac, the login keychain too, where Claude signed in at the desktop keeps it. |
| `[plugins.shared-logins] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.shared-logins] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.shared-logins] upstream` | string | `"https://api.anthropic.com"` | confirm | The Claude API's address; `http://` only to loopback, for tests. |
| `[plugins.shortcuts]` | table |  | some | Desktop-wide keys for the actions Vendetta and its plugins offer, on Hyprland or macOS. |
| `[plugins.shortcuts] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.shortcuts] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.shortcuts] platform` | `"auto"`, `"hyprland"`, `"macos"` | `"auto"` | confirm | The desktop that holds the keys: `hyprland` or `macos`; `auto` picks this system's. |
| `[plugins.shortcuts] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.shortcuts.keys.NAME]` | string |  | yes | Each action's key, by the action's name, such as `"dictation:toggle" = "super+d"`. |
| `[plugins.speech]` | table |  | some | Transcription of voice notes and dictation, and the voice that reads replies aloud, for the other plugins. |
| `[plugins.speech] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.speech] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.speech] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.speech.narration]` | table |  | some | The voice that reads replies aloud. |
| `[plugins.speech.narration] command` | list of string |  |  | The program and its arguments, never a shell line: it reads a piece of text on stdin and writes MP3 to stdout, or to the file an `{output}` argument names. (only `command`) |
| `[plugins.speech.narration] endpoint` | string |  |  | For tests only: a stand-in voice service at an `http://` loopback address. (only `elevenlabs`) |
| `[plugins.speech.narration] model` | string | `"eleven_multilingual_v2"` | True | The ElevenLabs text-to-speech model. (only `elevenlabs`) |
| `[plugins.speech.narration] provider` | `"command"`, `"elevenlabs"` |  | True | Which kind: `command`: A local program, such as Piper: text on stdin, MP3 out; `elevenlabs`: A voice from your ElevenLabs account. |
| `[plugins.speech.narration] timeout_seconds` | integer | `60` | True | How long each piece may take, in seconds, 5 to 300. |
| `[plugins.speech.narration] voice` | string |  | True | The ElevenLabs voice ID. (only `elevenlabs`) |
| `[plugins.speech.narration.token]` | table |  |  | An ElevenLabs API key, read at the start of each reading. (only `elevenlabs`) |
| `[plugins.speech.transcription]` | table |  | some | Speech to text: `provider` picks the service, the other keys are its. |
| `[plugins.speech.transcription] allow_remote` | boolean | `false` |  | Allow a proxy off this machine, which receives the recordings and the key; it must use HTTPS and needs a `token`. (only `codex-lb`) |
| `[plugins.speech.transcription] command` | list of string |  |  | The program and its arguments, never a shell line: it reads a 16-bit mono WAV recording on stdin and prints the transcript. (only `command`) |
| `[plugins.speech.transcription] endpoint` | string |  |  | The proxy's transcription address, such as `http://127.0.0.1:2455/backend-api/transcribe`; HTTPS unless on loopback. (only `codex-lb`) |
| `[plugins.speech.transcription] language` | string |  | True | The language spoken, as a code such as `en`; detected when unset. (default by kind: `chatgpt`, `elevenlabs`, `command`) |
| `[plugins.speech.transcription] model` | string | `"scribe_v2"` | True | The ElevenLabs speech-to-text model. (only `elevenlabs`) |
| `[plugins.speech.transcription] prompt` | string |  | True | A hint for vocabulary and style, sent with each recording. (only `codex-lb`) |
| `[plugins.speech.transcription] provider` | `"chatgpt"`, `"codex-lb"`, `"elevenlabs"`, `"command"` |  | True | Which kind: `chatgpt`: The ChatGPT subscription's dictation endpoint, as Codex uses it; `codex-lb`: A codex-lb proxy's transcription route; `elevenlabs`: ElevenLabs speech to text; `command`: Any program that reads WAV on stdin and prints the transcript. |
| `[plugins.speech.transcription] timeout_seconds` | integer | `60` | True | How long each part of a recording may take, in seconds, 1 to 300. |
| `[plugins.speech.transcription.token]` | table |  |  | A ChatGPT subscription access token, such as Codex's login, read for each recording. (default by kind: `chatgpt`, `codex-lb`, `elevenlabs`) |
| `[plugins.tailscale]` | table |  | some | Serves your and each person's app, and this host's coordinator, on the tailnet. |
| `[plugins.tailscale] admin` | string |  | confirm | Your app's Tailscale Service name; empty serves it by port only. Unset, it is `vendetta-HOST`, HOST this machine's tailnet name, since a Service name is the whole tailnet's. |
| `[plugins.tailscale] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.tailscale] coordinator` | string |  | confirm | The Service name of this host's coordinator, served only while this is set and `coordinator.toml` exists; empty serves it by port only. |
| `[plugins.tailscale] curl` | string | `"curl"` | confirm | The command that checks a name answers. |
| `[plugins.tailscale] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.tailscale] prefix` | string |  | confirm | Each person's Service name is this followed by theirs; empty serves them by port only. Unset, it is `vendetta-HOST-` (`svc:vendetta-arch-ana`). |
| `[plugins.tailscale] public` | list of string | `[]` | confirm | The plugins whose public paths are served on the internet, with Funnel on port 8443. |
| `[plugins.tailscale] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.tailscale] tailscale` | list of string | `["tailscale"]` | confirm | The command that runs `tailscale`; you are its operator (`sudo tailscale set --operator=$USER`, once), so no sudo. |
| `[plugins.tailscale] web` | string |  | confirm | The Service name of this host's `vendetta-web`, the web app at an address of its own (port 8742), served only while this is set; empty serves it by port only. |
| `[plugins.telegram]` | table |  | some | A Telegram topic for each conversation, through your own bot. |
| `[plugins.telegram] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.telegram] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.telegram] owner_id` | integer |  | confirm | Your Telegram user ID: only your messages reach agents. |
| `[plugins.telegram] secret_approvals` | boolean | `true` | yes | Secret requests' approval cards show here; the apps' policy can turn them off too. |
| `[plugins.telegram] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.telegram-group]` | table |  | some | One agent shared in a Telegram group: people there mention it or reply to it. |
| `[plugins.telegram-group] allowed_user_ids` | list of integer | `[]` | confirm | Default Telegram user IDs allowed to address agents in bound groups. |
| `[plugins.telegram-group] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.telegram-group] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.telegram-group] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[[plugins.telegram-group.groups]]` | list of table | `[]` | confirm | Group-to-agent bindings configured in `config.toml`. |
| `[[plugins.telegram-group.groups]] allowed_user_ids` | list of integer |  | confirm | Per-group allowed Telegram user IDs; overrides `allowed_user_ids` when non-empty. |
| `[[plugins.telegram-group.groups]] auto_resume` | boolean | `true` | confirm | Automatically resume an exited or idle-stopped matching conversation on message. |
| `[[plugins.telegram-group.groups]] chat_id` | integer |  | confirm | Telegram group or supergroup chat ID (negative integer). |
| `[[plugins.telegram-group.groups]] id` | string |  | confirm | Exact agent identifier (`conversation_key`, `process_key`, `session_id`, `id`, or `declared.id`). |
| `[[plugins.telegram-group.groups]] label` | string |  | confirm | Optional prompt label shown in the agent's chat (1..=40 chars, single line). |
| `[[plugins.telegram-group.groups]] project` | string |  | confirm | Optional project filter (name, id, path, or directory basename). |
| `[[plugins.telegram-group.groups]] title` | string |  | confirm | Regular expression matched against the agent's title. |
| `[plugins.telegram-group.token]` | table |  | confirm | The bot's token: from an environment variable, a command, or the password manager. |
| `[plugins.telegram.idle_timeout]` | table |  | some | Stopping managed agents bound to Telegram after they sit idle. |
| `[plugins.telegram.idle_timeout] enabled` | boolean | `true` | yes | Stop managed agents bound to these chats after they sit idle, with no question or approval open. |
| `[plugins.telegram.idle_timeout] timeout_secs` | integer | `21600` | yes | How long without activity, in seconds, before such an agent is stopped. |
| `[plugins.telegram.progress]` | table |  | some | What agents' progress messages show. |
| `[plugins.telegram.progress] commentary` | boolean | `true` | yes | The agent's commentary between tool calls. |
| `[plugins.telegram.progress] reasoning` | boolean | `true` | yes | The reasoning the provider records, which may hold sensitive context. |
| `[plugins.telegram.progress] separate_responses` | boolean | `false` | yes | Show each of the agent's responses as a message of its own, as the provider's own interface does. |
| `[plugins.telegram.progress] tool_calls` | boolean | `false` | yes | One line per tool call, as a terminal agent shows it: the tool and a short summary of its input. Tool output never appears. Off by default. |
| `[plugins.telegram.token]` | table |  | confirm | The bot's token: from an environment variable, a command, or the password manager. |
| `[plugins.telegram.voice]` | table |  | some | Your voice notes. |
| `[plugins.telegram.voice] max_seconds` | integer | `900` | yes | The most of one voice note, or of all a send's voice together, that is transcribed, in seconds, 60 to 1800. Apps stop recording there; a longer note is cut. |
| `[plugins.terminal-kitty]` | table |  | some | Kitty as a terminal: its windows and tabs, the chooser over them, tab titles, and shortcuts. |
| `[plugins.terminal-kitty] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.terminal-kitty] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.terminal-kitty] popup` | `"auto"`, `"panel"`, `"overlay"` | `"auto"` | yes | How the chooser opens over a Kitty window. |
| `[plugins.terminal-kitty] sockets` | list of string | `[]` | confirm | Kitty sockets to use, each `unix:/path`. Empty finds running Kitties on Linux; macOS needs them named. |
| `[plugins.terminal-kitty] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.terminal-kitty] tab_labels` | boolean | `false` | yes | Title tabs after the agents running in them. |
| `[plugins.terminal-kitty.keys]` | table |  | some | Vendetta's shortcuts in Kitty. |
| `[plugins.terminal-kitty.keys] agents` | string | `""` | yes | This project's Agents. |
| `[plugins.terminal-kitty.keys] chooser` | string | `""` | yes | The chooser. |
| `[plugins.terminal-kitty.keys] history` | string | `""` | yes | The chooser with its history in focus. |
| `[plugins.terminal-kitty.keys] layout` | string | `""` | yes | This project's Agents: the one in view alone, or all of them side by side. |
| `[plugins.terminal-kitty.keys] master` | string | `""` | yes | Open the Master agent. |
| `[plugins.terminal-kitty.keys] overview` | string | `""` | yes | The overview. |
| `[plugins.terminal-kitty.keys] previous` | string | `""` | yes | Open the previously focused agent. |
| `[plugins.terminal-tmux]` | table |  | some | tmux as a terminal: the server Vendetta uses, window titles, and shortcuts. |
| `[plugins.terminal-tmux] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.terminal-tmux] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.terminal-tmux] program_status` | boolean | `true` | yes | Read the status programs report with OSC 7501 from each pane's output. |
| `[plugins.terminal-tmux] socket` | string |  | confirm | The tmux server's socket, an absolute path; tmux's default server when unset. |
| `[plugins.terminal-tmux] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.terminal-tmux] tab_label_width` | integer | `42` | yes | The longest title in a label, in columns. |
| `[plugins.terminal-tmux] tab_labels` | boolean | `false` | yes | Title windows after the agents in them. |
| `[plugins.terminal-tmux.keys]` | table |  | some | Vendetta's shortcuts in tmux. |
| `[plugins.terminal-tmux.keys] agents` | string | `""` | yes | This project's Agents. |
| `[plugins.terminal-tmux.keys] chooser` | string | `""` | yes | The chooser. |
| `[plugins.terminal-tmux.keys] history` | string | `""` | yes | The chooser with its history in focus. |
| `[plugins.terminal-tmux.keys] layout` | string | `""` | yes | This project's Agents: the one in view alone, or all of them side by side. |
| `[plugins.terminal-tmux.keys] master` | string | `""` | yes | Open the Master agent. |
| `[plugins.terminal-tmux.keys] overview` | string | `""` | yes | The overview. |
| `[plugins.terminal-tmux.keys] previous` | string | `""` | yes | Open the previously focused agent. |
| `[plugins.tools]` | table |  | some | The skills and MCP servers `vendetta skill` and `vendetta mcp` keep, given to the agents, sandboxes and people on this computer. |
| `[plugins.tools] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.tools] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.tools] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.usage]` | table |  | some | The apps' Usage page: limits and quotas per subscription. |
| `[plugins.usage] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.usage] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.usage] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.voice-brain]` | table |  | some | A voice call's brain: the model that decides what the voice says, from the agent's work. |
| `[plugins.voice-brain] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.voice-brain] effort` | string | `"low"` | yes | How hard the model thinks; with a harness other than Claude, that harness's own default when unset. |
| `[plugins.voice-brain] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.voice-brain] model` | string | `"sonnet"` | yes | The model; with a harness other than Claude, that harness's own default when unset. |
| `[plugins.voice-brain] model_harness` | string | `"claude"` | yes | The harness whose model holds the call: `claude`, or another that can, such as `omp`. |
| `[plugins.voice-brain] progress_seconds` | integer | `45` | yes | How often it tells you how the work goes, in seconds, 15 to 300. |
| `[plugins.voice-brain] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.voice-elevenlabs]` | table |  | some | A voice call's audio: it hears you and speaks through ElevenLabs. |
| `[plugins.voice-elevenlabs] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.voice-elevenlabs] eagerness` | `"patient"`, `"normal"`, `"eager"` | `"normal"` | yes | How soon a pause ends your turn. |
| `[plugins.voice-elevenlabs] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.voice-elevenlabs] endpoint` | string |  | confirm | For tests only: a stand-in API at an `http://` loopback address. |
| `[plugins.voice-elevenlabs] language` | string | `"en"` | yes | The language you speak, as a code such as `en`. |
| `[plugins.voice-elevenlabs] listen` | string | `"127.0.0.1:8749"` | confirm | The loopback address ElevenLabs' calls arrive on, published with the Tailscale plugin or a proxy of your own. |
| `[plugins.voice-elevenlabs] model` | string | `"eleven_v4_turbo"` | yes | The ElevenLabs voice model. |
| `[plugins.voice-elevenlabs] public_url` | string |  | confirm | The `wss://` URL ElevenLabs calls, for a proxy of your own; without it, the exposing plugin's public address. |
| `[plugins.voice-elevenlabs] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.voice-elevenlabs] transcription` | string | `"scribe_v3_live"` | yes | The ElevenLabs model that hears you. |
| `[plugins.voice-elevenlabs] voice` | string |  | yes | The ElevenLabs voice ID. |
| `[plugins.voice-elevenlabs.token]` | table |  | confirm | An ElevenLabs API key. |
| `[plugins.webhooks]` | table |  | some | URLs that run a schedule when a service calls them, such as a forge's webhook. |
| `[plugins.webhooks] command` | list of string |  | confirm | The argv that starts the plugin; Vendetta's own plugins default to their program beside `vendetta`. |
| `[plugins.webhooks] enabled` | boolean | `true` | yes | Run the plugin. |
| `[plugins.webhooks] listen` | string | `"127.0.0.1:8787"` | confirm | The loopback address and port the hooks are served on; expose it with `tailscale serve` or Funnel. |
| `[plugins.webhooks] source` | string |  | yes | Where it is installed from where it is enabled and missing: `"shipped"` (built with Vendetta, the default for Vendetta's own), `"index"` (the plugin index's entry of its name, the default for any other), or a repository as `vendetta plugin install` takes it. |
| `[plugins.webhooks.hooks.NAME]` | table |  | confirm | Each hook by its name, the last part of its path, `/hooks/NAME`: 1 to 64 lowercase letters, digits, `-`, or `_`. |
| `[plugins.webhooks.hooks.NAME] auth` | `"bearer"`, `"github"`, `"hmac"` | `"bearer"` | confirm | How a request proves it knows the secret. |
| `[plugins.webhooks.hooks.NAME] body` | boolean | `false` | confirm | Pass the request body on to the agent, after the schedule's prompt. |
| `[plugins.webhooks.hooks.NAME] events` | list of string | `[]` | confirm | The forge events that run it, at most 32, as `EVENT` or `EVENT.ACTION` (`pull_request.opened`): the event from `X-GitHub-Event` (or Forgejo's, Gitea's), the action from the body's `action`. Empty: every request. |
| `[plugins.webhooks.hooks.NAME] per_minute` | integer | `6` | confirm | Runs accepted per minute, 1 to 60. |
| `[plugins.webhooks.hooks.NAME] schedule` | string |  | confirm | The schedule a request runs, by name. |
| `[plugins.webhooks.hooks.NAME] signature_header` | string |  | confirm | For `auth = "hmac"`: the header carrying the signature; unset, `X-Vendetta-Signature-256`. |
| `[plugins.webhooks.hooks.NAME.secret]` | table |  | confirm | The shared secret, at least 16 bytes: from an environment variable, a command, or the password manager. |
| `[sandboxes]` | table |  | confirm | Sandbox projects' runtime, image, and limits. |
| `[sandboxes] checkouts` | string | `"~/projects"` | confirm | Where new and cloned sandbox projects are made. |
| `[sandboxes] claude_proxy` | `"socket"`, `"token"` | `"socket"` | confirm | How sandboxes' Claude reaches the admin's Claude proxy. |
| `[sandboxes] cpus` | number |  | confirm | Each sandbox's CPUs, when limited. |
| `[sandboxes] image` | string | `"vendetta-sandbox"` | confirm | The sandbox image's name. |
| `[sandboxes] instructions` | string | `""` | confirm | What every agent in these sandboxes reads first, as Claude's managed `CLAUDE.md` (`/etc/claude-code`); empty for none. |
| `[sandboxes] max_projects` | integer |  | confirm | The most sandbox projects, when limited. |
| `[sandboxes] memory` | string | `"2g"` | confirm | Each sandbox's memory, as `podman run --memory` takes it. |
| `[sandboxes] pids` | integer |  | confirm | Each sandbox's processes, when limited. |
| `[sandboxes] prefix` | string | `"vendetta-"` | confirm | What each sandbox container's name starts with. |
| `[sandboxes] registry` | string | `"ghcr.io/vendetta-corp/vendetta-sandbox"` | confirm | Where CI publishes the images, each tagged with its sources' hash; empty to build locally. |
| `[sandboxes] runtime` | string | `"docker"` | confirm | The provisioner, `vendetta-provision-NAME`: `docker` or `podman` ship with Vendetta. |
| `[sandboxes] runtime_path` | string |  | confirm | The runtime's own program, passed to the provisioner. |
| `[schedules]` | table |  | some | How many finished one-time schedules the scheduler keeps. |
| `[schedules] keep_finished` | integer | `20` | yes | Completed one-time schedules kept for browsing; older ones are removed. |
| `[secrets]` | table |  | confirm | What agents see of your password manager, and what they read without asking. It applies as far as you confirmed it (`vendetta secret confirm`). |
| `[secrets] agent_vaults` | list of string |  | confirm | Vaults agents see, search, and may ask for: `SCHEME://VAULT` or `SCHEME://*`. None by default. |
| `[secrets] fillers` | list of string |  | confirm | systemd user units whose processes may call `secret_fill`, such as `brave-mcp.service`; on macOS, launchd job labels. |
| `[secrets] save_vaults` | list of string |  | confirm | Of those, vaults agents save new items into without asking. |
| `[secrets] yolo` | boolean | `false` | confirm | Every request granted without asking; still audited, still never shown. |
| `[[secrets.allow]]` | list of table |  | confirm | Items agents read without asking. |
| `[[secrets.allow]] item` | string |  | confirm | A password manager item's field: SCHEME://VAULT/ITEM[/FIELD]. |
| `[[secrets.allow]] projects` | list of string |  | confirm | The projects whose agents read it without asking; every project when left out. |
| `[secrets.approvals.NAME]` | boolean |  | confirm | Approval cards by messaging platform (`telegram`, `discord`): `false` turns that platform's off. Off in config's or the apps' part, or in the platform's own `secret_approvals`, wins. |
| `[teams]` | table |  | yes | What a manager hears of its team: reminders, held turns, idle members. |
| `[teams] hold_background` | string | `"30m"` | yes | How long a member's turn that ended with background work still running waits for its next event, which replaces it, before its managers hear of it; `off` or `0` tells them at once. |
| `[teams] idle_after` | string | `"2h"` | yes | How long a member idle with nothing to do may stay so before its managers are told, once, and the Overview marks it; `off` or `0` never. |
| `[teams] remind_after` | string | `"15m"` | yes | How long after a team update a manager that has not acted on a member's finished turn, question, or error is reminded of it, once: `15m`, `1h`, `30s`; `off` or `0` never. |
| `[tui]` | table |  | yes | The chooser: start view, layout, preview, profiles, keys. `vendetta tui` reads it, the worker does not. |
| `[updates]` | table |  |  | Release keys this worker trusts besides its own. |
| `[updates] release_keys` | list of string | `[]` |  | The Ed25519 keys (base64) whose releases this worker installs, beside its own (`vendetta release key` on the host that publishes them). |
| `[vms]` | table |  | confirm | The VM folder, its budget, and VMs' default sizes, for VM sandboxes and hosts. |
| `[vms] budget` | string | `"40G"` | confirm | The most the folder may hold, allocated. |
| `[vms] ch_remote` | string |  | confirm | `ch-remote`, when not found on `PATH`. |
| `[vms] cloud_hypervisor` | string |  | confirm | Programs a micro VM runs, when not found on `PATH`: their paths, `~` the home folder. |
| `[vms] cpus` | integer | `2` | confirm | Each VM's CPUs. |
| `[vms] dir` | string | `"~/.local/share/vendetta/vms"` | confirm | The VM folder; `~` is the home folder. |
| `[vms] disk` | string | `"20G"` | confirm | Each VM's OS disk's most, thin. |
| `[vms] images` | string | `"podman"` | confirm | The container runtime that builds and pulls the images. |
| `[vms] libvirt` | string | `"qemu:///session"` | confirm | The libvirt connection VMs run under. |
| `[vms] memory` | string | `"2g"` | confirm | Each VM's memory, as `2g`. |
| `[vms] min_free` | string | `"30G"` | confirm | The least its filesystem keeps free. |
| `[vms] passt` | string |  | confirm | `passt`, when not found on `PATH`. |
| `[worker]` | table |  |  | This host as a place agents run: its tags. |
| `[worker] tags` | list of string | `[]` |  | What a project's agents select this worker by, beside its OS. |
| `[workflows.NAME]` | table |  | yes | Installed workflows: where each comes from, where it applies, your text and team settings. |
| `[workflows.NAME] enabled` | boolean |  | yes | Off keeps it installed, applying nowhere. |
| `[workflows.NAME] order` | integer |  | yes | Lower first among workflows of its scope, then by name. |
| `[workflows.NAME] path` | string |  | confirm | A local folder, read live. |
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
| `[workflows.NAME.team] headless` | boolean |  | yes | Whether a manager's new agents start headless (without a terminal) or regular (in a terminal) by default. |
| `[workflows.NAME.team.NAME]` | table |  | yes | A launch's model and effort; one left out takes the harness's own default. |
| `[workflows.NAME.team.NAME] effort` | string |  | yes | The reasoning effort, as the harness names it (`medium`). |
| `[workflows.NAME.team.NAME] model` | string |  | yes | The model, as the harness names it (`opus`). |

## The coordinator: coordinator.toml

Every key the coordinator's `~/.config/vendetta/coordinator.toml` takes.

| Key | Type | Default | What it sets |
| --- | --- | --- | --- |
| `[app]` | table |  | The coordinator's app, which serves the iPhone and web apps: the keys of a worker's `[plugins.app]`. |
| `[coordinator]` | table |  | The coordinator itself: where it listens and how workers reach it. |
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
| `[plugins.NAME]` | table |  | The plugins the coordinator's process serves itself: `tools` and `local-secrets`. Any other plugin's settings are `[[shared]]`. |
| `[[shared]]` | list of table |  | Settings joined workers take under their own config: each entry's `settings` where its `on` selects, a later entry winning per key. |
| `[[shared]] on` | table |  | The workers it applies to, every key given matching; absent, every worker. |
| `[[shared]] on.os` | `"linux"`, `"macos"`, `null` |  | `linux` or `macos`. |
| `[[shared]] on.tag` | string |  | One of a worker's `[worker] tags`. |
| `[[shared]] on.worker` | string |  | A worker by name. |
| `[[shared]] settings` | table |  | Settings in `config.toml`'s shape, the shared keys only. |
