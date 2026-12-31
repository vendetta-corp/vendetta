# Teams and the manager relay

Managers, teams, mutes, and the relay of muted members' events (`agents::{teams,mutes,joining,relay,idle_members,command_feed}`, `src/worker/notifications.rs`, `workflows/default/manager.md`).

## Behavior to preserve

### Membership

- A team started under a process key joins the one its conversation already leads, never replaces it.
- An agent may have several managers, oldest first. `assign_agents` adds one, never moves a member. Each manager hears its events and may prompt, answer, mute, and release it.
- Teams nest to any depth, never in a cycle. The Master neither manages nor joins one.
- An agent another agent (never the Master) creates is a muted member of the creator's team; the creator becomes a manager if it was not. A script no agent runs creates and deletes as the agent `VENDETTA_AGENT` names (`caller`). A member's events reach its direct managers only.
- No listing, event, alert, or relay ever sees an agent created in a team without its manager or unmuted (`joining.rs`; another worker gets `managed_by` through the coordinator). This holds for every create path and `place`.
- An agent releases only its own members; the owner may name any manager, or none (every team).
- `delete_agent` refuses a member another manager leads, and a manager with members.
- A member that never took a prompt has no history entry: deleting it drops it from its team once stopped; `delete` and `release` accept a key only a team holds.
- Unless named, model and effort of agents a manager creates are its team's for their provider, else its workflows' `[team]` (`[workflows.default.team]` for the owner's own). The owner sets a team's in the chooser and apps; a manager sets only its own, when the owner asks.
- A new manager's first prompt, once it takes input, is its brief. Where first messages are saved, so is it, before the start, and its row says whether the manager has it (`inbox::brief_saved`): never write a second. A manager that did not ask is told of team changes through `send_message`'s guards. A refused or failed notice never undoes the change and is never retried.

### Display

- Every client shows members beneath each manager, marked with the others. One in none of its managers' projects also heads its own project's list, its team beneath, marked "Managed by" its oldest such manager (opens that chat); beneath a manager elsewhere it shows its project's name. The kit marks both (`Row.managed_by`, `Row.elsewhere`).
- A manager idle while anything beneath it, at any depth, runs or starts is "Team working"; a member that waits on a person is not at work. Derived once in `list_agents` (`team_working`) and shown as its state wherever status shows; its own `state` stays `idle` for delivery, idle checks, and turn ends. It is done only when its whole tree is idle. Mark: the working ring with a dot inside, which every manager's ring has while anyone beneath it is at work, its own turn included (`RowLook.team`); a disc that asks, waits for a limit or is ready stays as it is. The chooser marks managers by an icon of their own. Telegram and Discord topic names lead with `▷`.
- The worker alone says whom an idle manager's team waits for or works through, and what that member needs (`team_member`, `Teams::member`): one waiting on a person first. Clients show its words as they come and open that member on a tap.
- The chooser folds a team on Space (`chooser.json` `folded_teams`), the row counting what it hides and its most urgent need; `other_place` moves between a member's two rows.

### Relay and alerts

- Of a muted chat only the agent's own alerts and timers alert the owner; nothing else sounds or counts unread anywhere (the app transport sends it `quiet`).
- A muted member's finished turns, questions, approvals, errors, and exit reach each of its managers through `send_message`'s guards: one notice per manager per 20 s, its text quoted as untrusted, each reply whole within the notice's bounds, with event ages and members idle with unacted news.
- A muted member's approval also alerts the owner (only the owner answers one) and sounds in its chat: the router sends it with `set_alerting`, which transports let through a muted chat's silence, never a quiet turn's. An approval of an agent the owner muted alone does not. A harness's own sign-in or setup screen (`owner_only`) is alerted the same way, and the managers' notice says only the owner can complete it.
- An event no manager took alerts the owner. A manager's refusal is never retried.
- Where messages are saved, an update that can't go at once waits in the manager's inbox, that of one stopped while idle too, and later ones join its row (`inbox::join`) while it is the last there and not being given; else the next gets its own. As it goes, what is over is cut (`relay::left`): a question, an approval and an idle notice of a member that left the team, a reply its manager read, and all of a member that manager deleted or released itself. An unread reply, a failure, a limit and an exit of a member gone otherwise are still told, and all is while the teams can't be read or may be an old copy. Each part says whom it is about (`relay::About`); one without is never cut. A reply its log says the manager was told is not told again. Elsewhere updates are held in memory (`bindings::HELD`).
- An update for a manager on another worker waits while that worker is out of reach (`relay/away.rs`) and is asked again under one request ID, so its manager is told once. The owner is alerted instead when that worker answers that the manager is gone, did not take it, or can't say; when the member left that team, or either worker the coordinator, meanwhile; or when it waited too long. For 3 minutes after its start a worker says of a manager not running that it may yet. `updates.json` never holds a title or a word. No update goes out before the link has brought the coordinator's teams. Reminders and idle notices don't wait.
- Manager updates (`Teams.team_updates`, off by default) and each manager's override (`Team.team_updates`, always explicit; a global change leaves it) live in `teams.json`; `Teams::alerts` is the effective value, read when an update is sent. A muted manager's turn is always quiet. With it on, a manager's reply to a team update alerts like any reply.
- A manager turn is quiet only if a notice started it and its updates don't alert (`quiet` on `list_agents`, until the next turn starts or a minute past its end; a turn that ended before the notice went is not it, `relay::marked_after`): its reply alerts nobody unless the manager flags it (`vendetta agent notify`).
- A turn a group gave its member is quiet too, for the owner and the member's managers, while the message log's last message to the agent is that prompt alone (`message_log::turns::is_quiet`): nothing is marked, so a restart changes nothing. The log may lag behind the transcript: a turn that is over is quiet only once all of that is read, and one that runs after the prompt had its answer too (`turns::mark_quiet`). An alert too many is better than one lost. Questions, approvals, errors and limits alert as ever.
- A member whose turn ends with background work running reads running (`background` in the listing, or omp's journal). Managers hear it once that work ends, or `[teams] hold_background` (default 30m) after the turn's end, across worker restarts, naming the jobs still running; a newer event replaces it, and the next finished turn says how many it replaced. A finished turn is relayed once (`relay::first_telling`); the owner hears of it only then.
- The windows that keep the owner from hearing one event twice (`notifications.rs` `HOLD`, `REPEAT`) hold no finished turn back from managers: one that began after the last told end goes to them alone (`managers_only`), with the reply it had before the next turn began. A turn that only paused has kept its start.
- `REPEAT` holds back only the same event told twice (never another kind, nor a question, approval or limit after its agent went on from the last one or opened another approval beside it), and the owner's alert for a turn that finished soon after another.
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
