# Managed agents

Agents started by Vendetta run in native panes inside one pinned **Agents** tab
(window 0) per project, on your normal tmux server. Agents you start by hand stay
where they are. Launches made through the chooser, `vendetta agent create`, schedules, Telegram,
and the Master all use the same launcher, unless you ask for a
[terminal window](chooser.md#without-a-host) instead.

- **`n`** opens a form seeded with the selected project and directory, and the
  `[harnesses] default` provider. You can pick an omp or Claude capability profile,
  and a model and effort: ←/→ cycles the provider's suggested models, or type any.
  Codex, omp, Claude Code, and OpenCode can be launched. Gemini is only
  discovered when you start them yourself. An agent you start yourself is listed
  within 2 seconds.
- **`N`** creates an ordinary tmux session (a name and an existing directory)
  without an agent.
- **Enter** on an agent selects and zooms its pane. tmux scrollback and copy-mode
  work normally.
- **Alt+Z** shows all of the tab's agents side by side, and again zooms the one in
  focus. When the agent you are looking at exits, tmux shows the rest side by side;
  Alt+Z zooms the one it moved to.
- Background launches never steal your focus. A missing project session is created.
- Closing the Agents tab or its session ends its agents. The tab closes itself
  when its last agent exits.

Claude Code agents that Vendetta launches skip the workspace trust prompt for their
git root, or for the directory itself outside a repository. Vendetta records
Claude's own `hasTrustDialogAccepted` setting before launch. On a computer where
Claude never ran, such as one whose Claude login is the coordinator's, it also
marks Claude's first-run setup done, whose theme picker would hold the launch.
Claude started by hand still asks.

## Launch arguments

Agents Vendetta starts ask for approval as their provider normally does, and Codex
keeps its sandbox. Agents in a [machine](machines.md) run without approval prompts:
the container is their boundary. Configure each harness:

```toml
[harnesses]
default = "claude"   # preselected in the TUI, `vendetta agent create`, and Telegram;
                     # unset: the first launchable harness
[harnesses.claude]
args = []
# command = ["claude1"]         # the program this computer runs; unset: claude on PATH
# models = ["opus", "sonnet"]   # offered at creation; any other may be typed
```

A table names a harness Vendetta launches, or one a harness plugin `harness-ID` serves,
such as `[harnesses.opencode]`, before that plugin has run.

To have a provider's host agents run without asking (YOLO), give it its flag. Tools
are then auto-approved, and Codex runs without its sandbox: use it only in projects
you trust.

```toml
[harnesses.codex]
args = ["--dangerously-bypass-approvals-and-sandbox"]
[harnesses.omp]
args = ["--approval-mode=yolo"]
[harnesses.claude]
args = ["--dangerously-skip-permissions"]
[harnesses.opencode]
env = { OPENCODE_PERMISSION = '"allow"' }
```

The worker applies a change to launches after it. A model and effort chosen at
creation are part of the launch: a restore starts the conversation on them again. Efforts are Claude's `low` to `max`,
Codex's `minimal` to `xhigh`, and omp's `off` to `max`; OpenCode takes none.

- `models` replaces the models offered at creation and in a chat's model switch,
  shown by id. Unset, Claude offers each current model by name and version, as its
  `/model` picker lists them for your account (Claude Code's cached model catalog,
  such as Opus 5.5 and Fable 5.2, then extra forms such as Fable 5.2 (1M context)),
  else `opus`, `sonnet`, `haiku`, the latest of each; Codex offers what its `/model`
  lists (`models_cache.json`); omp and OpenCode offer none. Any model may be typed.
- `args` are passed literally, and `env` applies only to the launched process.
- `command` is the program this computer runs for the harness, then any arguments
  that lead every launch: `command = ["claude1"]` on one computer while another
  keeps `claude`. A name is found on `PATH`, else give an absolute path. Unset, the
  harness's id on `PATH`. Launches, schedules, project agents, team members, and the
  Master use it, and a launch on another computer uses that computer's own. Agents
  it starts are the harness's, with their hooks and status, as are those started
  as the harness's own name. A harness whose program is not found is not offered
  for new agents.
- An omitted field keeps its default: no arguments or environment on the host.
- Each launch saves its arguments and profile, and restoring that conversation
  reuses them.
- Apart from the workspace trust above, provider safety checks and approval dialogs
  still need you; Vendetta never answers them.

## Idle timeout

The notification worker stops managed omp, Codex, and Claude conversations that
are bound to Telegram or the app after **six hours without activity**:

```toml
[plugins.telegram.idle_timeout]   # and the same in [plugins.app]
enabled = true
timeout_secs = 21600
```

It only stops agents that are managed, have a saved transcript, and are idle with
no pending question or approval. It never stops:

- the Master;
- agents you started by hand;
- agents that are running or in an unknown state. A Claude whose Vendetta Mod
  stopped reporting reads unknown; once that has lasted longer than the timeout,
  it stops if the Mod last read it idle with no question;
- agents a project's `vendetta.toml` declares: those stop while idle only as their
  file's `idle_stop` allows ([Project file](project-file.md#stopping-while-idle)).

Typing in the preview or in a terminal showing the agent counts as activity, and so
do new transcript records and clients attaching to its pane. Text typed into Claude's
prompt and not sent holds it too. Status polling does not.
Worker restarts keep the elapsed time. `/agents` in Telegram shows each agent's eligibility.

Stopping is silent, and the conversation and topic stay. Send a message in the
topic to restore the same conversation and deliver the message. While a restored
agent waits for approval or readiness, up to 16 prompts are held in memory. If the
worker restarts, they are lost, and you are told how many.
