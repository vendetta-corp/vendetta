# Development hooks

What this repository's own hooks enforce for the agents working in it, and how they do it.
One checker, `scripts/dev-hooks/check.py`, holds the rules; each harness calls it:

- Claude Code: `.claude/settings.json` (PreToolUse on Bash, Stop). Your global gitignore may
  ignore `.claude/`: it is tracked, so edit it in place, and `git add -f` a new file there.
- omp: `.omp/extensions/vendetta-dev.ts` (`tool_call`, `session_stop`), which omp loads from the
  project without asking.
- Codex: none. Codex 0.153 lists no hooks from a repository's `.codex/` in its `hooks/list`, so
  only the pre-commit hook reaches it.

## Behavior to preserve

- A command whose step starts with `cargo build|check|test|nextest|clippy|run|bench|doc`,
  `python3 tests/NAME.py` (but `tests/run.py`), `bun test`, `bun run test|e2e`,
  `bunx|npx playwright`, or `ios/scripts/isim-*.sh|kit-test.sh` is refused unless that step
  starts with `tests/slot`, or the hook runs inside a slot (`VENDETTA_IN_SLICE`). Steps are
  split on `;`, `&&`, `||`, `|`, and lines, heredoc bodies left out, one `bash -c` unwrapped,
  and leading assignments, `env`, `timeout`, `nice`, and `exec` skipped: a word inside another
  command's arguments never counts. The refusal's text is the instruction. It holds for
  everyone here, the owner's Claude included.
- A turn that ends with files this session edited left uncommitted goes back once (Stop's
  `stop_hook_active`), naming only those files: Claude's Write, Edit, MultiEdit, and
  NotebookEdit paths from its transcript, omp's write and edit calls. Others' edits, untracked
  files, and a merge, rebase, cherry-pick, or revert in progress keep it quiet. Its text begins
  as `COMMIT_NOTICE` (`crates/harness/src/native.rs`), so the transcript reader skips the final
  it sent back and the owner reads one reply; Claude's Mod adds a broken-links notice to the
  same block.
- Any error of the checker's own is silent: a hook never blocks for a bug here.
- `.githooks/pre-commit` refuses a commit whose staged Rust files rustfmt would change, reading
  what is staged; `third_party/` keeps upstream's formatting. The owner opts in once for every checkout:
  `git -C ~/projects/vendetta config core.hooksPath .githooks`; agents never set it.

## Validation

`python3 tests/dev_hooks.py` checks the rules on synthetic input and owned repositories;
`python3 tests/claude_dev_hooks.py` under real Claude Code with the hooks copied into an owned
project (a refused build; a turn sent back once that ends once, with one reply); and
`bun test tests/omp.test.ts` the omp extension.
