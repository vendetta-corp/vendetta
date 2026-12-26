# Schemas

The control socket's OpenRPC (`crates/protocol/src/schema.rs`) and the app protocol's JSON Schema (`crates/app-wire/src/schema.rs`); docs/protocol.md and docs/app-protocol.md, "Schema".

## Rules

- Every method's arguments and answer, and every app frame, are typed. Name a new event or reply frame in `docs/app-protocol.md`; a reply also goes in `replies()`.
- A part another party defines (a plugin's service result, a page's nodes) may be `serde_json::Value` with a doc comment saying whose; an answer is never left open.
- Regenerate `docs/schema/` with `UPDATE_SCHEMA=1 cargo test -p vendetta-protocol -p vendetta-app-wire schema`.
