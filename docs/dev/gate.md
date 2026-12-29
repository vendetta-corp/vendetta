# The gate

What `python3 tests/run.py --changed main --run` runs. Owner's rule: a member's check before
merging takes at most about a minute and stays light; Deploy runs a smoke, nightly ([nightly.md](nightly.md)) the heavy work. Machine:
[machine-setup.md](machine-setup.md); build costs: [build-speed.md](build-speed.md).

## What it runs

`tests/run.py`'s header says how it narrows the checks to a change, and `run.py --check` what the gate refuses. Besides:

- A fixture folder and the apps' generated wire types count for the packages whose code names them.
- `--gate` is nextest's `gate` profile (`.config/nextest.toml`): every test not marked slow (nightly).
- `*.test.tsx` runs when changed or importing a changed web file (capped under a minute; rest nightly).

`python3 tests/run.py --tier nightly FILE...` lists the nightly checks a change needs.

## On GitHub

`ci.yml` runs the gate on PRs (`rust` splits up to 3 jobs when `vendetta` is included); `gate` is their result.
`after-merge.yml` skips `ci.yml` when a single merge's PR passed it on the same tree (no `Cargo.lock` change).
`references.yml` checks `commands.md` alone; `website.yml` builds `site` and `docs` in parallel
(schemas, `config_keys`, `config_docs.py`, `references.py`, `large_files.mjs` run in `ci.yml`).
`plan` names what is left. Only main saves caches.

## Budgets

The gate names what is over a limit and passes; nightly fails on it: a documentation size
(`tests/agents_docs.py`), a Rust test of 2 s or more,
a light check over 20 s or its map entry's `budget = SECONDS`. Nightly runs a slow one again and judges its own
time, a Rust test from 3 s (`tests/fixtures/own_time.py`).

Make it faster: wait on the event, not a fixed sleep; shorten the timer it waits out
(`VENDETTA_TEST_<NAME>_MS`); in the World, let `TIME_SCALE` pace it. Or mark it slow, moving it to
nightly, in the same change: `scripts/build-speed/gate_slow_tests.py --add BINARY TEST` for a Rust
test, `tier = "nightly"` for a check.

## Slots and builds

- `tests/slot` shares the machine between checkouts and keeps checks off the desktop; its header says how.
- Compiles are shared between checkouts: our crates' by `tests/fixtures/crate_cache.py`, dependencies' by
  sccache. Test code reads `CARGO_MANIFEST_DIR` at runtime (`std::env::var_os`): `env!` builds the
  checkout's path in, and the unit is never shared.
