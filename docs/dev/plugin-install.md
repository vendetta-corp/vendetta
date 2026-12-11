# Installing plugins

`vendetta plugin` and Settings' Plugins page (`src/plugins/install/`); the owner's guide is
docs/plugins.md, "Installing one" and "Publishing a plugin".

## Files

- `source.rs`: where a plugin comes from (`OWNER/REPO[/FOLDER]` on GitHub,
  `HOST/OWNER/REPO[/FOLDER]`, any git URL or path with `//FOLDER`), cloned shallow.
- `manifest.rs`: `vendetta-plugin.toml`, its bounds, what it asks for (`asks`), the
  `[plugins.NAME]` table it writes, and `shared`, checked against the never-list
  (`shared_keys::undeclarable`).
- `mod.rs`: review (fetch and read, nothing built), install (build or checked download,
  then `<data>/plugins/NAME/COMMIT/` and `install.json`: source, commit, what it asked,
  and its manifest's `shared`, which `vendetta_protocol::shared_keys::Registry` reads),
  remove, enable. Every command it runs is bounded.
- `config.rs`: text edits of the owner's config, each checked to change that table alone.
- `index.rs`: the public index, `website/site/public/plugins.json` (vendetta.sh/plugins.json;
  `VENDETTA_PLUGIN_INDEX` names another, for tests).
- `auto.rs`: installs where enabled: each plugin the effective config sets `enabled = true`
  that this worker lacks (by its install record, or a shipped group's binaries) is read at its
  `source` and `commit` in a thread (`review_at`, `first_party::plan`) and installs once a
  confirmation covers `(plugin, source, commit, asks)`: the coordinator's `installs` copy
  (`told`) or the page's Install (`confirm_here`). It reports `plugins_state` (`state()`, a
  version the link loop sends on change); failures keep their reason until the want changes
  or Retry. A table whose `command` names nothing in the plugin's install folder is the
  owner's (`owners_command`), never installed over, in `wanted` and `install` alike; one
  installed from another source is kept and reported `Keeps`. Vendetta's own are confirmed
  by plugin alone (their asks the same on every worker, their commit each core's).
  The coordinator's `installs` copy is kept in the coordinator folder (`installs.json`), so
  confirmed installs go on while it is down; leaving deletes it. When the binary of one of
  Vendetta's own plugins the config runs arrives (each plugin by its own binary, as the
  supervisor starts it), it asks the worker's loop to `rescan`, which starts it with the
  config unchanged. The worker's 2-second `tick` passes only when the config files' times
  or the bin or installs folders' listings changed; what else changes it calls `reconcile`.
- `cli.rs`: `vendetta plugin`. `page.rs`: Settings' Plugins, published as plugin `vendetta`.
- `first_party.rs`: Vendetta's own plugin groups, `integrations/plugins.txt` compiled in
  (install.sh reads the same file), and `install.toml` beside the config, which install.sh
  writes: the groups chosen, the checkout, and its commit. `vendetta plugin install GROUP`
  builds in that checkout only while it is clean at that commit, then places the binaries
  beside `vendetta`; `remove` deletes them. Tables stay either way.

## Behavior to preserve

- Nothing is built, downloaded, or written before the owner confirms the commit they saw;
  a page Install names that commit and is refused if it changed.
- A new install's table is off, unless the config already sets `enabled = true` (its own or
  shared): then it gets no `enabled`, so the shared value stays shared. Disabling never removes.
- Nothing installs where it is enabled without a confirmation covering its exact source,
  commit, and asks; a confirmation for the fleet is recorded only by the coordinator
  (`coordinator-apps.md`, Relay). `source` and `commit` are the install's, never written to a table. An update keeps every key but the manifest's, and points
  `command` at the new commit's folder, so the worker restarts it.
- Only the owner presses the page's actions: their terminal, or a plugin relaying them
  (`Control::require_owner_decision`), never another supervised plugin.
- Fetches and builds run in threads of their own, never in a watched loop.
- A first-party plugin never builds at another commit than the core: a moved or dirty
  checkout is refused with the `install.sh --plugins` rerun that fixes it.
- Every `bin` and `data` of `integrations/binaries.txt` is in exactly one group of
  `integrations/plugins.txt` (`tests/install_plugins.py`).

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

`cargo nextest run -p vendetta plugins::install`, `cargo nextest run -p vendetta --test plugin_install`, `python3 tests/install_plugins.py`, and `python3 tests/plugin_install.py` (nightly): the
example plugin installed from a local repository's subfolder, run by an owned worker,
updated and removed from the Plugins page. `python3 tests/plugin_fleet_install.py` (Deploy): an
owned coordinator with its app and four owned workers, one fleet confirmation, a later
worker installing under it, and a failure reported with why.

Each plugin folder's `PLUGIN.md` describes it for vendetta.sh/plugins; `website/AGENTS.md` lists its keys.

## Programs Vendetta runs

Each group's `runs` lines in `integrations/plugins.txt`, checked by `vendetta_protocol::programs` (ffmpeg needs its fd protocol). `install.sh` installs them (`python3 tests/install_runtime.py`); `vendetta plugin install` and `coordinator setup` refuse without them, and the worker and coordinator warn once at startup (`first_party::warn_unusable_programs`).
