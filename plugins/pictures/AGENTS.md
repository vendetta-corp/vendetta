# Pictures

The `vendetta-pictures` plugin (`draws_pictures`) and the worker's store of what it draws
(`agents::pictures`). Contract: docs/protocol.md "Pictures".

## Files

- `src/style.rs`: how a picture looks: `render(key, Slot {project, index})` → a 256×256 PNG
  and `STYLE`, its name. A new look bumps `STYLE`, so every conversation is drawn again.
- `src/main.rs`: asks `picture_targets` at start and after `agents`/`history` events, at
  most every 3 s, draws at most 32 a pass, and reports each with `picture_report`.
- `agents::pictures` (crates/agents): the worker's side: PNGs by content in
  `$STATE/pictures/`, `pictures.json` (conversation → id and style), `targets`, `report`,
  `read`, and `forget`, which `deletion::forget` calls. `Control::call_inner` marks
  `list_agents` and `list_history` entries with `picture` while the role's holder is enabled;
  `configure` sends `agents` and `history` when a reload turns it on or off.
- The app plugin shows a picture as a topic's `avatar` (`generated: true`) where the owner set
  none, and `fetch` reads a shown `gen-` id from the worker (`picture_read`).

## Behavior to preserve

- The same key and slot draw the same bytes on every host and after every restart: seed
  from SHA-256, never a random source or the clock.
- No timer polls: work follows events. Draw only what `picture_targets` lists.
- The Master's conversation never gets one; the owner's own picture always wins.

## Validation

`cargo nextest run -p vendetta-pictures`, `-p vendetta-agents pictures`, and
`-p vendetta-app avatars` (the app's chat pictures).
