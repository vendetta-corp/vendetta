# Claude

Rules for the Claude Mod (`plugins/harness-claude/integrations/`), its helper and installer (`plugins/harness-claude`), and the worker's side of native bridges (`src/agents/native.rs`, `crates/harness/src/native.rs`).

## Files

- `plugins/harness-claude` (`vendetta-harness-claude`): `bridge` is the exact-root helper the Mod starts (`src/bridge.rs`), `install` installs the Mod (`src/install.rs`); a helper that fails writes why to the state folder's `native-failures.log` (`native::record_failure`), which the worker repeats in its log, since the Mod reads none of its output. `plugins/harness-claude/integrations/`: the native Claude Mod and its guarded prompt/question/task APIs.
- `integrations/master`: the Master's launcher, Claude's native UI with no MCP servers; `master_command` writes it to Vendetta's state directory (`tests/claude_master.py`).
- `plugins/harness-claude/src/lib.rs`: Claude as a harness the worker runs as a plugin: transcripts, resume, usage and account limits (`usage.rs`, live limits merged from the Mod's readings), models, slash commands, workspace trust, and its composer as its terminal shows it (`composer.rs`).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Claude uses the official native Mod API, not a replacement headless client.
  The helper must be a verified direct child of the exact native root process.
  Root rendering cannot overwrite active turns/tools; stale state never grants
  input or shutdown. Acknowledgments require native effects, not helper dispatch.
  An open permission dialog, the root's or any subagent's, background ones
  included, reads as an approval from Claude's PermissionRequest until the call
  it asks about ends or its loop's turn does; it is observed, never answered.
  A turn that ends with its reply is finished, whatever background subagents
  or shells it left running: the session reads its main loop's state, idle,
  so its managers and the owner hear the turn ended, and it takes prompts. One
  of them waking it later starts an ordinary new turn. While a turn runs, the
  calls in flight of subagents Claude lists as working join its tool calls, as
  a shown line only. Claude's own forks never count.
  After Escape in its terminal Claude drops the Mod's prompts until someone
  types there; Vendetta refuses with that reason and never works around it.
  A live session's cost and its account's limits come from its Mod's reading
  of what Claude's status line shows, figures only.
  Mid-turn prompts are held in native session state (`$.state`), join the next root
  tool result exactly once, and fall back to Claude's own queue at turn end or reload;
  a turn Vendetta interrupts keeps them out of its refused tools' results, so they run
  as the next turn (the apps' Send now);
  until then a band above Claude's prompt shows them, marked sent from Vendetta.
  The Mod reports each accepted prompt read once it joins or enters Claude's input, and
  dropped when Claude refuses it (after Escape), by its command id; never sent again.
  A helper restart or a stale Mod is never activity: an unknown record keeps the
  last known state's time, and the next helper of the same root carries it.
  A reloaded Mod takes up the idle main loop the one before it settled in the same
  Claude process, kept in the session, unless a turn or any activity came since;
  never at startup or a resume. At startup or a resume, the band Claude drew
  above its prompt before the start settled, idle, counts once it has, unless
  anything came since: Claude draws it again only when its props change.
  The Mod keeps reporting with no event to wake it, as an idle session may see
  none for days: a session it could not read when an event bound it is bound by
  its heartbeat, each of its timers arms the other again once Claude has ended
  it, and a heartbeat whose native call never settles is left behind.
  An upgrade replaces the helper at once while Claude keeps a running Mod until
  its turn ends: the helper reads a Mod from the release before or after it,
  ignoring fields it does not know and leaving out a part it cannot read, so a
  running session stays linked through a deploy.
  Commands expire without replay; reloads, session changes, and process replacement
  invalidate pending work. Question cancellation requires confirmed native abort
  and tool settlement. Persist only lifetime/ownership metadata, never question,
  task, or prompt contents. Task snapshots require successful complete native
  results; unknown is not empty. Installation never changes authentication,
  permission policy, trust, or unrelated plugins. Managed Claude launches pre-accept
  workspace trust for the launch's git root (or directory) through Claude's
  documented `hasTrustDialogAccepted` entry, under Claude's config lock; on any
  failure Claude asks as usual. Never answer trust dialogs. The owner, alone, may
  answer the main loop's permission dialog from an app device the app plugin
  serves (`answer_agent_approval`, supervised plugins only): the Mod ends that exact
  call, refused, or unrun with a one-time approval of exactly the same call made again
  within two minutes, allowed only where Claude would ask; either way the turn reads running. A subagent's dialog, a tool
  that needs the person, and one under a ceiling stay the terminal's. Agents, the
  Master, schedules, Telegram, and Discord never answer one.
  A model switch Vendetta runs for the owner (`/model` from an app) passes
  Claude's PreModelSwitch check: the Mod answers `allow` for that exact switch
  alone, so Claude's prompt-cache warning is not asked again in the terminal;
  another hook's ask or block stands. A Vendetta command still unsettled while
  a dialog holds Claude's keys settles `terminal` (`terminal_prompt` to the
  worker), and the session takes no Vendetta input until someone answers it there.
  A dialog open in Claude's terminal that the Mod did not raise (Claude's own
  confirmations, drawn as AskUserQuestion with no model call behind them; MCP
  elicitations; one covering the prompt of a running turn gone quiet) is published
  as `dialog`, its question and options when it can tell, read `input`. No Mod API
  answers one: where its terminal takes keys (`answer`: a digit for a one-question
  single-choice confirmation; an MCP form of no fields, or one plain choice, text,
  or checkbox field, the box as the Mod read it) the owner, alone, may answer it
  from an app device the app plugin serves (`answer_agent_dialog`, supervised
  plugins and the chooser only). The worker types the keys into the agent's tmux pane through its pinned-pane guard,
  only once its screen shows that dialog, never in another host or outside tmux;
  it counts once the Mod sees it closed. One still open after its keys is the
  terminal's, never typed into again. Never Escape, a cancel, or Claude's settings.
  The app's devices get it as the chat's question card; the chats are told of any
  other once. Agents, the Master, schedules, Telegram, and Discord never answer one.
  The Mod looks for it with an empty `prompt.fill` at the caret, every heartbeat
  while one is known, now and then while a running turn has gone quiet; an MCP
  form opens at Claude's Elicitation hook, which returns before the form is drawn,
  and closes with its ElicitationResult.
  Claude conversation reset stays local: reject remote /new and /clear before
  input or durable reset intent; never forward them as model text. Preserve
  normal observation of local /clear. Provider-tagged OMP/Claude profiles retain
  exact launch flags and binding identity across restore without moving credentials.

