# Installing plugins

`vendetta plugin` (`src/plugins/install/`); the owner's guide is
docs/plugins.md, "Installing one" and "Publishing a plugin".

## Where things live

- `fleet.rs`: `vendetta plugin fleet`, through the worker's `plugin_install*` methods to the coordinator's `installs`.
- `auto.rs`: installs where enabled. The coordinator's `installs` copy is kept in `installs.json` in the coordinator folder, so confirmed installs go on while it is down; leaving deletes it.
- `first_party.rs`: Vendetta's own plugin groups, `integrations/plugins.txt` (install.sh reads the same file), and `install.toml` beside the config, written by install.sh.
- A new plugin folder needs a `PLUGIN.md`: `website/AGENTS.md`.
- Programs a group runs: its `runs` lines in `integrations/plugins.txt`, checked by `vendetta_protocol_rt::programs`. `vendetta plugin install` and `coordinator setup` refuse without them.

## Behavior to preserve

- Nothing is built, downloaded, or written before the owner confirms the commit they saw;
  a page Install names that commit and is refused if it changed.
- A new install's table is off, unless the config already sets `enabled = true` (its own or
  shared): then it gets no `enabled`, so the shared value stays shared. Disabling never removes.
- Nothing installs where it is enabled without a confirmation covering its exact source,
  commit, and asks; a confirmation for the fleet is recorded only by the coordinator, from
  `plugin_install_confirm`, which the worker takes from the owner's terminal alone
  (`require_terminal_owner`: no agent, no plugin). Vendetta's own are confirmed by plugin alone.
  An agent's `vendetta plugin fleet confirm` raises a card (`secret_run`) showing the entry; the owner's
  allow runs `plugin_install_confirm` as the owner, once.
- A failed one is read again only when its table changes or a fleet entry of its plugin and
  source carries a `retry` above the one it was last read under.
- `source` and `commit` are the install's, never written to a table. An update keeps every key but the manifest's, and points `command` at the new commit's folder, so the worker restarts it.
- A table whose `command` names nothing in the plugin's install folder is the owner's: never installed over. One installed from another source is kept (`Keeps`).
- Config edits change that one table alone.
- Only the owner presses the page's actions: their terminal, or a plugin relaying them
  (`Control::require_owner_decision`), never another supervised plugin.
- Fetches and builds run in threads of their own, never in a watched loop; every command is bounded.
- The worker's 2-second `tick` does work only when config file times or the bin or installs folder listings changed; other changes call `reconcile`.
- A first-party plugin never builds at another commit than the core: a moved or dirty
  checkout is refused with the `install.sh --plugins` rerun that fixes it.
