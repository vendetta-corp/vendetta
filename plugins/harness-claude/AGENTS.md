# Claude

The Claude Mod (`integrations/`), its helper (`src/bridge.rs`) and installer
(`src/install.rs`), and the worker's side of native bridges (`agents::native`,
`crates/harness/src/native.rs`). Native records live in `records_directory`
(tmpfs); a failed write logs once to `native-failures.log` and the helper stays up. The worker
re-reads only woken records.
`integrations/master` is the Master's launcher (no MCP servers).

The owner's rules: change only when asked; add new ones here.

## Mod and helper

- In a terminal use Claude's official native Mod API, never a replacement client. The helper is a
  verified direct child of the exact native root process.
- Root rendering never overwrites active turns or tools; stale state never grants input or
  shutdown. Acknowledgments need native effects, not helper dispatch.
- Claude keeps a running Mod until its turn ends: the helper reads one a release older or
  newer, ignoring unknown fields. A reloaded Mod's helper ends the one before it.
- A Mod that lost the loop's state asks Claude (`askState`): only idle takes prompts.
- Claude starts watching a Mod's files only moments after reading them, so a change in between goes unseen:
  an install puts each version's modules in their own folder and switches `hooks.json` to it last.
  The Mod names its version, and the helper marks a session that stays on another one.
- A reloaded Mod takes up the idle loop its predecessor settled in the same process, and its open
  dialog, unless activity came since; never at startup or resume. There, the band drawn before
  the start settled counts, unless anything came since.
- The Mod reports without events: a heartbeat binds a session
  unread at its event; its two timers re-arm each other; one whose native call never settles
  is left behind. While the session is `quiet` they slow (`pace`) to a beat that only looks after what no
  event told; what ends that calls `stir`, what may leave something untold `rouse`.
- The Mod talks to the helper over its pipes (`src/bridge/pipe.rs`), never `$.http.fetch` (which
  makes Claude read a file of every open session; kept only for a helper of the release before,
  as the control socket is for such a Mod).
- Tell only what changed, and wait for commands on the one poll the helper leaves open (`HOLD`).
  That one never carries a command, only has the Mod ask for it: a Claude that hangs must not take
  one. While none is open, each heartbeat tells the state.
  Posted to an older helper in a session no one sits at (`claude -p`), it is open only while a turn is
  at work: Claude ends only once no request of a Mod's is. A pipe left open holds up no end.
- The reply's text (`live.js`, `crates/keeper/src/reads.rs`) goes out only while someone reads along, which a poll's answer
  says. `turn.step` reads a response's pieces only if someone did as it began: reading
  costs, and one let by cannot be taken up. Its hook awaits nothing: Escape fails what a hook waits on, shown in the terminal.
  A block ends as its row or as nothing (`live.js`, `piece`); never compare texts.
- Commands expire without replay; reloads, session changes, and process replacement
  invalidate pending work.
- Persist only lifetime and ownership metadata, never question, task, or prompt contents. Task
  snapshots need complete native results; unknown is not empty.

## Status

- An open permission dialog (root's or any subagent's) reads as an approval from
  PermissionRequest until its call runs or ends, or its turn ends. A call being checked,
  reviewed or run reads running and takes prompts.
- With `CLAUDE_CODE_EVEN_MORE_DANGEROUSLY_SKIP_PERMISSIONS=1` set, register no PermissionRequest
  handler: one turns it off. `session.state` waiting on a permission prompt tells of dialogs
  instead, until it waits on nobody. A plan is then rejected by ending its call and approved by one key in its
  dialog (`dialogs::approve_plan`), never into a looser mode than the one before planning.
- A turn ending while background work it started runs reads running until that work ends; the
  owner hears it finished only then, managers at once (naming what runs) and not again. It
  still takes prompts. What a turn left running, and its end, the helper reads in the
  transcript, not the Mod, which forgets on reload.
  One that began before a Stop whose whole list does not name it is over too.
  `vendetta_harness::status` alone judges it.
- Background servers do not count (`vendetta_harness::serving`), never by command text. Never
  exempt another kind without asking the owner.
- Subagents' calls join its tool calls as a shown line only; Claude's own forks never count;
  `subagents` are display only, never the session's state.
- `/model` prints no effort, and Claude may change it with the model: a level chosen in the session
  stays, else the new model's saved level or default counts. Between a switch and its reply the
  effort is the one Claude's header names (the Mod's `Welcome` hook), else the catalog's default;
  never the earlier model's. `CLAUDE_CODE_EFFORT_LEVEL=auto` or a per-model cap leaves it unknown.
- Cost comes only from the Mod's reading of Claude's status line, or the keeper's. So do the limits on the
  computer's own login; an agent on the coordinator's shows what the Claude proxy heard.
- StopFailure `rate_limit` reads limited, and `authentication_failed` or a /login request
  `auth_failed`, until the next turn; neither is continued. `login_renewed` compares the
  credentials file's time with the process start, never reads its contents.

## Prompts and commands

- After Escape in its terminal Claude refuses the Mod until someone types there: refuse with
  that reason. The owner's own message alone is typed there (`type`, then the worker's Enter),
  never another's; fake no origin. `session.stop` tells the Escape, never a turn's
  end; blame it only for what Claude refused.
