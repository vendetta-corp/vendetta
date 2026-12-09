# Build speed

Where Rust build time goes and the plan to cut it. Measured on the owner's host (32 cores,
rustc 1.100, LLD, sccache for dependencies, incremental for our crates) through `tests/slot`
(`CARGO_BUILD_JOBS=8`), load < 16.

## What a Rust change builds

A diff touching Rust selects, from `tests/map.toml`: `itest` (release code, 256 CGUs),
`tests/rust-tests` (dev test binaries, 101 of them, plus doc tests), `cargo clippy
--workspace --all-targets` (check-mode metadata of every crate and test target), and often
`release` or `debug`. Each compiles every crate it reaches separately: the same source is
type-checked 3-5 times per change.

## Shape of the code

| crate | lines (incl. tests) | workspace crates that depend on it |
|---|---|---|
| `vendetta` (src/, one bin crate, no lib) | 128k (101k non-test) | 0 |
| apps/tui | 68k | 0 |
| crates/chat-router | 49k | 3 |
| plugins/app | 44k | 0 |
| crates/kit | 22k | 59 (through protocol) |
| crates/protocol | 21k | 58 |
| crates/app-wire | 5k | 60 |

- `protocol` depends on `kit` (22k lines, 68 serde derives) for six items: `live::{Content,
  Update}`, `ui::{Page, Patch}`, `names`, `constants::CHATS`. A kit edit rebuilds 59 crates.
- `protocol` has 752 Serialize, 755 Deserialize and 744 JsonSchema derives in 21k lines. The
  JsonSchema impls serve the schema check and `schema` method only.
- src/ has 1,622 `json!` and ~700 `serde_json::{to,from}_value` calls.

### src/ module graph

`crate::` references between modules, test code excluded (`scripts/build-speed/scc.py src 2`,
`items.py 2`):

- Top level: 20 of 23 modules form one cycle (99.7k of 101k lines). Only `listing`,
  `config_keys` and `main` are outside it.
- Two levels down: one cycle of 88 modules, 82k lines; 69 modules (18.8k lines) are acyclic.
- Largest modules: `people::sandboxes` 13.5k, `control::methods` 9.9k, `control::server` 3.5k,
  `people::peers` 3.4k, `projects::reconcile` 3.2k, `plugins::install` 3.1k, `people::sharing`
  3.1k.

What ties the cycle (distinct items referenced against the intended layering):

| edge | items | what |
|---|---|---|
| config → agents, people, worker, workflows, claude_proxy | 25 | each area's `Settings` + `validate` live in the area; `Config` aggregates them |
| * → control::methods::Control | ~10 modules | `Control` is the shared handle every area takes |
| agents → chooser::history | 15 | agent history journal lives under chooser |
| agents/scheduling/terminals → worker | `timer`, `in_worker`, `coordinator::worker_id`, `shared::*`, `proxies::launch_*` | worker utilities used as a base |
| terminals → agents::launch | 15 | launching is called from the terminal layer |
| secrets, proxies, git_proxy, hosts → people | 5-9 each | person/sharing lookups |

## Measurements

(pending: builds held for the Deploy round)

## Plan

(pending measurements)

## Appendix: scripts

`scripts/build-speed/`: `scc.py DIR DEPTH` (module cycles), `items.py DEPTH` (items per edge),
`timings.py HTML` (cargo `--timings` summary and critical path), `edits.sh WT PROFILE OUT FILE...`
(one-line edit rebuild times).
