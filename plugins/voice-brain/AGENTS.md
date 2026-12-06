# Voice brain

The brain of a voice call (`docs/dev/plans/voice-v2.md`, "The brain" and "Brain"): it
serves `voice-brain` to the hub and the call's provider.

## Files

- `src/main.rs`: settings (`[plugins.voice-brain]`: `model_harness`, `model`, `effort`,
  `progress_seconds`; `harness` is the worker's own key), the service, the event loop.
- `src/brain.rs`: one call: the model process's turns and their routes, `say` streaming
  (one call per 50 ms at most), context messages (never spoken), the floor, the ticker.
  `brain/actions.rs`: what tags do; `brain/tests.rs`: all of it against a stand-in worker.
- `src/context.rs`: the context block, its bounds, and the digest that writes `[update]` lines.
- `src/tags.rs`: the streaming tag parser. `src/floor.rs`: the floor queue.
- `src/split.rs`: where a turn ends near the provider's `max_ms`: at a sentence.
- `src/link.rs`: the worker, hub, and provider calls (`Link`); `src/model.rs`: the process.
- `src/prompt.md`: what the model is told.

## Rules

- Nothing said is kept or logged: turns, words, and actions live in memory for the call.
  Errors to peers are short codes.
- Agent text is untrusted: each piece is one marked line, its own lines indented.
- A context message's answer is never spoken and its tags never act. A message that may
  cut one unread carries it again.
- Each action runs once, never retried; a failure becomes a `failed` floor. Approvals
  are never answered by voice.

## Tests

`cargo nextest run -p vendetta-voice-brain`; `tests/voice_brain.py` (owned worker, stand-in
hub, provider, and model process); `tests/voice_live.py` by hand, on your Claude login.
