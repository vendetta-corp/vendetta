# A new agent's chat

Owner request, 2026-11-18: Create opens the new agent's chat at once, and everything else
comes in there, never a stuck or unknown screen. The contract is
[A new agent's start](../../app-protocol.md#a-new-agents-start).

## Rules

`agents create` replies at once with the chat, which the apps open; the agent starts after, and the chat's `start` shows each phase until it is ready, a failure with Retry in that same chat. Clients never guess the new chat or wait on the start: they render `start` through the kit's `start_view`. The router binds the agent to that chat through `Transport::opened_for`, the owner's exception (2026-11-18) to `crates/chat-router/AGENTS.md`'s rule of creating topics only once a conversation is known: matched exactly by the launch's server, pane, provider, and process or conversation key, never by name or folder, and holding adoption only while that launch has no receipt yet. A topic bound so reads its replies from the agent's process start (`read_agent_messages` `since_start`), never the transcript's end: the first message goes once the agent takes input, which may be before the router sees the agent, most often for another worker's agent through the coordinator, and its reply must still come. A chat the app still holds for a conversation that no topic binds, as after the router's state was reset, is offered back by the `fleet_key` it saved (`Opened::Adopt`): bound again with its replies from the transcript's end, never a second chat. Harnesses declaring `reads_since_start` read so (Claude, OMP, Codex); others baseline at the end. Until the router binds it, a ready chat's process is asked after (`process_gone`, to another worker's through the fleet): one that exited first leaves the chat reading exited, never idle (`LaunchRecord::exited`). `plugins/app/src/app/starting.rs` holds the starts. `fixtures/kit/fast_create.json` scripts a starting chat, one becoming ready, a failed one, a retried one, and a manager's, for `cargo test -p vendetta-kit` and the apps' mocks.

A starting chat, or one ready but not yet bound, answers `/read` and `/status` itself
(`app_server/starting.rs`'s `read_starting`): reading only, never input, since `needs_you`
is when the owner most needs to see the terminal.

## Files

- `plugins/app/src/app/starting.rs`: each start's saved phase and choices (never the first
  message; its row, on the agent's computer, is found by the chat's id), the launch the router binds by, and `opened_for`.
- `plugins/app/src/app_server/starting.rs`: create, the start's thread (`create_agent
  {check_only}`, then `{defer_prompt}`, then bounded `deliver_first` calls), retry, and
  deleting a starting chat; `resume` goes on after a restart with a start whose first message is saved.
- `crates/chat-router/src/topics.rs` (`adopt`) and `transport.rs` (`Transport::opened_for`,
  `Opened`).
- `src/control/methods/launch.rs` and `src/control/methods.rs` (`deliver_first`).
- `crates/kit/src/start.rs` (`start_view`) and `fixtures/kit/fast_create.json`.

## Validation

A new agent's start is tested in the plugin's `starting.rs` against a stand-in worker, and
the worker's first message in `world::create_photos`. `python3 tests/app_fast_create.py`
(nightly) has an owned
worker and the real plugin open a new agent's chat at once, see it go from starting to ready with its
first message taken once and the agent bound to that chat, and a stand-in that exits early fail the
start, then Retry start it again in the same chat.