## Validation

Claude launch changes also run `python3 tests/claude_trust.py`, which launches real
Claude Code into fresh folders with an isolated config and synthetic loopback model.
Claude Mod turn-lifecycle changes also run `python3 tests/claude_continue.py`, which
has real Claude Code with the installed Mod continue a turn its synthetic model cut off,
and `python3 tests/claude_subagent.py`, which checks a turn that ran a background
subagent reads idle and takes the next prompt once it ends.
Claude Mod naming changes also run `python3 tests/claude_rename.py`, which checks a
session started by hand is renamed before its first Vendetta prompt's turn ends.
Claude Mod lifecycle changes also run `python3 tests/claude_reload.py`, which checks a
session takes Vendetta input again, untouched, after its Mod is rewritten mid-turn.
They also run `python3 tests/claude_idle_reload.py`, which checks an idle session reads idle
again, untouched, after its Mod is rewritten (also while its terminal shows the transcript),
its binary is replaced, its helper exits with requests unanswered, and its worker restarts.
Bridge helper, native record, or `/proc` reading changes also run `python3 tests/claude_upgrade.py
[NEW_DIR [OLD_DIR]]`, which checks a session takes input again after its binaries are replaced
and the worker restarts (from an older build, given its release folder), after its helper is
killed, and after its records could not be written for a while, as on a full disk, reading
unknown meanwhile; idle, it keeps its activity time across the reinstall and the killed helper,
and replaced helpers' records are removed.
Bridge helper, Mod, install, or worker turn-end changes also run `python3 tests/claude_deploy.py
[OLD_DIR]`, which deploys under sessions idle, waiting on the model, and running a tool, on a Mod
from another release (or the release built in OLD_DIR): each reads its state throughout, a turn
that ends while the worker restarts is told once it is back, a send meanwhile fails cleanly, and
each takes prompts after.
Native record staleness, Claude composer reading, or idle-stop changes also run
`python3 tests/claude_stale_idle.py`, which checks a managed session whose Mod stops
reporting reads unknown marked stale, is stopped for inactivity by its last known idle,
and not while its prompt holds unsent text.
Claude Mod prompt or install changes also run `python3 tests/claude_owner_note.py`,
which checks Claude lists the `vendetta` skill and its system prompt points at it once.
In a project machine (`VENDETTA_MACHINE` set) install also writes `vendetta-pages` and
`vendetta-alerts` from the binary into the config's `skills`, beside the Mod's, leaving a link
or a same-named skill that is not ours; `tests/machines.py` checks a machine holds all three.
Claude Mod held-prompt changes also run `python3 tests/claude_held.py`, which checks a
prompt sent while the model answers or a tool runs shows above Claude's prompt within a
second, and is read once.
Claude Mod approval changes also run `python3 tests/claude_approval.py`, which has a
supervised stand-in for the app decline and approve a real Claude permission dialog.
Claude Mod permission or state changes also run `python3 tests/claude_permission.py`,
which checks an open permission dialog, the session's or a background subagent's,
reads as an approval that refuses Vendetta input, and idle once declined in the terminal,
and `python3 tests/claude_background.py`, which checks a turn that ends while its background
subagent works reads idle at once, with no working line, runs a prompt sent meanwhile, and
reads idle again after the subagent's report wakes it into a new turn.
Claude Mod usage changes also run `python3 tests/claude_usage.py`, which checks a live
session's agent_info shows its cost mid-turn and the limits its synthetic
subscription's responses reported.
Claude Mod dialog or `answer_agent_dialog` changes also run `python3 tests/claude_dialog.py`:
an app device answers Claude's mods confirmation and three MCP forms from their cards;
one only the terminal takes is told.
Claude Mod command or model-switch changes also run `python3 tests/claude_model_choice.py`,
which checks an agent moves to another model and effort idle and mid-turn, passes Claude's
switch check once a reply warmed its cache, and that a dialog the Mod cannot settle is told
as `terminal_prompt` and holds input until answered in the terminal.
Claude interrupt changes also run `python3 tests/claude_interrupt.py`, which checks a
turn is interrupted while its model answers and while its tool runs (the command
stops, as with Escape), and the session takes its next prompt; and after Escape in
its terminal, a prompt is refused as Claude holds it, then runs once one is typed there.
