# Development hooks

One checker, `scripts/dev-hooks/check.py`, holds the rules; each harness calls it:

- Claude Code: `.claude/settings.json`. A global gitignore may ignore `.claude/`: it is tracked, so
  edit in place and `git add -f` a new file there.
- omp: `.omp/extensions/vendetta-dev.ts`.
- Codex: none (it lists no repository hooks); only the git hooks reach it.

## Behavior to preserve

- What is refused outside `tests/slot`, which removals, the one notice of uncommitted edits, and rustfmt's check of
  staged files: `tests/dev_hooks.py`. The refusal's text is the instruction. It holds for the owner's Claude too.
- Any error of the checker's own is silent. `third_party/` keeps upstream's formatting.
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
