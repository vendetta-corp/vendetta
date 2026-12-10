# Web e2e impact

`tests/run.py --tier deploy --changed BASE` (Deploy) runs at most ten of the e2e specs that ran what changed, on Chrome, from the impact map
`web/e2e/impact.jsonl`: per spec, the declarations of `web/src` and `web/mock` its tests ran
(V8 coverage in Chrome; the mock marks its functions, routes, and request cases under
`mock/impact.ts`), down to a class's members and the functions inside a declaration.
`web/scripts/impact.ts` says how a change is matched; `bun scripts/impact.ts select main` prints
what it picks and why. A change to the Rust kit (`crates/kit`, `crates/app-wire`) counts by the
WebAssembly exports that name what it changed, followed by name (`scripts/impact-rust.ts`), and
the web code that calls them; the kit's tests, iOS bindings (`ffi*.rs`), and the wire's JSON
Schema need no spec. A mock fixture counts by the mock code that reads it, and a constant read
into another constant by what reads that one. It runs every spec for config, helpers, assets,
code that runs as a module loads, and a rule no class narrows; and a spec the map has not
recorded at its current text.
- Specs take `test` from `./helpers`, never `@playwright/test`, or nothing records them
  (`run.py --check` says so).
- `E2E_IMPACT=1 bun run e2e [SPEC...]` (`tests/run.py … --record-impact`; `bun run e2e:impact`
  for all) records and updates the entries of the specs that passed: commit the map when it
  changes. A plain run, `run.py`'s included, writes no tracked file.
  It merges by union (`.gitattributes`): duplicate lines for a spec both count. Writing the map folds them into one line per spec text, at the newest commit with files that differ from the others' commits as dirty, so a fold can only select more.
