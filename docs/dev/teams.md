# Teams and the manager relay

Rules for managers, teams, mutes, and the relay of muted members' events (`agents::{teams,mutes,joining,relay,idle_members,command_feed}`, `src/worker/notifications.rs`, `workflows/default/manager.md`). The rest of the agents area: `agents.md`.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here.

### Membership

- Teams are kept by conversation key (process key until the provider names one) and follow resumes. A team started under a process key joins the one its conversation already leads, never replaces it.
- An agent may have several managers, oldest first. `assign_agents` adds one, never moves a member. Each manager hears its events and may prompt, answer, mute, and release it.
- Teams nest to any depth, never in a cycle. The Master neither manages nor joins one.
- An agent another agent (never the Master) creates is a muted member of the creator's team; the creator becomes a manager if it was not. A script no agent runs creates and deletes as the agent `VENDETTA_AGENT` names (`caller`). A member's events reach its direct managers only.
- An agent created in a team is in it from its start: no listing, event, alert, or relay ever sees it without its manager or unmuted. `joining.rs` holds manager and mute in memory from just before launch until saved; readers on other threads wait for a local launch's key, at most 5 s. Another worker gets `managed_by` through the coordinator; a sandbox's host treats an agent new there since the launch began as the joining one until the sandbox answers. This holds for every create path and `place`.
- An agent releases only its own members; the owner may name any manager, or none (every team).
- `delete_agent` refuses a member another manager leads, and a manager with members.
- A member that never took a prompt has no history entry: deleting it drops it from its team once stopped; `delete` and `release` accept a key only a team holds.
- Agents a manager creates take its team's model and effort for their provider, else its workflows' `[team]` (`[workflows.default.team]` for the owner's own), unless named. The owner sets a team's in the chooser and apps; a manager sets only its own, when the owner asks.
- A new manager is briefed once, as its first prompt, after it takes input. A manager that did not ask is told of team changes through `send_message`'s guards. A refused or failed notice never undoes the change and is never retried.

### Display

- Every client shows members beneath each manager, marked with the others. A member in none of its managers' projects also heads its own project's list with its team beneath, marked "Managed by" its oldest such manager (opens that chat); beneath a manager elsewhere it shows its project's name. The kit marks both (`Row.managed_by`, `Row.elsewhere`).
- A manager idle while anything beneath it, at any depth, runs, asks, needs approval, or starts is "Team working": derived once in `list_agents` (`team_working`) and shown as its state on every surface that shows status. Its own `state` stays `idle` for delivery, idle checks, and turn ends. A manager is done only when its whole tree is idle. Mark: the team glyph in the running tone; Telegram and Discord topic names lead with `▷`.
- The chooser folds a team on Space (`chooser.json` `folded_teams`), the row counting what it hides and its most urgent need; `other_place` moves between a member's two rows.

### Relay and alerts

- A muted agent alerts the owner only through its own alerts and timers. Nothing else from a muted chat sounds or counts unread anywhere (the app transport sends it `quiet`).
- A muted member's finished turns, questions, approvals, errors, and exit reach each of its managers through `send_message`'s guards: one notice per manager per 20 s, its text quoted as untrusted, each reply whole within the notice's bounds, with event ages and members idle with unacted news.
- A muted member's approval also alerts the owner (only the owner answers one) and sounds in its chat: the router sends it with `set_alerting`, which transports let through a muted chat's silence, never a quiet turn's. An approval of an agent the owner muted alone does not.
- An event no manager took alerts the owner. A manager's refusal is never retried.
- An update for a manager on another worker waits while that worker is out of reach (`relay/away.rs`), a restart of either worker between or not, and is asked again under one request ID, so its manager is told once. The owner is alerted instead when the manager's worker answers that it is gone or did not take it or can't say whether it did, when the member left that team meanwhile, when that worker left the coordinator or this one did, or after 20 h; of a question or an error its agent still stands at, after 1 h. For 3 minutes after its own start a worker answers of a manager not running that it may yet, and is asked again. `updates.json` keeps the member, its project and provider, the kind of event, its time and its reply's anchor, never a title or a word: after a restart they are read again. The owner is alerted of one that can't be read. What a restart leaves to alert the owner of stays in it until a plugin takes alerts, 10 s after the start at the earliest, and is dropped after 20 h. No update goes out before the link has brought the coordinator's teams. Reminders and idle notices don't wait.
- Manager updates (`Teams.team_updates`, off by default) and each manager's override (`Team.team_updates`, always explicit; a global change leaves it) live in `teams.json`; `Teams::alerts` is the effective value, read when an update is sent. A muted manager's turn is always quiet. With it on, a manager's reply to a team update alerts like any reply.
- Unless its updates alert, a manager turn a notice starts is quiet (`quiet` on `list_agents`, until the next turn starts or a minute past its end): its reply alerts nobody unless the manager flags it (`vendetta agent notify`). A turn anyone else prompts is never quiet.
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
- Cleanup: delete member, then remove worktree/`target/` (never with live cwd). Security findings private.
