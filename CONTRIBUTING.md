# Contributing

[AGENTS.md](AGENTS.md) is the map and holds the rules every change keeps; it names each
area's rules file. [Contribute](https://docs.vendetta.sh/building/contribute/) has the build,
the checks, and how changes are committed.

Run every build and test through `tests/slot`, which every checkout on the host shares; a
bare `cargo build`, `test`, or `clippy` is refused in an agent's session.

```sh
python3 tests/run.py --changed main          # the gate: the checks the diff from main needs
python3 tests/run.py --changed main --run    # run them; a pull request runs them on GitHub
python3 tests/run.py --tier deploy --changed LAST --run  # Deploy's smoke, once a round
python3 tests/run.py --tier nightly --run    # everything: .github/workflows/nightly.yml, on GitHub's runners
```

While you work, test only what you touch:

```sh
tests/slot cargo check -p CRATE
tests/slot cargo nextest run -p CRATE NAME
tests/slot --integration python3 tests/X.py   # the integration test you change
```

Never run `--tier deploy`, `--tier nightly`, or the whole suite for one change. `--run` reruns a
failure once, alone; one that then passes is a flake to report.

Rust changes:

```sh
tests/slot cargo fmt --all --check
tests/slot tests/rust-tests       # nextest when installed; doc tests run nightly
tests/slot cargo clippy --workspace --all-targets --locked -- -D warnings
```

The omp and OpenCode extensions:

```sh
bun install --frozen-lockfile --ignore-scripts
tests/slot bun test tests/omp.test.ts tests/opencode.test.ts
```

The web client: in `web/`, `bun run check`, then `bun run test` and `bun run e2e` through
`tests/slot`. iOS: `ios/scripts/kit-test.sh` tests VendettaKit on Linux. A wire type change
regenerates the clients' types and fixtures:

```sh
UPDATE_WIRE=1 tests/slot cargo test -p vendetta-app-wire wire_types
UPDATE_WIRE=1 tests/slot cargo test -p vendetta-app fixtures
```

An integration test runs on its own tmux servers, state folders, and synthetic model and
Bot API endpoints, so it never touches your sessions or agents. It stops what it starts in
`finally`; importing `fixtures` (or `owned_worker`) also stops them when the test dies, and
`python3 tests/fixtures/reaper.py sweep` stops fixture tmux servers whose
`/tmp/vendetta-*` folder is gone. For the web client, `bun mock/server.ts` and `bunx vite`
run it against a scripted endpoint; `MOCK_DEMO=1 MOCK_QUIET=1` gives the demo world.

Integration references: [Codex hooks](https://learn.chatgpt.com/docs/hooks),
[omp extensions](https://github.com/can1357/oh-my-pi/blob/main/docs/extensions.md),
[Claude Code](https://code.claude.com/docs),
[OpenCode plugins](https://opencode.ai/docs/plugins/),
[tmux](https://man.openbsd.org/tmux).
