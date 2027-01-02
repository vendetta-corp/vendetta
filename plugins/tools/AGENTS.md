# Tools: the library of skills and MCP servers

`plugins/tools`, `crates/library`, `src/tools/`, `src/control/methods/library.rs`.
User docs: `docs/skills-and-tools.md`.

## Where things live

- The library (`library.json`, a read-only content-addressed `store/`) belongs to the `library`
  plugin (`src/bin/library.rs`, `src/library/`) on the one computer with its grant; every
  computer's `tools` follows its manifest and fetches skills by hash. No credential is in it.
- `gateway/`: the MCP gateway, in `library`. A worker's plugin relays each target's
  sessions to it (`relay.rs`); `http.rs` is the one MCP client; `oauth.rs` signs in.
- `share/deliver.rs` writes each target's folder in Claude's plugin layout; nothing else does.

## Rules

- Only the owner installs: `skill install`, `mcp add` and `mcp login` go through the worker's
  `require_owner_decision`. A harness's folders are never read except by an explicit `import`; a name the owner has of its own is never filtered out of a target's folder, only reported by the harness's `tools_register`.
- An install is pinned to the commit reviewed; a moved source is refused (`changed:`). A flagged
  file installs only confirmed by its path and SHA-256, and `--yes` never confirms one.
- A skill is applied only after its commit was seen. Removal is by marker only.
- A server is a URL. Header values are secret references, a literal only for a plain header
  (`PLAIN_HEADERS`). No credential is kept in plugin state: tokens go through the plugin
  secret client, to the `tokens` vault, `local://` only. Vendetta runs no server process.
- A target is the socket a session arrived on, never a name it sends. The worker takes a session
  only after its first line, a caller token it confirms (`tools_caller`) as a live agent of that
  target; `provide.sock` and `coordinator/tools.sock` are the tools plugin's alone. The gateway
  sends `X-Vendetta-Caller` only to servers added with `--caller`, which are on the library's loopback or the tailnet.
- A plugin never reads or writes another plugin's files.
- Names a target sees stick while the tool stays allowed; changes arrive as
  `notifications/tools/list_changed`.

### Changes without restart

- The plugin only reports folders (`tools_report`); the worker registers them and calls each
  harness's `tools_reload` when a target's revision moves (`docs/protocol.md`, "Harness tools").
  Claude lists new skills to the model only with a typed prompt, so the Mod appends one row
  (`$.session.append`, never the owner's input) naming skills that came or went, before the next
  Vendetta prompt, unless Claude listed them first.
- A container's folder is `vendetta-tools/` inside its target's folder (`shared`, `store`),
  mounted read-only at `/run/vendetta-tools`; its sockets are in `mcp/`, served by its link at
  `/run/vendetta-link/tools`. The host tells the container's worker the revision (`tools_report`).

## Validation

`tests/slot cargo nextest run -p vendetta-tools -p vendetta-library`; nightly:
`tests/skills_library.py`, `tests/central_mcp.py`.
