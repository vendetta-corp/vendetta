# Apps and the marketplace

Rules for `plugins/apps` (`vendetta-apps`) and `marketplace/`. Design:
`docs/dev/plans/marketplace.md`; its pages are plugin pages (`docs/dev/plugin-ui.md`); the
owner's guide: `docs/marketplace.md`. `marketplace/index.json` is written by
`vendetta apps index marketplace` (without a worker, `vendetta-apps cli index marketplace`).

## Behavior to preserve

- Trust is the source's: an added source's apps run at their current version, files fetched
  and checked by hash at `use`. A source set to review holds each app until the owner's Allow,
  pinned to the whole entry shown; a changed one waits while `use` keeps the allowed version.
  Only the owner adds, removes, or changes a source.
- An instance's page name is stable across updates; an update replaces the page and keeps
  the state. The page writes only its own keys of the state, the agent the rest.
- Preview pages are never instances, so never in use or `active`.
- Pages use generic plugin-UI kinds only. A kind the Apps pages need goes into the kit and
  every renderer, never an apps-only kind.
- `web/mock/apps.ts` publishes what `src/pages.rs` publishes: change both together.

## Validation

`cargo nextest run -p vendetta-apps`; `tests/apps_device.py`. Page changes also run the web's
`e2e/apps.spec.ts`.
