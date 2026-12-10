# Schemas

The control socket's and the app protocol's machine-readable schemas (`vendetta api schema
[--app] [--json]`, docs/protocol.md and docs/app-protocol.md, "Schema").

## Files

- `crates/protocol/src/schema.rs`: the control socket's OpenRPC document: each method's
  arguments and answer from its wire types in `rpc` (by group: `plugins`, `ui`, `people`,
  `control`, …) or `secrets`, the coordinator link's left out (`LINK_ONLY`).
- `crates/app-wire/src/schema.rs`: the app protocol's JSON Schema: every wire type, each
  request a client sends (`frames.rs`), and each reply frame.
- `docs/schema/`: both, written by `UPDATE_SCHEMA=1 cargo test -p vendetta-protocol -p
  vendetta-app-wire schema`, one method or type per line to stay under
  `tests/large_files.mjs`'s 500 KiB; the docs site copies them to `/schema/`.

## Rules

- The worker reads each method's arguments into its type and builds its answer from one; the
  app plugin does the same for each frame. A new method or frame gets both types, is
  registered in its group's `schemas()` (or `frames.rs` and `request()`), and is named in its
  docs page.
- A part another party defines (a plugin's service result, a page's nodes) may be
  `serde_json::Value` with a doc comment saying whose; an answer is never left open.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

Method changes, and edits to `docs/protocol.md` or `docs/app-protocol.md`, run the schema
checks (`tests/map.toml`): `src/control/methods/schema_tests.rs` fails while a method the
worker serves (its tables, the server's arms, the people and sandbox routes) is missing from
the schema, or one listed is no longer served; `every_method_is_typed` and
`every_request_is_typed` while an argument or answer is left open; the crates' `schema` tests
while one is missing from its page or `docs/schema/` is stale; plugins/app's
`the_schema_lists_every_request` while a frame `handle.rs` answers is not listed.
