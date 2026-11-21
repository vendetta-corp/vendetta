# Contributing

See [AGENTS.md](AGENTS.md) for the map and the rules every change keeps; it points to each
area's rules and tests. `python3 tests/run.py --changed` lists the checks a change needs.

An integration test stops the tmux servers and other processes it starts in `finally`. Importing
`fixtures` (or `owned_worker`) also stops them when the test dies without running it, as on
SIGKILL, and `tests/run.py --run` stops what a check leaves behind
(`tests/fixtures/reaper.py`; `python3 tests/fixtures/reaper.py sweep` stops fixture tmux servers
whose /tmp/vendetta-* folder is gone).

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
tests/rust-tests                 # nextest when installed
bun install --frozen-lockfile --ignore-scripts
bun test tests/omp.test.ts tests/opencode.test.ts
cargo build --profile itest --locked   # what the integration tests run
python3 tests/fixtures/machine_build.py  # and the machine tests, in the image's base
python3 tests/tmux_smoke.py      # and the other tests/tmux_*.py suites
python3 tests/hostless_control.py # agents in a plain terminal, no tmux server
python3 tests/page_template.py   # the pages skill's starter, in headless Chrome
(cd web && bun install && bun run check && bun run test && bun run e2e)
ios/scripts/kit-test.sh           # VendettaKit on Linux
UPDATE_WIRE=1 cargo test -p vendetta-app-wire wire_types    # regenerate client types
UPDATE_WIRE=1 cargo test -p vendetta-app fixtures     # and fixtures
```

The terminal tests run on isolated tmux servers and state directories with synthetic
model and Bot API endpoints, so they never touch your sessions or agents. For the web
client, `bun mock/server.ts` and `bunx vite` run it against a scripted endpoint;
`MOCK_DEMO=1 MOCK_QUIET=1` gives the demo world in these screenshots.

Integration references: [Codex hooks](https://learn.chatgpt.com/docs/hooks),
[omp extensions](https://github.com/can1357/oh-my-pi/blob/main/docs/extensions.md),
[Claude Code](https://code.claude.com/docs),
[OpenCode plugins](https://opencode.ai/docs/plugins/),
[tmux](https://man.openbsd.org/tmux).
