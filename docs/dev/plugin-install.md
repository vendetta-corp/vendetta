# Installing plugins

`vendetta plugin` and Settings' Plugins page (`src/plugins/install/`); the owner's guide is
docs/plugins.md, "Installing one" and "Publishing a plugin".

## Files

- `source.rs`: where a plugin comes from (`OWNER/REPO[/FOLDER]` on GitHub,
  `HOST/OWNER/REPO[/FOLDER]`, any git URL or path with `//FOLDER`), cloned shallow.
- `manifest.rs`: `vendetta-plugin.toml`, its bounds, what it asks for (`asks`), and the
  `[plugins.NAME]` table it writes.
- `mod.rs`: review (fetch and read, nothing built), install (build or checked download,
  then `<data>/plugins/NAME/COMMIT/` and `install.json`: source, commit, what it asked),
  remove, enable. Every command it runs is bounded.
- `config.rs`: text edits of the owner's config, each checked to change that table alone.
- `index.rs`: the public index, `website/site/public/plugins.json` (vendetta.sh/plugins.json;
  `VENDETTA_PLUGIN_INDEX` names another, for tests).
- `cli.rs`: `vendetta plugin`. `page.rs`: Settings' Plugins, published as plugin `vendetta`.

## Behavior to preserve

- Nothing is built, downloaded, or written before the owner confirms the commit they saw;
  a page Install names that commit and is refused if it changed.
- A new install's table is off. An update keeps every key but the manifest's, and points
  `command` at the new commit's folder, so the worker restarts it.
- Only the owner presses the page's actions: their terminal, or a plugin relaying them
  (`Control::require_owner_decision`), never another supervised plugin.
- Fetches and builds run in threads of their own, never in a watched loop.

## Validation

`cargo nextest run -p vendetta plugins::install` and `python3 tests/plugin_install.py`: the
example plugin installed from a local repository's subfolder, run by an owned worker,
updated and removed from the Plugins page.
