# Web e2e impact

`tests/run.py --tier nightly --changed BASE` runs at most ten e2e specs (nightly.yml, with no paths, runs all), picked from `web/e2e/impact.jsonl` (per spec, the `web/src` and `web/mock` declarations its tests ran). Matching rules: `web/scripts/impact.ts`; `bun scripts/impact.ts select main` prints what it picks and why. Rust kit changes count by the WebAssembly exports they touch (`scripts/impact-rust.ts`). Config, helpers, assets, module-load code, and specs not recorded at their current text run every spec.

- Mock code marks its functions, routes, and request cases through `mock/impact.ts`.
- `E2E_IMPACT=1 bun run e2e [SPEC...]` (`run.py … --record-impact`; `bun run e2e:impact` for all) updates the passing specs' entries: commit the map when it changes. Plain runs write no tracked file.
- The map merges by union (`.gitattributes`); duplicate lines for a spec both count until the next write folds them.
