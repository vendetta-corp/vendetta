# Claude: validation

The live Claude checks each kind of change runs, beside `AGENTS.md`.

A Mod event or API newer than `install.rs`'s `MINIMUM` raises it, and the sandbox image's
`CLAUDE_VERSION` with it: Claude refuses a Mod naming an unknown event whole (#237).


Claude launch changes also run `python3 tests/claude_trust.py`, which launches real
Claude Code into fresh folders with an isolated config and synthetic loopback model.
Claude Mod turn-lifecycle changes also run `python3 tests/claude_continue.py`, which
has real Claude Code with the installed Mod continue a turn its synthetic model cut off,
and `python3 tests/claude_subagent.py`, which checks a turn that ran a background
subagent reads idle and takes the next prompt once it ends.
Changes to which jobs are listed or how their output is found (`bridge/jobs.rs`, `job_output`,
`crates/harness/src/served/jobs.rs`) also run `python3 tests/claude_jobs.py`, in a terminal and without one:
a command and watchers stay listed through a new helper, a reloaded Mod and an aborted turn, and leave as they end.
Claude Mod StopFailure or usage-limit changes also run `python3 tests/claude_limit.py`, which
has a synthetic model refuse a turn with a usage-limit 429: the session is recorded limited,
the turn is not continued, and the next turn ends the limit.
Claude Mod StopFailure, refused-login, or restart changes (`restart_agent`, `crates/agents/src/agents/restarts.rs`)
also run `python3 tests/claude_restart.py`, which has a synthetic model refuse the login: the session
reads Login expired and is left alone until its login file is written again, then restarts once with
the failed prompt sent again exactly once; the owner's restart is refused mid-turn and, forced, sends
the Mod's held prompt again once; the CLI restarts an idle one.
Changes to how the reply is read as it is written (`live.js`, `reads.rs`, `crates/harness/src/live.rs`)
also run `python3 tests/claude_live.py`: a reader sees each block grow and become its row, and nothing of
a request cut off, a reply sent back, or a subagent.
Claude Mod Stop-hook or link-check changes also run `python3 tests/claude_links.py`, which
checks a reply whose `vendetta://` link opens nothing goes back once within its turn, which
ends once, that only the fixed reply is read as the turn's, and that a working link passes.
Claude Mod PostToolUse or project-file check changes also run `python3 tests/claude_project_check.py`,
which checks an invalid `vendetta.toml` a Write makes comes back to the model with its error, and a
valid one adds nothing.
Claude Mod naming changes also run `python3 tests/claude_rename.py`, which checks a
session started by hand is renamed before its first Vendetta prompt's turn ends.
Claude Mod lifecycle changes are `python3 tests/claude_deploy.py`'s (Deploy): after the
deploy, its idle session takes input again after its Mod is rewritten mid-turn, reads idle
after a helper stopped with requests waiting and a replace while the transcript view shows, and
after those is reported by a reloaded Mod while a background subagent's call holds the old one,
reading unknown for seconds at most.
Claude Mod reload or worker restart changes also run `python3 tests/claude_unknown.py`, which
checks a session whose Mod lost its state reads idle again by asking Claude, and one that cannot ask
is restarted in its conversation, never while its prompt holds unsent text or a subagent works, and from a worktree too;
one started by hand is left alone, its chat told.
Mod install or version changes also run `python3 tests/claude_mod_update.py`, which checks a running
session reloads each install, and one that keeps an older Mod is told of once and not restarted.
Bridge helper, native record, or `/proc` reading changes also run `python3 tests/claude_upgrade.py
[NEW_DIR [OLD_DIR]]`, which checks a session takes input again after its binaries are replaced
and the worker restarts (from an older build, given its release folder), after its helper is
killed, and after its records could not be written for a while, as on a full disk, reading
unknown meanwhile, and that a dialog open as the Mod changes is told on; idle, it keeps its activity time across the reinstall and the killed helper,
and replaced helpers' records are removed.
Bridge helper, Mod, install, or worker turn-end changes also run `python3 tests/claude_deploy.py
[OLD_DIR]`, which deploys under sessions idle, waiting on the model, and running a tool, on a Mod
from another release (or the release built in OLD_DIR): each reads its state throughout, never
unknown while its helper is replaced, a turn
that ends while the worker restarts is told once it is back, a send meanwhile fails cleanly, and
each takes prompts after.
Native record staleness, Claude composer reading, or idle-stop changes also run
`python3 tests/claude_stale_idle.py`, which checks a managed session whose Mod stops
reporting reads unknown marked stale, is stopped for inactivity by its last known idle,
and not while its prompt holds unsent text.
Claude Mod prompt or install changes also run `python3 tests/claude_owner_note.py`,
which checks Claude lists the `vendetta` skill and its system prompt points at it once.
In a sandbox (`VENDETTA_SANDBOX` set) install also writes `vendetta-pages` and
`vendetta-alerts` from the binary into the config's `skills`, beside the Mod's, leaving a link
or a same-named skill that is not ours; `tests/sandbox_logic.py` checks a sandbox holds all three.
Changes to how messages are saved and given also run `python3 tests/claude_saved.py 30`, which
kills the worker, the helper, the Mod, and Claude at random moments and checks no message is
lost and none runs twice.
Claude Mod held-prompt changes also run `python3 tests/claude_held.py`, which checks a
prompt sent while the model answers or a tool runs shows above Claude's prompt within a
second, is read once, and is dropped when `/clear` comes first, and `python3 tests/claude_slash.py`, which checks a slash command
sent while a tool runs settles at once, leaves the session taking prompts, never joins the
turn as text, and runs once after it ends, and that one Claude takes longer over than the
helper waits is accepted.
Claude Mod approval, launch-argument, and launch-environment changes also run
`python3 tests/claude_safety_prompts.py`: removals ask in bypass mode, a restarted agent takes the
variable that ends it, and a project's deny rule keeps both the rule and the owner's dialog.
Changes to what a headless Claude asks (`bridge/keep/asks.rs`, `removals.rs`, `forms.rs`) also run
`python3 tests/claude_headless_asks.py`, and so does a newer Claude: its reasons are matched word for word.
Claude Mod approval changes also run `python3 tests/claude_approval.py`, which has a
supervised stand-in for the app decline and approve a real Claude's permission dialogs, the main
loop's and two subagents' open at once.
Claude Mod plan changes also run `python3 tests/claude_plan.py`: a plan held, rejected with words,
changed, approved, answered in the terminal, and refused to another agent.
Claude Mod permission or state changes also run `python3 tests/claude_permission.py`,
which checks an open permission dialog, the session's or a background subagent's,
reads as an approval that names its call and refuses Vendetta input, and idle once declined in the terminal, and
that a command auto mode lets run reads running while it runs,
and `python3 tests/claude_background.py`, which checks a turn that ends while its background
subagent works reads running with its calls shown, runs a prompt sent meanwhile, still reads running
after the subagent's report has run, past the time a server is judged one, while a job it started
in the background runs whose fifth process down listens on TCP, reads idle
once Claude reports that job's end while its background `python3 -m http.server` still runs (a
server), and that Claude's Stop still names background work as the Mod reads it.
Claude Mod usage changes also run `python3 tests/claude_usage.py`, which checks a live
session's agent_info shows its cost mid-turn and the limits its synthetic
subscription's responses reported.
Claude Mod panel-command changes (`hooks/answers.js`) also run `python3 tests/claude_panels.py`, which
checks `/mcp` and `/memory` sent through the worker come back as `output` and a bare `/config` is
refused `terminal_only`, Claude's terminal showing no panel and taking the next prompt.
Claude Mod dialog or `answer_agent_dialog` changes also run `python3 tests/claude_dialog.py`:
an app device answers Claude's mods confirmation and three MCP forms from their cards;
one only the terminal takes is told.
Claude Mod dialog or `session.state` changes also run `python3 tests/claude_quiet_turn.py`: turns
under an open `/status` read running; Claude's own refusal dialog is told.
Claude Mod dialog, `blocker.rs`, or `send_message` panel changes also run `python3 tests/claude_unblock.py`:
with `/mcp`, `/model`'s picker, then `/resume` opened in Claude's terminal, the owner's message closes the
panel and goes, and the picker, its Switch model?, and the unknown list are answered from their mirrored options.
Claude Mod command or model-switch changes also run `python3 tests/claude_model_choice.py`: an
agent changes model and effort idle and mid-turn, past Claude's check; a dialog the Mod cannot
settle holds input. `python3 tests/claude_managed_switch.py`: under an organization's
hooks a switch asks only once the screen shows its question, and is never told as done before it is.
Claude interrupt changes also run `python3 tests/claude_interrupt.py`, which checks a
turn is interrupted while its model answers, while its tool runs (the command
stops, as with Escape), while the first of two calls runs (the second never starts),
and while a tool runs as the model still streams, and the session takes its next prompt; and after Escape in
its terminal, an agent's prompt is refused as Claude holds it, and the owner's is entered there once nobody
types, the draft put back.
