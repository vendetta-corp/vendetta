# Pictures

The `vendetta-pictures` plugin (`draws_pictures`) and the worker's store of what it draws
(`agents::pictures`). Contract: docs/protocol.md "Pictures".

## Files

- `src/style.rs`: how a picture looks: `render(key, Slot {project, index})` → a 256×256 PNG
  and `STYLE`, its name. A new look bumps `STYLE`, so every conversation is drawn again.
  Its reference is `styleB` in `docs/dev/plans/avatars-styles.html`; `style/tests.rs` holds
  that generator's values for sample keys, so change both together.
  `examples/samples.rs` draws keys into a folder to compare by eye and times a draw.
- `src/main.rs`: asks `picture_targets` (with `since`, its last `generation`) at start and
  after `agents`/`history` events, at most every 3 s, and after an `unchanged` answer once
  more without `since`; draws at most 32 a pass, within 60 s,
  and reports them in one `picture_report`, which sends one `agents`/`history` pair.
- `agents::pictures` (crates/agents): the worker's side: PNGs by content in
  `$STATE/pictures/`, `pictures.json` (conversation → id and style), `targets`, `report`,
  `read`, and `forget`, which `deletion::forget` calls; `prune_workers` forgets another
  worker's conversations its whole history no longer lists (`worker::fleet::listing`). `mark` records the conversations
  listings show and moves `generation` on a new one; `targets` reads those and the index,
  listing nothing (once, before any listing). `Control::call_inner` marks
  `list_agents` and `list_history` entries with `picture` while the role's holder is enabled;
  `configure` sends `agents` and `history` when a reload turns it on or off.
- The app plugin shows a picture as a topic's and a `history` entry's `avatar` (`generated: true`)
  where the owner set none (`State::history_avatars`), and `fetch` reads any well-formed `gen-` id from the worker (`picture_read`), which refuses one it does not hold.
  A client that gave up fetching one (refused while a worker restarts or the relay moves) asks
  again on a later change of the chats, at most every 10 s, never needing a reload
  (web `useBlobUrl`/`AppStore.fetchAgain`, iOS `BlobLoader`).

## Behavior to preserve

- The same key and slot draw the same bytes on every host and after every restart: seed
  from the key's FNV-1a hash, never a random source or the clock.
- A draw stays cheap: one pixel buffer, about 2 ms in release, near 20 KiB of PNG (the limit is 64).
- No timer polls: work follows events. Draw only what `picture_targets` lists.
- The Master's conversation never gets one; the owner's own picture always wins.

## Validation

`cargo nextest run -p vendetta-pictures`, `-p vendetta-agents pictures`, and
`-p vendetta-app avatars` (the app's chat pictures).
