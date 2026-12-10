# Claude

Rules for the Claude Mod (`plugins/harness-claude/integrations/`), its helper and installer (`plugins/harness-claude`), and the worker's side of native bridges (`agents::native`, `crates/harness/src/native.rs`).

## Files

- `plugins/harness-claude` (`vendetta-harness-claude`): `bridge` is the exact-root helper the Mod starts (`src/bridge.rs`), `install` installs the Mod (`src/install.rs`); a failing helper writes why to the state folder's `native-failures.log` (`native::record_failure`), which the worker logs. `plugins/harness-claude/integrations/`: the native Claude Mod and its guarded prompt/question/task APIs.
- `integrations/master`: the Master's launcher, Claude's native UI with no MCP servers; `master_command` writes it to Vendetta's state directory (`tests/claude_master.py`).
- `src/shared.rs`: the `claude-shared` service: sessions reloaded for what the admin shares, own names, notes (`plugins/claude-proxy/AGENTS.md`).
- `src/lib.rs`: Claude as the worker's harness plugin: transcripts, resume, usage and account limits (`usage.rs`, live limits merged from the Mod's readings), models, slash commands, workspace trust, and its composer as its terminal shows it (`composer.rs`).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- Claude uses the official native Mod API, not a replacement headless client.
  The helper must be a verified direct child of the exact native root process.
  Root rendering cannot overwrite active turns/tools; stale state never grants
  input or shutdown. Acknowledgments require native effects, not helper dispatch.
  An open permission dialog, the root's or any subagent's, background ones
  included, reads as an approval from Claude's PermissionRequest until the call
  it asks about ends or its loop's turn does; it is observed, never answered. A call auto mode lets run reads running (`tool.run`).
  A turn that ends while any background work it started runs reads running until
  that work ends (issue 24; owner, 2026-12-01): the owner hears it finished only
  then, its managers at once, naming the work still running, and not again when it
  ends (owner, 2026-12-02); it still takes prompts as its idle main loop does. The
  Mod reports the work (`background`); the helper adds each background shell it
  finds running under Claude that the Mod does not name (a Mod a deploy reloaded
  knows nothing of earlier turns), writes the loop's own state with it, and the
  worker shows the ended turn running from its end
  (`HookRecord::background_shown`). `vendetta_harness::status` alone judges it: subagents Claude lists as working, and every task its Stop names count,
  started in the background or moved there. A server does not: a background shell whose own command holds a
  listening TCP socket, itself or a process at most three levels below the shell
  (`npm run dev` → sh → node; owner, 2026-12-01), never one deeper under another
  program (a test run's worker) nor a Unix or UDP socket; judged a server once a
  listener held 5 s and work again once none has for 5 s, so it never flaps. The
  helper alone judges it each second from `/proc` (`vendetta_harness::serving`),
  finding the shell as Claude's child whose output is `tasks/<id>.output`; never
  from command text; Linux only, elsewhere every shell counts. Never carve out
  another kind without asking the owner. A subagent's report, or Claude's notice
  that a shell or watch ended, waking it is an ordinary new turn, whose Stop
  names what still runs. The
  calls in flight of working subagents join its tool calls, as a shown line only.
  Claude's own forks never count.
  Those subagents, each with its task, type, model, start, and newest calls, go
  to the apps as `subagents` whatever the main loop's state: display only, never
  the session's state.
  After Escape in its terminal Claude drops the Mod's prompts until someone
  types there; Vendetta refuses with that reason and never works around it.
  A live session's cost and its account's limits come from its Mod's reading
  of what Claude's status line shows, figures only.
  Mid-turn prompts are held in native session state (`$.state`), join the next root
  tool result exactly once, and fall back to Claude's own queue at turn end or reload;
  a mid-turn slash command Claude knows is held with them, never joins a tool result,
  and runs through Claude's command API at turn end or reload, in order, so the
  session keeps taking Vendetta input (Claude's run of a command queued behind
  a turn settles only once it has run);
  one run idle still running 4.5 s with no dialog (`/compact`) is accepted, and what
  comes until it has run is held, in order, then goes (owner, 2026-12-02);
  a turn Vendetta interrupts keeps them out of its refused tools' results, so they run
  as the next turn (the apps' Send now). An interrupt holds until its turn ends: a call
  queued behind the refused ones, or streamed after them, is refused before it starts;
  until then a band above Claude's prompt shows them, marked sent from Vendetta.
  The Mod reports each accepted prompt read once it joins or enters Claude's input, and
  dropped when Claude refuses it (after Escape), by its command id; never sent again.
  The owner withdraws a held prompt or command (`withdraw`) only while it is still held,
  by the same versioned write a join or flush races with; it reads cancelled, never runs.
  A helper restart or a stale Mod is never activity: an unknown record keeps the
  last known state's time, the next helper carries it, and an upgraded
  one's state reads until the next reports.
  A reloaded Mod takes up the idle main loop the one before it settled in the same
  Claude process, kept in the session, unless a turn or any activity came since;
  never at startup or a resume. At startup or a resume, the band Claude drew
  above its prompt before the start settled, idle, counts once it has, unless
  anything came since: Claude draws it again only when its props change.
  The Mod reports with no event to wake it (an idle session may see none for days): a session it could not read when an event bound it is bound by
  its heartbeat, each of its timers arms the other again once Claude has ended
  it, and a heartbeat whose native call never settles is left behind.
  A reloaded Mod's helper ends the live one before it, its root's child,
  pinned: Claude keeps an old Mod while it holds a call.
  An upgrade replaces the helper at once while Claude keeps a running Mod until
  its turn ends: the helper reads a Mod a release older or newer, ignoring unknown
  fields and leaving out a part it cannot read, so a session stays linked.
  Commands expire without replay; reloads, session changes, and process replacement
  invalidate pending work. An AskUserQuestion answer's note goes in Claude's
  `annotations[question].notes`, a multi-select's words after its picks; one the
  question cannot take settles `invalid`, the question still open. Question cancellation requires confirmed native abort
  and tool settlement. Persist only lifetime/ownership metadata, never question,
  task, or prompt contents. Task snapshots require successful complete native
  results; unknown is not empty. Installation never changes authentication,
  permission policy, trust, or unrelated plugins. Managed Claude launches pre-accept
  workspace trust for the launch's git root (or directory) through Claude's
  documented `hasTrustDialogAccepted` entry, under Claude's config lock, making a
  missing `~/.claude.json` (0600), and mark first-run onboarding done
  (`hasCompletedOnboarding`) only where it is absent: a host whose login is the
  coordinator's never runs Claude by hand, and its theme picker would hold the
  launch (tests/fleet_vm.py). On any failure Claude asks as usual. Never answer trust dialogs. The owner, alone, may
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
  a dialog holds Claude's keys settles `terminal` (`terminal_prompt`), as does
  one sent while it does, never queued behind it.
  A dialog the Mod did not raise (Claude's own confirmations, drawn as
  AskUserQuestion with no model call; MCP elicitations; one covering a quiet
  running turn or a sent prompt) is published as `dialog`, its question
  and options when it can tell, read `input`. No Mod API answers one: where its
  terminal takes keys (`answer`: a digit for a one-question single-choice
  confirmation; an MCP form of no fields, or one plain choice, text, or checkbox
  field, the box as the Mod read it; else read off the screen, `blocker.rs`: a
  numbered option's digit, or Esc) the owner alone answers it from a chat
  (`answer_agent_dialog`, supervised plugins and the chooser only; owner,
  2026-12-04). The worker types the keys into the agent's tmux pane through its
  pinned-pane guard, only once its screen has shown that dialog past the 150 ms
  after drawing in which Claude refuses keys, never elsewhere; it counts once
  the Mod sees it closed. One still open after its
  keys is the terminal's, never typed again. Esc is typed for the owner's
  tap alone, and unasked only on a view that only shows (`/mcp`, settings)
  when the owner's message comes, which then goes. Never Claude's settings.
  Agents, the Master, and schedules never answer one or close a panel.
  The Mod looks for it with an empty `prompt.fill` at the caret, every heartbeat
  while one is known, now and then under a quiet running turn; an MCP form
  opens at Claude's Elicitation hook, before it is drawn, and closes at its
  ElicitationResult.
  A final reply whose `vendetta://` links open nothing (the worker's `check_links`,
  3 s in all, any failure passing) is sent back once per turn through Claude's Stop
  hook, so the turn goes on and ends once; another Stop hook's block (this repository's
  for uncommitted edits) keeps its text, the links' after it. The transcript reader holds
  every final until Claude's `turn_duration` (at most 5 s) and skips one sent back, for
  links or uncommitted edits, so only the fixed reply reaches the owner.
  A `vendetta.toml` a Write or Edit wrote is checked (`check_project_file`, 3 s, any
  failure silent); its error joins the tool's result through PostToolUse context.
  A main-loop turn that ends on StopFailure `rate_limit` reads limited until the next turn
  starts, with Claude's words for the helper to read the reset from; it is never continued.
  One that ends on StopFailure `authentication_failed`, or with Claude's words asking for
  /login, reads `auth_failed` until the next turn starts, never continued; the helper says
  whether the login file (`$CLAUDE_CONFIG_DIR/.credentials.json`) was written after the
  process started (`login_renewed`), judged from its time alone, never its contents.
  A built-in that opens a panel never runs from Vendetta (owner, 2026-12-04): an
  info-only one run bare is answered from what the Mod reads (`hooks/answers.js`,
  `output`), the rest refused unrun with one line.
  Claude conversation reset stays local: reject remote /new and /clear before
  input or durable reset intent; never forward them as model text. Preserve
  normal observation of local /clear. Provider-tagged OMP/Claude profiles retain
  exact launch flags and binding identity across restore without moving credentials.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

Each kind of change also runs the live Claude checks `validation.md` names: read it
before you report or merge here.
