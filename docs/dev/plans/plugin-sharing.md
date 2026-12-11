# Plugin settings in the shared layer, and installing plugins where they are enabled

Builds on shared settings (docs/dev/plans/placement-rules.md). Issue #488. Approved 2026-12-11: name never-list as backstop; non-shipped sources pin a commit; disabling never uninstalls.

## 1. Plugins declare shareable keys

- Shipped plugins: a field of a plugin's `Settings` is shareable when marked
  `#[schemars(extend("x-shared" = true))]`; `docs/schema/plugins/NAME.schema.json` carries
  the mark. Unmarked = host-only. The schema test also writes a generated table
  (`crates/protocol/src/plugin_shared_keys.rs`: `[(plugin, [dotted keys])]`), checked
  current, so the worker and coordinator know them at runtime without the JSON.
- Third-party plugins: `vendetta-plugin.toml` gains `shared = ["key", "table.key"]`;
  `install.json` records it; the worker reads it for installed plugins.
- Never shareable whatever a plugin declares: `command`, any key naming a program, path,
  device, monitor, socket, or file (by name: `*path*`, `*file*`, `*dir*`, `*device*`,
  `*monitor*`, `*socket*`, `executable`, `binary`), `vault`, and a credential by value
  (references `pass://` only, as today). A declaration naming one is a manifest / schema error.
- Always shareable, as today: `enabled`, `secret_approvals`; plus the new `source` (below).
- Registry: `sharing(["plugins", NAME, ...])` = shipped table, else the installed manifest's
  `shared`, else host-only. The coordinator accepts `[[shared]] settings.plugins.NAME.*`
  for a shipped plugin only by its table; for a plugin it doesn't ship it accepts any
  key not on the never-list, and each worker keeps only what that plugin declares there
  (filtered on load, as now).
- Provenance: `config show`, Settings rows (`source`, Override here / Reset to shared) on
  existing plugin settings rows, and the config docs' Shared column (from `x-shared` in
  the plugin schemas) cover plugin keys exactly as core keys.

## 2. Install where enabled

### Where a plugin comes from

`[plugins.NAME] source` (new, shareable):

- `"shipped"`: built with the core (install.sh's checkout, the core's commit). Default for
  shipped plugin names.
- `"index"`: the plugin index entry of that name (`vendetta.sh/plugins.json`).
- a repository: `"https://github.com/o/r[#subdir]"`, as `vendetta plugin install` takes.

`commit` (new, shareable): the commit a confirmation pinned; workers install exactly it
(shipped: the core's own commit, no `commit`).

### What a worker does

A worker whose effective config has `enabled = true` for a plugin it hasn't installed:

1. If the owner's confirmation covers `(plugin, source, commit)` (below), it installs it
   (review, prepare, install: the existing path) and starts it.
2. Else it waits: the plugin shows on that worker's Plugins page as "Waiting for you"
   (the existing ready-job state) and is reported to the coordinator as `needs_confirm`.
3. It can't install there (no build for its OS, build fails, fetch fails): state `failed`
   with a reason per worker ("mac: no macOS build"), shown on the Plugins page and in
   the confirmation's worker list. Retried on the next config change or a Retry.

Worker-only mode: enabling an uninstalled plugin in the app runs the existing "Install X?"
ask (asks, source, commit) and installs then enables. A hand edit of config.toml that
enables one puts it in "Waiting for you" on the Plugins page.

### One confirmation for the fleet

- Workers report installed plugins (name, source, commit) and per-plugin install state in
  the link hello and on change (`plugins_state`).
- The coordinator keeps `installs.json` (versioned, survives restarts, like `rollout.json`):
  per `(plugin, source, commit)`: its asks, whether the owner confirmed it, and per target
  worker `needs_confirm | installing | installed | failed {reason} | keeps {source}`. Targets = workers whose
  effective config enables it and lack it.
- Every target already has it: no entry, no confirmation.
- The confirmation is the existing Plugins-page pattern: a "Waiting for you" row on the
  coordinator pairing's Plugins page with the `ask` "Install X on arch and mac?", its text
  the asks, the source and commit, and each target worker with what it will do (or why it
  can't). One Install confirms every target, now and later: a worker that joins later, or
  whose config starts enabling it, installs that `(plugin, source, commit)` without asking
  again. A changed source or commit, or new asks, needs a new confirmation.
- Only the owner: the confirm goes through `require_admin` + `require_owner_decision`;
  the coordinator records it only from its own app's `ui_call` (as the shared_set relay
  now: it works out which install the row names itself; the worker's answer only
  approves). Agents and plugins cannot confirm.
- Each worker installs on its own when its `installs` copy (pushed like `teams.json`)
  says confirmed; the Plugins page shows each worker's progress and failures.
- Disabling it (shared or local) stops it there; it is never uninstalled automatically.

### Surfaces

The Plugins page is worker-built plugin UI, so iOS, web, and the TUI render it with what
they have (rows, ask dialogs, status). Each is checked (iOS in isim) and fixed only where
it draws something wrong. No new UI.

## Docs

configuration.md/-keys (generated: plugin keys' Shared column, `source`, `commit`),
coordinator.md (shared plugin settings, fleet installs), plugins.md + plugin-authoring.md
(`shared` in the manifest, `x-shared` for shipped), docs/dev/plugin-install.md.
