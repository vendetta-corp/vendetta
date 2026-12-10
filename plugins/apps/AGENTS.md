# Apps and the marketplace

Rules for `plugins/apps` (`vendetta-apps`) and `marketplace/`. The design and its
decisions: `docs/dev/plans/marketplace.md`; the pages it publishes are plugin pages
(`docs/dev/plugin-ui.md`). The owner's guide: `docs/marketplace.md`.

## Files

- `src/main.rs`: the plugin's loop, service, and page actions. `src/cli.rs`: `vendetta apps`.
- `src/manifest.rs`: `app.json` and a source's index, their bounds, and `index`.
- `src/store.rs`: sources, their review and what the owner allowed, files by hash, the owner's
  own apps. `src/fetch.rs`: https indexes.
- `src/assemble.rs`: an app's files into one page. `src/instances.rs`: apps in use by chats.
- `src/pages.rs`: the Apps page and each app's page (`app-SOURCE_ID`).
- `src/previews.rs`: each app's preview page (`preview-SOURCE-ID` in the pages folder),
  kept current by every publish; never an instance, so never in use or `active`.
- `marketplace/ID/`: each official app; `marketplace/index.json` is written by
  `vendetta apps index marketplace` (without a worker, `vendetta-apps cli index
  marketplace`) and a test keeps it current.

## Behavior to preserve

- Trust is the source's: an added source's apps run at their current version, files fetched
  and checked by hash at `use`. A source set to review holds each app until the owner's Allow,
  pinned to the whole entry shown; a changed one waits while `use` keeps the allowed version.
  Only the owner adds, removes, or changes a source.
- An instance's page name is stable across updates; an update replaces the page and
  keeps the state. The page writes only its own keys of the state, the agent the rest.
- Pages use generic plugin-UI kinds only. A kind the Apps pages need is added to the
  kit and every app's renderer, never an apps-only kind.
- `web/mock/apps.ts` publishes what `src/pages.rs` publishes: change both together.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

`cargo nextest run -p vendetta-apps`, `python3 tests/apps.py`, and
`python3 tests/apps_sources.py`; page changes also the web's `e2e/apps.spec.ts`, and
`python3 tests/apps_device.py` (real OMP): the pages and an app in use through messaging,
as a paired device sees them.
