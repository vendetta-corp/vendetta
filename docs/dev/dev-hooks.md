# Development hooks

This repository's own hooks for the agents working in it. One checker,
`scripts/dev-hooks/check.py`, holds the rules; each harness calls it:

- Claude Code: `.claude/settings.json`. A global gitignore may ignore `.claude/`: it is tracked, so
  edit in place and `git add -f` a new file there.
- omp: `.omp/extensions/vendetta-dev.ts`.
- Codex: none (it lists no repository hooks); only the git hooks reach it.

## Behavior to preserve

- Build and test commands (`cargo build|check|test|nextest|clippy|run|bench|doc`,
  `python3 tests/NAME.py` except `tests/run.py`, `bun test`, `bun run test|e2e`, playwright,
  `ios/scripts/isim-*.sh|kit-test.sh`) are refused unless their step starts with `tests/slot` or the
  hook runs inside a slot (`VENDETTA_IN_SLICE`). Only a step's command word counts, never a word in
  another command's arguments. The refusal's text is the instruction. It holds for the owner's Claude too.
- So is an `rm` Claude asks about even in bypass mode: a relative glob after `cd`, or a path an
  empty variable would leave at the top of the disk.
- A turn that ends with files this session edited left uncommitted goes back once, naming only
  those files. Others' edits, untracked files, and a merge, rebase, cherry-pick, or revert in
  progress keep it quiet.
- Any error of the checker's own is silent: a hook never blocks for a bug here.
- `.githooks/pre-commit` refuses staged Rust files rustfmt would change; `third_party/` keeps
  upstream's formatting.
- Scrub hooks (`scripts/scrub/check.py`) refuse, never rewrite: `pre-commit` and `pre-merge-commit`
  check the staged files, `commit-msg` the message, `pre-push` every commit the remote lacks, with
  gitleaks. Public rules: `.gitleaks.toml`, `scripts/scrub/public.txt`. Private rules stay outside
  the repository in `$VENDETTA_SCRUB_RULES` (default `~/.local/share/vendetta-publish`), never
  hashed into it (short words fall to a dictionary). A finding names the place and the rule's file
  and line, never the text. With private rules, gitleaks must be on PATH. CI
  (`.github/workflows/scrub.yml`) runs the same check.
- `core.hooksPath` points at the main checkout's `.githooks` (install.sh sets it when unset), so
  every worktree runs main's hooks. Agents never change it or pass `--no-verify`.

## Validation

After a change run `tests/dev_hooks.py` and `tests/claude_dev_hooks.py`.