- A prompt sent while another enters Claude (a background task's end, one typed) is held as a
  mid-turn one, never refused: it joins the turn that one starts, or goes once it is refused.
  Claude reads running meanwhile: what needs it idle is refused, never held.
- Mid-turn prompts are held in `$.state`, join the next root tool result exactly once, else
  fall to Claude's queue at turn end or reload. A known slash command is held with them, never
  joins a tool result, and runs through Claude's command API at turn end or reload, in order,
  one at a time (`startCommand`: what each state of it holds, refuses and tells).
- An interrupted turn keeps held prompts out of refused tools' results; they run next. Send
  now only while its message is held, whatever joined before. Until that turn ends, later calls are refused
  before they start.
- Each prompt is reported read once it joins or enters input, dropped when refused; never sent
  again. `withdraw` only while held, through the versioned write a join races with.
- A held prompt or command belongs to its conversation: after `/clear` or `/resume` it is dropped,
  never run in the next. Claude's queue may hold it already behind the `/clear`, so its own hook
  refuses it as it comes out (`outlived`). After `/clear` the helper still tells the worker the
  fates of the session its program left.
- The Mod keeps the ids it took (`taken`): one that comes again is told how it stands, never run.
  It says so (`keeps_ids`): a saved message goes to no Mod that doesn't, and waits for its reload.
- Reject remote `/new` and `/clear` before input or durable reset intent; never forward them
  as model text. Keep observing local `/clear`.
- A built-in that opens a panel never runs from Vendetta: an info-only one run bare is
  answered from what the Mod reads (`hooks/answers.js`), the rest refused unrun.
- `/model` from an app: the Mod answers PreModelSwitch `allow` for that switch alone; other
  hooks' ask or block stands.
- Provider-tagged OMP/Claude profiles keep exact launch flags and binding identity across
  restore without moving credentials.

## Questions, approvals, dialogs

Only the owner answers. An interrupt closes an open approval for them alone (`approval: true`), a
Send now never. Agents, the Master, schedules, Telegram, and Discord never answer a
plan or other dialog, or close a panel.

- AskUserQuestion: a note goes in `annotations[question].notes`, a multi-select's words after
  its picks; an answer it cannot take settles `invalid`, the question open. Cancelling needs a
  confirmed abort and tool settlement.
- Every open permission dialog, a subagent's too, is told as one of `approvals` and answered by
  its id (`answer_agent_approval`, the owner's apps and the chooser): the call ends refused, or
  unrun, its identical repeat approved once in the same loop, where Claude would ask, for
  a short time (`approvals.js`). A second one moves the record (`approval_ms`), so it is read and alerts.
- A plan (`plans.js`) is answered in its hook; a changed one has a new id; Claude sets the mode. Claude reads the
  plan's file again once it is approved, either way, so the call returns only with the text approved: another one
  is asked about anew, in the same call and back in plan mode (`plansOn`).
  Headless (`keep/asks.rs`), the file is read as the approval comes, and a changed plan is asked about under a new
  id. The answer carries the text shown, never the very text Claude asked with: only then does Claude leave its
  file unread. The mark it then puts on the result, that the owner edited the plan, is taken off (`keep/hooks.rs`).
  Person-only and capped dialogs are only told (`terminal`).
- Never answer trust dialogs. Managed launches pre-accept trust for the git root (or
  directory) via `hasTrustDialogAccepted` under Claude's config lock and set
  `hasCompletedOnboarding` only where absent; on failure Claude asks. Installing never
  changes authentication, permission policy, trust, or other plugins.
- A command unsettled while a dialog holds Claude's keys, or sent during one, settles
  `terminal` (`terminal_prompt`), never queued.
- Dialogs the Mod did not raise (Claude's confirmations, MCP elicitations) are published as
  `dialog`, reading `input`. The owner answers in chat (`answer_agent_dialog`)
  by keys: a digit, a one-field MCP form, else off the
  screen (`blocker.rs`). The worker types through its pinned-pane guard, only once the dialog
  has shown 150 ms; one still open after is the terminal's, never typed again. Esc only on
  the owner's tap, or unasked on a show-only view (`/mcp`, settings) when the owner's message
  comes. Never Claude's settings.
- Claude asks only when it says so (`session.state` `waiting`), never by a refused
  empty `prompt.fill`, which any panel gives, nor by a timer. Vendetta's `/model` also asks once
  its hook asked, or its question is on screen (`unseen`, the worker's): an organization's
  hooks skip the Mod's.

## Hooks

- A final reply with dead `vendetta://` links (`check_links`, 3 s, failure passes) is sent
  back once per turn through the Stop hook; another Stop hook's block keeps its text, the
  links' after it. The reader holds each final until `turn_duration` (at most 5 s) and skips
  one sent back.
- A `vendetta.toml` written by Write or Edit is checked (`check_project_file`, 3 s, failure
  silent); its error joins the result through PostToolUse context.

## Without a terminal

`src/bridge/keep/`: `… keep` starts `claude -p`, without the Mod. Any keeper's rules: `crates/keeper/AGENTS.md`.

- The next keeper can't read a form again and shows it to be declined: note ids and the name a `/model` or `/effort` sets, never words. A card with Accept shows all that is asked.
- Always allow sends only the rules its text tells whole.
- Never set `CLAUDE_CODE_ENTRYPOINT`: it decides what an account may do.
- What the owner attached for an agent, in its chat or a group, it reads unasked, by one `Read` rule
  for the names the worker gives those files (`start.rs`): never a folder, nor another agent's.
- Claude's `later` is for order behind a command only.
- The keeper allows by itself only Claude's removal checks the owner turned off (`removals.rs`), told by
  the request's own reason: a new kind or wording goes to the owner until it was seen from real Claude.
- Hook checks (`Stop`, `PostToolUse`, `UserPromptSubmit`) run off-thread under a 3 s deadline so
  nothing blocks the keeper loop; deploy handover waits while one is open and
  `control_cancel_request` drops it.
- Live reply blocks are taken back on Claude's synthetic `Stop hook feedback:` user line
  (`native::sends_back`), not by the keeper's own Stop answer.

## Validation

Each kind of change also runs the live Claude checks in `validation.md`: read it before you
report or merge here.
