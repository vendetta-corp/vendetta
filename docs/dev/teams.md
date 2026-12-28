# Teams and the manager relay

Managers, teams, mutes, and the relay of muted members' events (`agents::{teams,mutes,joining,relay,idle_members,command_feed}`, `src/worker/notifications.rs`, `workflows/default/manager.md`).

## Behavior to preserve

The owner's rules: change only when asked; add new ones here.

### Membership

- Teams are kept by conversation key (process key until the provider names one) and follow resumes. A team started under a process key joins the one its conversation already leads, never replaces it.
- An agent may have several managers, oldest first. `assign_agents` adds one, never moves a member. Each manager hears its events and may prompt, answer, mute, and release it.
- Teams nest to any depth, never in a cycle. The Master neither manages nor joins one.
- An agent another agent (never the Master) creates is a muted member of the creator's team; the creator becomes a manager if it was not. A script no agent runs creates and deletes as the agent `VENDETTA_AGENT` names (`caller`). A member's events reach its direct managers only.
- No listing, event, alert, or relay ever sees an agent created in a team without its manager or unmuted. `joining.rs` holds manager and mute in memory from just before launch until saved; readers on other threads wait for a local launch's key, at most 5 s. Another worker gets `managed_by` through the coordinator; a sandbox's host treats an agent new there since the launch began as the joining one until the sandbox answers. This holds for every create path and `place`.
- An agent releases only its own members; the owner may name any manager, or none (every team).
- `delete_agent` refuses a member another manager leads, and a manager with members.
- A member that never took a prompt has no history entry: deleting it drops it from its team once stopped; `delete` and `release` accept a key only a team holds.
- Agents a manager creates take its team's model and effort for their provider, else its workflows' `[team]` (`[workflows.default.team]` for the owner's own), unless named. The owner sets a team's in the chooser and apps; a manager sets only its own, when the owner asks.
- A new manager's first prompt, once it takes input, is its brief. Where first messages are saved, so is it, before the start, and its row says whether the manager has it (`inbox::brief_saved`): never write a second one beside it. A manager that did not ask is told of team changes through `send_message`'s guards. A refused or failed notice never undoes the change and is never retried.

### Display

- Every client shows members beneath each manager, marked with the others. One in none of its managers' projects also heads its own project's list, its team beneath, marked "Managed by" its oldest such manager (opens that chat); beneath a manager elsewhere it shows its project's name. The kit marks both (`Row.managed_by`, `Row.elsewhere`).
- A manager idle while anything beneath it, at any depth, runs, asks, needs approval, or starts is "Team working": derived once in `list_agents` (`team_working`) and shown as its state wherever status shows; its own `state` stays `idle` for delivery, idle checks, and turn ends. It is done only when its whole tree is idle. Mark: the team glyph in the running tone; Telegram and Discord topic names lead with `▷`.
- The chooser folds a team on Space (`chooser.json` `folded_teams`), the row counting what it hides and its most urgent need; `other_place` moves between a member's two rows.

### Relay and alerts

- Of a muted chat only the agent's own alerts and timers alert the owner; nothing else sounds or counts unread anywhere (the app transport sends it `quiet`).
- A muted member's finished turns, questions, approvals, errors, and exit reach each of its managers through `send_message`'s guards: one notice per manager per 20 s, its text quoted as untrusted, each reply whole within the notice's bounds, with event ages and members idle with unacted news.
- A muted member's approval also alerts the owner (only the owner answers one) and sounds in its chat: the router sends it with `set_alerting`, which transports let through a muted chat's silence, never a quiet turn's. An approval of an agent the owner muted alone does not.
- An event no manager took alerts the owner. A manager's refusal is never retried.
- Where messages are saved, an update that can't go at once waits in the manager's inbox, one stopped while idle included, and those after it are added to its row (`inbox::join`) while it is the last there: one being given takes no more, and the next gets a row of its own. As it goes, what is over is cut (`relay::left`): a question, an approval and an idle notice of a member that left the team, a reply its manager read, and all of a member that manager deleted or released itself. An unread reply, a failure, a limit and an exit of a member that is gone otherwise are still told, and all is while the teams can't be read or may be an old copy. Each part says whom it is about (`relay::About`); one without is never cut. A reply its log says the manager was told is not told again, as a worker that ended before it noted that would. The rest holds updates in memory (`bindings::HELD`).
- An update for a manager on another worker waits while that worker is out of reach (`relay/away.rs`) and is asked again under one request ID, so its manager is told once. The owner is alerted instead when that worker answers that the manager is gone, did not take it, or can't say; when the member left that team, or either worker the coordinator, meanwhile; or when it waited too long. For 3 minutes after its own start a worker answers of a manager not running that it may yet. `updates.json` never holds a title or a word. No update goes out before the link has brought the coordinator's teams. Reminders and idle notices don't wait.
- Manager updates (`Teams.team_updates`, off by default) and each manager's override (`Team.team_updates`, always explicit; a global change leaves it) live in `teams.json`; `Teams::alerts` is the effective value, read when an update is sent. A muted manager's turn is always quiet. With it on, a manager's reply to a team update alerts like any reply.
- A manager turn is quiet only if a notice started it and its updates don't alert (`quiet` on `list_agents`, until the next turn starts or a minute past its end): its reply alerts nobody unless the manager flags it (`vendetta agent notify`).
- A finished turn, question, or error a manager was told of and has not acted on (prompt, answer, interrupt, close, rename, release, deletion, or an owner prompt) brings one reminder `[teams] remind_after` later (default 15m, `off` never); a newer event replaces it. Memory only.
- A member whose turn ends with background work running reads running (`background` in the listing, or omp's journal). Managers hear it once that work ends, or `[teams] hold_background` (default 30m) after the turn's end, a worker restart between or not, naming the jobs still running; a newer event replaces it, and the next finished turn says how many it replaced. A finished turn is relayed once (`relay::first_telling`); the owner hears of it only then.
- A member idle with nothing to do (no team at work, nothing asked, not kept) past `[teams] idle_after` (default 2h) is marked `idle_member_ms`, shown on the Overview, and listed to each manager in one update per idle stretch. A manager's act on it, or `vendetta agent ack`, counts as told.
- A manager in no team that exits with members left alerts the owner; a muted one's exit tells its managers how many it left.

### Sandboxes

- A host agent's agents in a sandbox are its muted members: the host keeps that team and its mutes under the wrapped keys (`sandboxes/route.rs` `in_host_teams`), and answers calls about it.
- Their events reach managers and the owner from the sandbox's own activity feed alone (`link::take_activity`, routed as hook records), never the host's listing. Replies a host manager reads through the link count as read (`route::note_read`).
- An owner's mute of a sandbox agent in no host team is the sandbox's; host alerts read it from the activity entry's route (`notifications.rs` `muted_there`).
- A sandbox's own managers lead only agents there.

## Validation

`world::team_create` holds the team change back with `VENDETTA_TEST_JOIN_HOLD_MS`.

### Managing

- Briefs: scope, worktree, checks; team model/effort defaults. One heavy job at a time; never `commit -a` while members edit.
- Merge: review risky areas first.
- Security findings private.
